//! daisyUI's components in a Lazuli app: the same classes in the browser, a webview and Blitz. The app's theme
//! (`lazuli`, app.css) and daisyUI's `dark`, switched by a `data-theme` attribute.
use lazuli::{signal, view, Value, R};

pub fn app() -> R<Value> {
    let count = signal(0);
    let theme = signal("lazuli");
    view! {
        <div id="root" data-theme={move || theme.get()} class="min-h-screen bg-base-200 p-6 text-base-content">
            <div class="navbar rounded-box bg-base-100 shadow-sm">
                <span class="px-2 text-xl font-bold text-primary">"Lazuli + daisyUI"</span>
                <span class="ml-auto badge badge-outline">{move || theme.get()}</span>
            </div>
            <div class="card mt-6 bg-base-100 shadow-md">
                <div class="card-body">
                    <h2 class="card-title">"Counter " <span id="count" class="badge badge-secondary">{count}</span></h2>
                    <p>"Buttons, a card, badges and an alert: daisyUI's classes, built by lazuli with Tailwind."</p>
                    <div class="card-actions justify-end">
                        <button id="theme" class="btn btn-outline"
                            on:click={move |_| theme.update(|t| *t = if *t == "lazuli" { "dark" } else { "lazuli" })}>"Switch theme"</button>
                        <button id="inc" class="btn btn-primary" on:click={move |_| count.update(|c| *c += 1)}>"+1"</button>
                    </div>
                </div>
            </div>
            <div role="alert" class="alert alert-info mt-6">
                <span>"One stylesheet for every platform; nothing from npm."</span>
            </div>
        </div>
    }
}
