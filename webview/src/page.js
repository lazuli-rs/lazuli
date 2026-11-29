// lazuli-webview's page script: applies the host's operations to the DOM, and posts the events of the nodes it
// listens on back to the host (wry's IPC). Ids are the host's; 0 is #app.
(() => {
  const nodes = new Map([[0, document.getElementById("app")]]);
  document.getElementById("app").__lid = 0;
  const at = (id) => nodes.get(id);
  const post = (m) => window.ipc.postMessage(JSON.stringify(m));
  // The host's changes come in numbered batches, by two ways: pushed (`__lz.apply`, after the host's own work) and in
  // the answer to an event (below). An answer carries every batch the page hadn't applied when it asked, so a batch
  // pushed earlier but still queued behind the event is applied first, and skipped when it arrives.
  let applied = 0;
  const batch = (seq, ops) => { if (seq <= applied) return; for (const o of ops) step(o); applied = seq; };
  // A node's listener asks the host and waits (a synchronous request to the page's own origin, the event in a header:
  // Android's WebView hands the host no request body), so the handler runs while the event is still happening: what
  // it prevents or stops is prevented or stopped, and what it changed (a focus moved, a text) is on the page before
  // the event ends. With the event goes what the handler may ask of the page, read now (it can't ask while the page
  // waits): the pointer, the keys held, the focused element, the listening element's box and scroll.
  const times = (window.__lzTimes = []);
  let asked = 0;
  const ask = (m) => {
    const x = new XMLHttpRequest();
    x.open("GET", "/__ev?" + ++asked, false);
    x.setRequestHeader("x-lz", encodeURIComponent(JSON.stringify(m)));
    const t0 = performance.now();
    try { x.send(); } catch (err) { console.error("lazuli-webview: the app didn't answer an event", err); return null; }
    times.push(performance.now() - t0);
    try { return JSON.parse(x.responseText); } catch { return null; }
  };
  const box = (n) => { const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height }; };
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
      const read = {
        value: t?.value, checked: t?.checked, key: e.key,
        shiftKey: e.shiftKey, ctrlKey: e.ctrlKey, metaKey: e.metaKey, altKey: e.altKey,
        clientX: e.clientX, clientY: e.clientY, button: e.button, deltaX: e.deltaX, deltaY: e.deltaY,
        active: document.activeElement?.__lid ?? null,
        rect: n.getBoundingClientRect ? box(n) : null, scrollTop: n.scrollTop, scrollHeight: n.scrollHeight, clientHeight: n.clientHeight,
      };
      const r = ask(["ev", n.__lid, type, t?.__lid ?? null, read, applied]);
      if (!r) return;
      for (const [seq, ops] of r.ops) batch(seq, ops);
      if (r.prevent) e.preventDefault();
      if (r.stop) e.stopPropagation();
    };
    n.__lz[type] = f;
    // (not passive: a handler may prevent a wheel's or a touch's scrolling)
    n.addEventListener(type, f, { passive: false });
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
      // (a measure: the element's box, sent back without waiting, for an effect's next step: a popup's placement)
      case "m": { const n = at(o[1]); post(["rect", o[2], n && n.getBoundingClientRect ? box(n) : null, o[1]]); break; }
      case "d": nodes.delete(o[1]); break;
    }
  };
  window.__lz = { apply(seq, ops) { batch(seq, ops); post(["ack", applied]); } };
  post(["ready"]);
})();
