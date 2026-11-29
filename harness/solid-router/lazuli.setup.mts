// Solid Router's tests over Lazuli: the JSX they render is Solid's compiler's, so its `<a href>` and `<form action>`
// are claimed through @solidjs/web. Lazuli's build forwards those claims to its own registry (the router's link state
// and clicks); it finds @solidjs/web here.
import * as web from "@solidjs/web";
(globalThis as any).__lazuliSolidWeb = web;
