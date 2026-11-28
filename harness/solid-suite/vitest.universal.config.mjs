// Solid's universal renderer tests (packages/universal/test, copied unchanged into ./universal): against Solid's own
// universal.ts and solid-js sources (default), or against Lazuli's JS build (LAZULI=path/to/module.js), which then
// stands for both ../src/universal.js (its createRenderer) and solid-js.
import { defineConfig } from "vitest/config";
const lazuli = process.env.LAZULI;
// Solid's packages (a checkout's packages/ folder): SOLID_SRC, set by run.sh
const SOLID = process.env.SOLID_SRC;
const alias = lazuli
  ? [
      { find: /^\.\.\/src\/universal\.js$/, replacement: lazuli },
      { find: /^solid-js(\/attribution)?$/, replacement: lazuli },
    ]
  : [
      { find: /^\.\.\/src\/universal\.js$/, replacement: SOLID + "/universal/src/universal.ts" },
      { find: /^solid-js$/, replacement: SOLID + "/solid/src/index.ts" },
      { find: /^solid-js\/internal$/, replacement: SOLID + "/solid/src/internal.ts" },
      { find: /^solid-js\/attribution$/, replacement: SOLID + "/solid/src/attribution.ts" },
      { find: /^@solidjs\/signals$/, replacement: SOLID + "/signals/src/index.ts" },
      { find: /^@solidjs\/signals\/attribution$/, replacement: SOLID + "/signals/src/attribution.ts" },
    ];
export default defineConfig({
  define: { __DEV__: "true", __OBSERVE__: "true", __TEST__: "true" },
  resolve: { alias, conditions: ["development", "browser"] },
  test: { globals: true, dir: "./universal", environment: "jsdom", pool: "threads" },
});
