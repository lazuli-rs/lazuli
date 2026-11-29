// lazuli-webview's page script: applies the host's operations to the DOM, and posts the events of the nodes it
// listens on back to the host (wry's IPC). Ids are the host's; 0 is #app.
(() => {
  const nodes = new Map([[0, document.getElementById("app")]]);
  document.getElementById("app").__lid = 0;
  const at = (id) => nodes.get(id);
  const post = (m) => window.ipc.postMessage(JSON.stringify(m));
  // a handler runs in the host after the event is over: what it would prevent is prevented here (a link with a
  // listener: the router's <A>; a form's submit)
  const listen = (n, type, on) => {
    n.__lz ??= {};
    if (n.__lz[type]) n.removeEventListener(type, n.__lz[type]);
    delete n.__lz[type];
    if (!on) return;
    const f = (e) => {
      if ((type === "click" && n.tagName === "A") || type === "submit") { e.preventDefault(); e.__lzByPage = true; }
      const t = e.target;
      // (what this field said, as the host will hear it: its echo may come back after more typing)
      if (t && typeof t.value === "string") (t.__lzSent ??= []).push(t.value);
      post(["ev", n.__lid, type, t?.__lid ?? null, { value: t?.value, checked: t?.checked, key: e.key }]);
    };
    n.__lz[type] = f;
    n.addEventListener(type, f);
  };
  // The document's listeners (the router's): each event goes to the host with its path (the host's ids) and what
  // the page read of it. A webview app has one page, so the page never follows a link inside the app itself: every
  // such click is stopped here and the host decides (the router navigates in the app; a link nothing in the app
  // handles says it can't open yet).
  const app = document.getElementById("app");
  const pathOf = (e) => e.composedPath().filter((n) => n && n.__lid !== undefined).map((n) => n.__lid);
  const info = (e) => ({ button: e.button ?? 0, mods: !!(e.metaKey || e.altKey || e.ctrlKey || e.shiftKey), prevented: e.defaultPrevented && !e.__lzByPage });
  const roots = {};
  document.addEventListener("click", (e) => {
    const a = e.composedPath().find((n) => n && n.tagName === "A" && n.hasAttribute("href"));
    if (!a || !app.contains(a)) { if (roots.click) post(["dev", "click", pathOf(e), info(e), false, false]); return; }
    const i = info(e), listened = e.composedPath().some((n) => n && n.__lz && n.__lz.click);
    e.preventDefault();
    post(["dev", "click", pathOf(e), i, true, listened]);
  });
  // Submits likewise: a form inside the app never posts the page away; its fields go to the host with the submit
  // (the browser's own FormData, its string values), and the host decides (an action submits it; a form nothing
  // handles says it can't submit from the app yet).
  document.addEventListener("submit", (e) => {
    const form = e.target;
    if (!form || !app.contains(form)) return;
    const i = info(e), listened = e.composedPath().some((n) => n && n.__lz && n.__lz.submit);
    e.preventDefault();
    let fields = [], files = false;
    try { for (const [k, v] of new FormData(form, e.submitter ?? undefined)) { if (typeof v === "string") fields.push([k, v]); else files = true; } } catch { files = true; }
    post(["dev", "submit", pathOf(e), { ...i, submitter: e.submitter?.__lid ?? null, fields, files }, true, listened]);
  });
  // The platform's events that reach the page (Android's activity calls these): a deep link while the app runs, and
  // the back button, which the app takes only when it has somewhere to go back to (else the activity leaves the app)
  window.__lazuliCanGoBack = false;
  window.__lazuliOpened = (url) => post(["opened", String(url)]);
  window.__lazuliBack = () => { if (!window.__lazuliCanGoBack) return false; post(["back"]); return true; };
  const rootListen = (type, on) => {
    if (type === "click" || type === "submit") { roots[type] = on; return; }
    if (roots[type]) document.removeEventListener(type, roots[type]);
    delete roots[type];
    if (!on) return;
    roots[type] = (e) => post(["dev", type, pathOf(e), info(e), false, false]);
    document.addEventListener(type, roots[type], { passive: true });
  };
  const step = (o) => {
    switch (o[0]) {
      case "e": { const n = document.createElement(o[2]); n.__lid = o[1]; nodes.set(o[1], n); break; }
      case "t": { const n = document.createTextNode(o[2]); n.__lid = o[1]; nodes.set(o[1], n); break; }
      case "x": at(o[1]).data = o[2]; break;
      case "c": at(o[1]).textContent = o[2]; break;
      case "a": if (o[3] === null) at(o[1]).removeAttribute(o[2]); else at(o[1]).setAttribute(o[2], o[3]); break;
      case "p": {
        const n = at(o[1]);
        // A value the page itself reported, coming back from the app (`value={draft}`), is stale if the user has
        // typed since: writing it would undo their keystrokes. What the app sets otherwise (a cleared field) is set.
        const sent = o[2] === "value" ? n.__lzSent : undefined;
        const i = sent ? sent.indexOf(o[3]) : -1;
        if (i >= 0) { sent.splice(0, i + 1); if (n.value !== o[3]) break; }
        else if (sent) sent.length = 0;
        n[o[2]] = o[3];
        break;
      }
      case "s": if (o[3] === null) at(o[1]).style.removeProperty(o[2]); else at(o[1]).style.setProperty(o[2], o[3]); break;
      case "l": listen(at(o[1]), o[2], o[3]); break;
      case "dl": rootListen(o[1], o[2]); break;
      case "i": at(o[1]).insertBefore(at(o[2]), o[3] === null ? null : at(o[3])); break;
      case "r": at(o[1])?.remove(); break;
      case "f": at(o[1])?.focus(); break;
      case "d": nodes.delete(o[1]); break;
    }
  };
  window.__lz = { apply(ops) { for (const o of ops) step(o); } };
  post(["ready"]);
})();
