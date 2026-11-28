// What the daisy example looks like where it runs (web-check.mjs in Chrome; LAZULI_WEBVIEW_TEST in a webview): the
// theme's colours on daisyUI's components, a click, and the theme switched. Posts it with `report` (the caller's).
const w = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 100 && !document.querySelector("#inc"); i++) await w(30);
const css = (sel, prop) => getComputedStyle(document.querySelector(sel))[prop];
const card = () => css(".card", "backgroundColor");
const before = { card: card(), primary: css("#inc", "backgroundColor"), badge: css("#count", "backgroundColor"), radius: css("#inc", "borderTopLeftRadius") };
document.querySelector("#inc").click();
await w(300);
document.querySelector("#theme").click();
await w(300);
await report([
  "primary: " + before.primary,
  "secondary: " + before.badge,
  "btn radius: " + before.radius,
  "count: " + document.querySelector("#count").textContent,
  "theme: " + document.querySelector("#root").dataset.theme + (card() !== before.card ? " (card changed)" : " (card unchanged)"),
].join(" | "));
