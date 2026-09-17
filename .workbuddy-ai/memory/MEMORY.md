# nekoray_tui4_rust — project notes

## Toolchain

- `cargo`/`rustc` are **not on the default PATH**. Use `export PATH="/opt/homebrew/bin:$PATH"`.
- Pinned toolchain is 1.98.1 (`rust-toolchain.toml`); Homebrew rust 1.98.1 satisfies it.
- Workspace lints: `unsafe_code = forbid`, clippy `all` + `pedantic` at warn. CI runs
  `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, so new code must be
  pedantic-clean (`doc_markdown` backticks, `too_many_lines` < 100, no `as` casts, etc.).

## Gate commands (mirror CI)

```
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/verify-static.py
```

## Known pre-existing failures (NOT caused by new changes)

- `cargo clippy -- -D warnings` fails on `crates/neko-domain/src/server.rs` (`obfuscated_if_else`,
  `match_same_arms`) and ~599 warnings exist workspace-wide under the local clippy 0.1.98. Verify new
  code by grepping clippy output for the changed file paths rather than requiring a green workspace run.
- `cargo test -p neko-tui` fails 2 tests in `crates/neko-tui/src/traffic.rs`
  (`labels_use_visible_peak_not_latest_sample`, `visible_peak_stays_until_the_peak_leaves_the_visible_window`).
  Reproduced with changes stashed.
- `scripts/verify-static.py` always fails the last check "repository has no generated build caches"
  because `target/` and `.git` exist in a working copy. 70 other checks pass.

## Conventions

- Architecture decisions live in `docs/adr/ADR-NNNN-*.md` with `Status`/`Date`/`Context`/`Decision`/
  `Consequences`. Next free number after 0021.
- `CHANGELOG.md` has an "Unreleased — iteration N" section; new work gets a verbose bullet there.
- Import fixtures live in `fixtures/import/<case>/input.txt` and are loaded with `include_str!` or via
  `CARGO_MANIFEST_DIR/../../fixtures/...`.
- Do **not** embed bracketed JSON in `r#"..."#` raw strings inside `.rs` files — the static verifier's
  naive delimiter scanner desyncs on them.
