// What the styled example looks like where it runs (web-check.mjs in Chrome; LAZULI_WEBVIEW_TEST in a webview):
// which platform text shows, the probe's width (a platform variant), the theme's colours, and a click. Posts it with
// `report` (defined by the caller).
const w = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 100 && !document.querySelector("button"); i++) await w(30);
const shown = [...document.querySelectorAll("p span span")].filter((s) => getComputedStyle(s).display !== "none").map((s) => s.textContent);
const css = (sel, prop) => getComputedStyle(document.querySelector(sel))[prop];
document.querySelector("button").click();
await w(300);
await report([
  "for: " + shown.join(","),
  "probe: " + css("#probe", "width"),
  "h1: " + css("h1", "color"),
  "button: " + css("button", "backgroundColor"),
  document.querySelector("#count").textContent,
].join(" | "));
