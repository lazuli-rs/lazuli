// Solid Router's own tests (copied unchanged into the work folder) over Lazuli's port of @solidjs/signals:
// `@solidjs/signals` is aliased to Lazuli's JS build (LAZULI=path/to/module.js), and solid-js, @solidjs/web and the
// router run on it as Solid's. Their production builds: Lazuli's port has no dev or observe tier, which their
// development builds assume (run.sh sets NODE_ENV=production). Without LAZULI: Solid's own, the baseline.
import { defineConfig, Plugin } from "vitest/config";
import solidPlugin from "@solidjs/vite-plugin";
const lazuli = process.env.LAZULI;
// The router's files the port replaces (PORTED=utils,routing,..): the tests' imports of `../src/<file>.js` get
// Lazuli's build instead of Solid Router's source (router/PORTING.md)
const ported = lazuli ? (process.env.PORTED ?? "").split(",").filter(Boolean) : [];
const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
export default defineConfig({
  plugins: [solidPlugin({ dev: false }) as Plugin],
  define: { __SOLID_SERVER_COMPONENTS__: "true" },
  resolve: {
    conditions: ["module", "browser"],
    alias: [
      ...(lazuli ? [{ find: /^@solidjs\/signals$/, replacement: lazuli }] : []),
      ...ported.map((f) => ({ find: new RegExp(`^(?:\\.\\./)+src/${escape(f)}\\.jsx?$`), replacement: lazuli! })),
      { find: "filesystem-routing/flags", replacement: "/test/fixtures/fs-flags.ts" },
    ],
  },
  ssr: { resolve: { conditions: ["module", "browser"] } },
  test: {
    environment: "jsdom",
    globals: true,
    testTransformMode: { web: ["/\\.[jt]sx?$/"] },
    setupFiles: ["./test/setup.ts", ...(lazuli ? ["./lazuli.setup.mts"] : [])],
    mockReset: true,
    exclude: ["**/node_modules/**", "test/server/**"],
    // (solid-js and @solidjs/web go through vite, so the alias reaches their imports of @solidjs/signals)
    server: { deps: { inline: [/solid-js/, /@solidjs\/web/] } },
  },
});
