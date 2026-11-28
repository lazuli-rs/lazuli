//! What the build looks like: bars drawn in place (ratatui, an inline viewport under the log) on a terminal, plain
//! lines otherwise (a pipe, CI, `NO_COLOR` keeps the bars without colour).
//!
//! The theme is the stone's: lapis lazuli blue (#26619C) for progress and the name, the gold of its pyrite flecks for
//! what is moving, green and red only for done and failed. Without 24-bit colour the nearest of the 256.
use crate::jobs::{Job, Jobs, Log, Status};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{LineGauge, Paragraph, Widget};
use ratatui::{Terminal, TerminalOptions, Viewport};
use std::io::{IsTerminal, Stdout};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub struct Theme { pub lazuli: Color, pub lazuli_light: Color, pub pyrite: Color, pub ok: Color, pub fail: Color, pub dim: Color, pub color: bool }
impl Theme {
    pub fn detect() -> Theme {
        let color = std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal();
        let true_color = std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit");
        let c = |rgb: (u8, u8, u8), idx: u8| if !color { Color::Reset } else if true_color { Color::Rgb(rgb.0, rgb.1, rgb.2) } else { Color::Indexed(idx) };
        Theme {
            lazuli: c((0x26, 0x61, 0x9c), 25),
            // (the blue lightened, for text on a dark background)
            lazuli_light: c((0x6c, 0x9b, 0xd8), 74),
            pyrite: c((0xd9, 0xb4, 0x4a), 179),
            ok: c((0x5f, 0xb3, 0x6f), 71),
            fail: c((0xe0, 0x5a, 0x5a), 167),
            dim: c((0x6b, 0x6b, 0x6b), 242),
            color,
        }
    }
    fn s(&self, c: Color) -> Style { Style::default().fg(c) }
    /// a log line, coloured by what it is
    pub fn log_line(&self, l: &str) -> Line<'static> {
        let t = l.trim_start();
        let st = if t.starts_with("error") { self.s(self.fail).add_modifier(Modifier::BOLD) }
            else if t.starts_with("warning") { self.s(self.pyrite).add_modifier(Modifier::BOLD) }
            else { Style::default() };
        Line::from(Span::styled(l.to_string(), st))
    }
}

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub fn secs(d: Duration) -> String { format!("{:.1}s", d.as_secs_f64()) }

/// Runs until every job is finished: draws them, and prints the log above
pub fn run(title: &str, jobs: &Jobs, log: &Receiver<Log>, theme: &Theme) {
    if std::io::stdout().is_terminal() { tui(title, jobs, log, theme) } else { plain(title, jobs, log) }
}

fn tui(title: &str, jobs: &Jobs, log: &Receiver<Log>, th: &Theme) {
    let rows = jobs.lock().unwrap().len() as u16;
    let backend = CrosstermBackend::new(std::io::stdout());
    let mut term = match Terminal::with_options(backend, TerminalOptions { viewport: Viewport::Inline(rows + 1) }) { Ok(t) => t, Err(_) => return plain(title, jobs, log) };
    let _ = term.hide_cursor();
    let start = Instant::now();
    loop {
        drain(&mut term, log, th);
        let all = jobs.lock().unwrap().iter().all(Job::finished);
        let frame = (start.elapsed().as_millis() / 80) as usize;
        let _ = term.draw(|f| {
            let area = f.area();
            let parts = Layout::vertical(std::iter::repeat_n(Constraint::Length(1), rows as usize + 1)).split(area);
            f.render_widget(Paragraph::new(Line::from(vec![
                Span::styled(" lazuli ", Style::default().fg(Color::White).bg(th.lazuli).add_modifier(Modifier::BOLD)),
                Span::raw(" "),
                Span::raw(title.to_string()),
            ])), parts[0]);
            for (i, j) in jobs.lock().unwrap().iter().enumerate() { bar(f, parts[i + 1], j, th, frame) }
        });
        if all { break }
        std::thread::sleep(Duration::from_millis(80));
    }
    drain(&mut term, log, th);
    // below the bars, for what comes next
    let area = term.get_frame().area();
    let _ = term.set_cursor_position((0, area.y + area.height.saturating_sub(1)));
    let _ = term.show_cursor();
    println!();
}

fn bar(f: &mut ratatui::Frame, area: ratatui::layout::Rect, j: &Job, th: &Theme, frame: usize) {
    let [label, gauge, info] = Layout::horizontal([Constraint::Length(9), Constraint::Fill(1), Constraint::Length(34)]).areas(area);
    f.render_widget(Paragraph::new(Span::styled(format!(" {:<7}", j.label), Style::default().add_modifier(Modifier::BOLD))), label);
    let fill = match j.status { Status::Failed(_) => th.fail, _ => th.lazuli };
    f.render_widget(LineGauge::default().ratio(j.ratio()).label("").filled_symbol("━").unfilled_symbol("─").filled_style(Style::default().fg(fill)).unfilled_style(Style::default().fg(th.dim)), gauge);
    let text = match j.status {
        Status::Waiting => vec![Span::styled("  waiting", th.s(th.dim))],
        Status::Running => {
            let pct = j.total.map(|_| format!("{:>4.0}%", j.ratio() * 100.0)).unwrap_or_else(|| format!("{:>5}", j.done));
            vec![Span::raw(format!(" {pct} ")), Span::styled(SPIN[frame % SPIN.len()], th.s(th.pyrite)), Span::styled(format!(" {}", j.unit), th.s(th.dim))]
        }
        Status::Done(t) => vec![Span::styled("  ✓ ", th.s(th.ok)), Span::raw(secs(t))],
        Status::Failed(t) => vec![Span::styled("  ✗ failed ", th.s(th.fail)), Span::raw(secs(t))],
    };
    f.render_widget(Paragraph::new(Line::from(text)), info);
}

/// the log so far, printed above the bars
fn drain(term: &mut Terminal<CrosstermBackend<Stdout>>, log: &Receiver<Log>, th: &Theme) {
    while let Ok(l) = log.try_recv() {
        let Log::Line(l) = l;
        let line = th.log_line(&l);
        let width = term.size().map(|s| s.width.max(1)).unwrap_or(80) as usize;
        let h = (l.chars().count().max(1)).div_ceil(width) as u16;
        let _ = term.insert_before(h, |buf| Paragraph::new(line).wrap(ratatui::widgets::Wrap { trim: false }).render(buf.area, buf));
    }
}

/// (not a terminal) the log as it comes, and a line when each build ends
fn plain(title: &str, jobs: &Jobs, log: &Receiver<Log>) {
    println!("lazuli {title}");
    let mut told = vec![false; jobs.lock().unwrap().len()];
    loop {
        while let Ok(l) = log.try_recv() { let Log::Line(l) = l; eprintln!("{l}"); }
        let js = jobs.lock().unwrap();
        for (i, j) in js.iter().enumerate() {
            if told[i] { continue }
            match j.status { Status::Done(t) => println!("  {}: built in {}", j.label, secs(t)), Status::Failed(t) => println!("  {}: failed after {}", j.label, secs(t)), _ => continue }
            told[i] = true;
        }
        if told.iter().all(|t| *t) { break }
        drop(js);
        std::thread::sleep(Duration::from_millis(100));
    }
    while let Ok(l) = log.try_recv() { let Log::Line(l) = l; eprintln!("{l}"); }
}
