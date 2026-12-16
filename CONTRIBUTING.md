# Contributing to TUIFANA

Thank you for your interest in TUIFANA. Read [docs/DESIGN.md](docs/DESIGN.md) and [docs/PLAN.md](docs/PLAN.md) before making changes so new code stays aligned with the architecture and visual contract.

## Build and check rules

Every commit must pass all three checks cleanly:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Keep `docs/STATUS.md` truthful when finishing or changing capabilities, and paste the real check output lines into its verification log.

## Code quality rules

- **No unsafe code.** The workspace sets `unsafe_code = "forbid"`.
- **No panics on server data.** `unwrap`, `expect`, `panic!`, and unchecked slice indexing are denied outside tests via workspace Clippy lints (`clippy.toml` permits them only inside tests).
- **No hidden stubs.** `todo!` and `unimplemented!` are denied. If a feature is not built yet, say so plainly in `docs/STATUS.md` and report unsupported Grafana options, units, transforms, or panel types visibly on the panel.
- **Pure render crate.** `tuifana-render` must perform no IO and read no system clock. `tuifana-model` and `tuifana-frame` must perform no IO. `tuifana-core` must not depend on terminal libraries.
- **Sanitize untrusted text.** Strip terminal escape sequences and control characters from all server-supplied strings before rendering.
- **Never expose secrets.** Tokens belong only in `TUIFANA_TOKEN`, a token file, or a configured command — never in CLI arguments, logs, caches, sockets, error messages, or snapshots.

## Golden tests

Panel rendering is verified with deterministic visual goldens under `crates/tuifana-render/tests/goldens/`.

- Never accept or bless a golden file without rendering and inspecting it cell by cell for alignment, axis unit consistency, legibility at small sizes, zero overflow, and preservation of series ink.
- Update goldens intentionally with `TUIFANA_UPDATE_GOLDENS=1 cargo test -p tuifana-render`, read the resulting `.golden` files, and re-run `cargo test` without the environment variable.

## Dependencies and originality

- Every new dependency in `Cargo.toml` requires a one-line comment explaining why it is needed and confirming a permissive license (MIT, Apache-2.0, BSD, or ISC).
- Write original code and assets. Do not copy source code, themes, icons, logos, or published dashboards from Grafana or third parties.

## Licensing

Contributions are dual-licensed under the [MIT License](LICENSE-MIT) and the [Apache License, Version 2.0](LICENSE-APACHE).
