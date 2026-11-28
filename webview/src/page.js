// lazuli-webview's page script: applies the host's operations to the DOM, and posts the events of the nodes it
// listens on back to the host (wry's IPC). Ids are the host's; 0 is #app.
(() => {
  const nodes = new Map([[0, document.getElementById("app")]]);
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
      if ((type === "click" && n.tagName === "A") || type === "submit") e.preventDefault();
      const t = e.target;
      // (what this field said, as the host will hear it: its echo may come back after more typing)
      if (t && typeof t.value === "string") (t.__lzSent ??= []).push(t.value);
      post(["ev", n.__lid, type, t?.__lid ?? null, { value: t?.value, checked: t?.checked, key: e.key }]);
    };
    n.__lz[type] = f;
    n.addEventListener(type, f);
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
      case "i": at(o[1]).insertBefore(at(o[2]), o[3] === null ? null : at(o[3])); break;
      case "r": at(o[1])?.remove(); break;
      case "f": at(o[1])?.focus(); break;
      case "d": nodes.delete(o[1]); break;
    }
  };
  window.__lz = { apply(ops) { for (const o of ops) step(o); } };
  post(["ready"]);
})();
