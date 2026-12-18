# Stoa code style

Status: mandatory for `stoa-app`, `stoa-core`, and `bench`. Where a convenience conflicts with a rule here, the rule wins unless an exception is recorded in `DECISIONS.md`. `docs/GPUI_PRACTICE.md` remains the source for runtime and performance rules.

## 1. Layout and ownership

- `stoa-app/src/main.rs` is bootstrap only: logging, session check, socket, assets, theme, and the first window. No domain logic, dialogs, file operations, or OS launch helpers belong there.
- One module owns one concern. State lives in the entity that mutates it; do not mirror it elsewhere.
- `workspace/` is the application shell. It owns orchestration and is split by concern: `events`, `watch`, `operations`, `dialogs`, `render`. A new concern gets a sibling module, not another block in `mod.rs`.
- OS, process, and launch behaviour belongs in `platform.rs`. UI modules call it; they do not shell out themselves.
- Cross-module helpers live with the state they operate on. A helper used by one module stays private to that module.

## 2. One implementation

- Search for existing behaviour before adding a function. Extend or generalise the existing one; do not add a near-duplicate.
- No compatibility aliases, duplicate constants, unused re-exports, or parallel state structs.
- Name helpers after the action they perform (`defer_with_window`, `format_binary_size`), not after the caller.
- A shared helper is justified once the same shape appears twice. Extract it at that point; do not wait for a third copy.

## 3. Function shape

- One reason to change per function. Keep functions small enough to read in one screen; split when a block needs a comment to explain it.
- Prefer early returns and `let ... else` over nested `match`/`if` pyramids.
- Pass the narrowest dependency a function needs. Do not pass a whole workspace when a path or entity is enough.
- Keep `render` allocation-free and free of IO, as required by `docs/GPUI_PRACTICE.md`.

## 4. Errors

- `stoa-core` uses typed errors (`CoreError` and module enums). The typed error is part of the API.
- `stoa-app` internals use typed errors where callers branch on them, and `anyhow::Result` at boundaries (platform, startup, theme, status probes).
- Never return `Result<_, String>`. A `String` may be stored as user-facing text in view state, but it is not an error type.
- Convert an error once, at the UI boundary. No `unwrap` or `expect` on a user path; use it only for a proven invariant or in tests.

## 5. Comments

- `///` documents public items and non-obvious invariants.
- No narrative comments that restate the code. Names and types carry the meaning.
- Delete stale comments when the code moves.

## 6. Re-exports and tests

- Re-export a module's public API from its own module. No `pub use old_name as new_name`.
- Tests live beside the code they cover in `#[cfg(test)]` modules.
- A regression test accompanies a bug fix when the bug can recur.

## 7. Verification

Run, in order, and serialise compiler work:

```sh
cargo fmt --check
cargo build --release
cargo test -p stoa-app --lib
```

Use targeted package commands (`-p`) and the gates in `AGENTS.md`; do not run a workspace-wide gate unless asked.
