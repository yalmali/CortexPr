# Changes for Cortex

This is rust-glass 0.5.1 as published on crates.io (MIT OR Apache-2.0), without
its own tests. There are two changes:

- `Context::zoom` makes everything in the window larger or smaller:
  `src/context.rs`, `src/app.rs` and `src/headless.rs`.
- An icon that is not drawn in its own size has no line beside it any more:
  `Painter::icon_with_stroke` in `src/paint.rs`.

When rust-glass has both, delete this folder and the lines
`[patch.crates-io]` in the `Cargo.toml` of Cortex.
