// Kobalte's own tests (its files copied unchanged into a work folder: setup.sh) over Lazuli. Kobalte's config
// (packages/core/vite.config.ts), with: `@solidjs/signals` aliased to Lazuli's JS build (LAZULI=path/to/module.js),
// so solid-js, @solidjs/web and the testing library run on Lazuli's reactive core; and each of Kobalte's files the
// port replaces (PORTED=separator/index,..) loaded from that build instead (its exports `kobalte_<file>_<name>`:
// signals-js/src/kobalte.rs). Production builds: Lazuli's port has no dev or observe tier (run.sh sets
// NODE_ENV=production). Without LAZULI: Kobalte's own setup, the baseline.
import path from "node:path";
import solidPlugin from "@solidjs/vite-plugin";
import { defineConfig, type Plugin } from "vitest/config";

const lazuli = process.env.LAZULI;
const ported = lazuli ? (process.env.PORTED ?? "").split(",").filter(Boolean) : [];
// What each ported file exports (the names its importers use)
const EXPORTS: Record<string, string[]> = {
  "polymorphic/polymorphic": ["Polymorphic"],
  "polymorphic/index": ["Polymorphic"],
  "separator/index": ["Root", "Separator"],
  "button/index": ["Root", "Button"],
  "collapsible/index": ["Root", "Trigger", "Content"],
};
const PREFIX = "\0lazuli-kobalte:";
const portedFiles: Plugin = {
  name: "lazuli-kobalte-ported",
  enforce: "pre",
  async resolveId(source, importer, options) {
    if (!ported.length || !importer || source.startsWith("\0")) return null;
    const r = await this.resolve(source, importer, { ...options, skipSelf: true });
    const m = r && r.id.match(/\/packages\/core\/src\/(.+)\.tsx?$/);
    return m && ported.includes(m[1]) ? PREFIX + m[1] : null;
  },
  load(id) {
    if (!id.startsWith(PREFIX)) return null;
    const file = id.slice(PREFIX.length);
    const names = EXPORTS[file];
    if (!names) throw new Error(`harness/kobalte: no exports listed for the ported file ${file} (vitest.config.mts)`);
    const mod = "kobalte_" + file.replace(/[/-]/g, "_");
    return `import * as L from ${JSON.stringify(lazuli)};\n` + names.map((n) => `export const ${n} = L.${mod}_${n};`).join("\n");
  },
};

export default defineConfig({
  plugins: [
    portedFiles,
    solidPlugin({ compiler: "babel", refresh: false, dev: !lazuli, solid: { generate: "dom", omitNestedClosingTags: false, moduleName: "@solidjs/web" } }) as Plugin,
  ],
  test: {
    environment: "jsdom",
    globals: true,
    setupFiles: ["@testing-library/jest-dom/vitest", "./test-setup.ts"],
    isolate: false,
    exclude: ["src/**/*.ssr.test.{ts,tsx}", "node_modules", "dist"],
    transformMode: { web: [/\.[jt]sx$/] },
    // (through vite, so the alias reaches their imports of @solidjs/signals: one reactive core)
    server: { deps: { inline: [/solid-js/, /@solidjs\/web/, /@solidjs\/testing-library/] } },
  },
  resolve: {
    alias: [
      ...(lazuli ? [{ find: /^@solidjs\/signals$/, replacement: lazuli }] : []),
      { find: "solid-js/web", replacement: "@solidjs/web" },
      { find: "@kobalte/utils", replacement: path.resolve(__dirname, "../utils/src/index.ts") },
      // (the tests' helpers from their source too, as Kobalte's config takes utils: no build of the workspace first)
      { find: "@kobalte/tests", replacement: path.resolve(__dirname, "../tests/src/index.ts") },
    ],
    conditions: lazuli ? ["browser"] : ["development", "browser"],
    dedupe: ["solid-js"],
  },
  ssr: { noExternal: true },
});
