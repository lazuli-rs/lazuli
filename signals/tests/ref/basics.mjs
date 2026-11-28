import { createSignal, createMemo, createEffect, createRenderEffect, flush, createRoot, untrack, onCleanup } from "@solidjs/signals";
const log = [];
const [a, setA] = createSignal(1);
setA(2); log.push("read after set, before flush: " + a()); flush(); log.push("after flush: " + a());
const [b, setB] = createSignal(1);
const m = createMemo(() => b() * 2);
log.push("memo: " + m()); setB(5); log.push("memo before flush: " + m()); flush(); log.push("memo after flush: " + m());
createRoot(() => {
  createEffect(() => b(), (v, prev) => { log.push(`effect ${v} prev ${prev}`); return () => log.push(`cleanup of ${v}`); });
  createRenderEffect(() => b(), (v) => { log.push(`render effect ${v}`); });
});
log.push("-- created"); flush(); log.push("-- flushed"); setB(6); log.push("-- set 6"); flush(); log.push("-- flushed");
const [c, setC] = createSignal(1);
const d = createMemo(() => { log.push("memo d runs"); return c() + untrack(() => b()); });
d(); setC(2); setC(3); flush(); log.push("d = " + d());
console.log(log.join("\n"));
await Promise.resolve();
