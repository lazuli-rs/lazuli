// Solid's own test suite, against Solid's source (default) or against Lazuli's JS build (LAZULI=path/to/module.js)
import { defineConfig } from "vitest/config";
const lazuli = process.env.LAZULI;
export default defineConfig({
  define: { __DEV__: "true", __OBSERVE__: "true", __TEST__: "true" },
  resolve: { alias: lazuli ? [{ find: /^(?:\.\.\/)+src\/(?:(?:core\/)?index|map|core\/error)\.js$/, replacement: lazuli }] : [] },
  test: { globals: true, dir: "./tests", pool: "threads" },
});
