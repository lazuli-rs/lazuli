# Reference behaviour from Solid itself

Each `.mjs` here runs a scenario against the published `@solidjs/signals@2.0.4`, and its `.out` is what Solid
printed. The Rust tests in `tests/` run the same scenarios on the port and compare against these outputs.

To regenerate: in an empty folder, `npm install @solidjs/signals@2.0.4`, copy the `.mjs` files in, and run
`node <file>.mjs > <file>.out`.
