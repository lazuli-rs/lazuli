//! The counter, styled with Tailwind: the classes are the same on every platform, and a platform's variant
//! (`ios:`, `android:`, `mobile:`, `desktop:`, `web:`) applies only in that platform's build.
use lazuli::{signal, view, Value, R};

pub fn app() -> R<Value> {
    let count = signal(0);
    view! {
        <main class="min-h-screen bg-slate-50 p-8 font-sans text-slate-800">
            <h1 class="text-3xl font-bold text-lazuli">"Lazuli + Tailwind"</h1>
            <p class="mt-2 text-slate-600">
                "Built for "
                <span class="font-semibold text-pyrite">
                    <span class="hidden web:inline">"the web"</span>
                    <span class="hidden desktop:inline">"the desktop"</span>
                    <span class="hidden mobile:inline">"a phone"</span>
                </span>
                "."
            </p>
            <div class="mt-6 flex items-center gap-4">
                <span id="count" class="text-xl tabular-nums">"count: " {count}</span>
                <button class="rounded-lg bg-lazuli px-4 py-2 font-medium text-white shadow hover:bg-lazuli/90 active:scale-95"
                    on:click={move |_| count.update(|c| *c += 1)}>"+1"</button>
            </div>
            // (its width says which platform's variant applied: the checks read it)
            <div id="probe" class="mt-6 h-2 w-4 rounded bg-pyrite web:w-8 macos:w-12 ios:w-16 android:w-20"></div>
        </main>
    }
}
