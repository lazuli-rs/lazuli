import { createRoot, createOwner, runWithOwner, onCleanup, getOwner } from "@solidjs/signals";
const log = [];
createRoot((dispose) => {
  onCleanup(() => log.push("root-1"));
  const child = createOwner();
  runWithOwner(child, () => { onCleanup(() => log.push("child-1")); onCleanup(() => log.push("child-2")); });
  onCleanup(() => log.push("root-2"));
  dispose();
});
console.log("dispose-order:", log.join(" "));
