# Repository Guidelines

## Project Structure & Module Organization
`src/main.rs` bootstraps the GTK front end and wires high-level flows through `lib.rs`. Keep editor logic in `src/editor.rs`, low-latency input helpers in `src/fast_input.rs`, timing utilities in `src/latency.rs`, and rendering caches in `src/render_cache.rs`. Experimental GPU work lives in `src/bin/quicknote_wgpu.rs` behind the `wgpu-frontend` feature. Use `target/` only for build artifacts; do not check it in.

## Build, Test, and Development Commands
- `cargo check` — fast compile-time validation before pushing.
- `cargo run` — launches the standard GTK client; pass `RUST_LOG=debug` when debugging.
- `cargo run --bin quicknote_wgpu --features wgpu-frontend` — exercises the wgpu pipeline.
- `cargo fmt` and `cargo clippy --all-features` — formatting and linting gates; run both locally before reviews.
- `cargo test` — executes the unit suites (even if small) to prevent regressions.

## Coding Style & Naming Conventions
Follow Rust 2021 defaults with 4-space indents enforced by `cargo fmt`. Prefer snake_case for modules/functions, CamelCase for types, and SCREAMING_SNAKE_CASE for consts. Keep modules focused: editor state logic stays out of rendering, and cross-module data flows through well-typed structs instead of `Rc<RefCell<…>>` shortcuts. Use `env_logger` for diagnostics instead of `println!`.

## Testing Guidelines
Add `#[cfg(test)] mod tests` blocks inside the module under test, name cases after the behavior (`saves_plain_text`, `clamps_cursor_bounds`). When touching input latency or rendering paths, add integration tests in `tests/` (create it if absent) or snapshot harnesses that validate serialized state. Run `cargo test --all-features` before submitting to cover both GTK and wgpu paths.

## Commit & Pull Request Guidelines
Commits should be small, focused, and written in the imperative mood ("Add latency sampler"), mirroring the existing short-title style. Reference issues in the body when relevant and note any feature flags touched. Pull requests must describe user-visible changes, list test commands executed, and include screenshots or GIFs for UI tweaks. If the change gates on the `wgpu-frontend`, explain how reviewers can reproduce it locally.

## Feature Flags & Environment Tips
Enable `wgpu-frontend` only when Vulkan/Metal is available; fall back to the GTK build for minimal dependencies. Set `RUST_LOG=quicknote=trace` and `WAYLAND_DISPLAY`/`DISPLAY` explicitly when debugging compositor-specific bugs.
