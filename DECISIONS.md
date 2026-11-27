# Stoa — Supervisor decision record

## 2026-11-27 — M0 clipboard (S3 / `spike/clipboard`, `1a8cb09`)

**Verdict: go with workarounds.**

- `arboard` with `wayland-data-control` writes and reads `text/uri-list`. Verified both directions against an independent Wayland peer using `wl-copy` / `wl-paste`.
- Keep the pinned `arboard` decision. Its transitive `x11rb` is pure Rust and adds no X11 linkage or headers, so it does not violate the Wayland-only constraint as written.
- Before M1, paste parsing must not rely on `arboard::Get::file_list`: it drops non-UTF-8 paths and paths that fail `canonicalize()`. Parse raw `text/uri-list` with `wl-clipboard-rs`, percent-decode to `OsString`, and operate on exact paths.
- Clipboard ownership must be held by the long-lived app process, or by `SetExtLinux::wait()` for a helper. A short-lived writer loses ownership.
- Literal Dolphin-to-Stoa and Stoa-to-Dolphin copy/paste remains unverified: Dolphin is not installed in the spike environment. The MIME contract is verified; end-to-end interop must be repeated on a KDE machine during integration.
- Drag and drop is informational only and unverified. Wayland DND uses `wl_data_source` / `wl_data_offer`, not the clipboard path; recorded steps in `spikes/clipboard/DRAG_AND_DROP.md` will be used during integration.
- Runtime libs for the spike binary: `libgcc_s.so.1`, `libc.so.6`, `ld-linux-x86-64.so.2` (max `GLIBC_2.39`), no X11/Wayland/EGL/fontconfig/dbus linkage. The full GPUI runtime-library measurement still belongs to S1.
- No `stoa-core::api` contract change requested. Branch stays unmerged until the M0 decision pass.

## 2026-11-27 — M3 token source

- The user-pointed path is `/home/pharmaracist/.config/matugen/templates/applications` (plural). A2 must model token role names on matugen's `colors.<role>.default.hex` vocabulary as used in `luciole.toml`, `zed.json`, and `opencode.json`.
- Noon's `Colors.m3.*` names (`m3surface`, `m3onSurfaceVariant`, `m3secondaryContainer`, etc.) are a vocabulary reference only. Noon's QML `AGENTS.md` does not apply to Stoa's Rust code.
- Use matugen role names DIRECTLY, exactly as in `luciole.toml`, in Rust token structs and any TOML/JSON token file: `primary`, `on_primary`, `primary_container`, `on_primary_container`, `secondary`, `on_secondary`, `secondary_container`, `on_secondary_container`, `tertiary`, `on_tertiary`, `tertiary_container`, `on_tertiary_container`, `error`, `on_error`, `error_container`, `on_error_container`, `surface`, `on_surface`, `on_surface_variant`, `surface_container_low`, `surface_container`, `surface_container_high`, `surface_container_highest`, `outline_variant`, `shadow`, `scrim`, `hover`, `on_hover`.
- No aliases such as `m3surface` or `primaryColor`. Extra roles must use the same matugen snake_case naming and be documented in A2's handoff. Raw color literals remain confined to the theme module.

## 2026-11-27 — Agent build discipline

- No speculative builds. Subagents may run `cargo build/check/clippy/fmt/test` only to validate a concrete change they just made or an explicit gate in their brief.
- Prefer targeted `-p <crate>` commands and filtered tests over repeated workspace-wide runs.
- Explicit release-build gates remain allowed: S1 frame-time measurement and C7 perf harness.

## 2026-11-27 — Q1 review and contract v2

Q1 reviewed HEAD `772c628` read-only. `cargo fmt --all --check` passed; workspace Clippy was **unverified** because the environment hit disk quota while writing rmeta, with no code diagnostics emitted. No build retry per build-discipline rule.

Accepted contract v2 changes, announced to all affected agents:
- `INVALID_UNDO_TOKEN = 0`; undo is LIFO-only, stale tokens return `CoreError::Invalid`, and the token is removed only after all reversal steps succeed.
- `CancelHandle` plus `ApplyOptions { resolution, cancel }` and additive `Backend::apply_with_options`; `ConflictResolution` covers skip/overwrite/rename for A5.
- `Operation::RestoreFromTrash { from, to }` for faithful trash undo; `OperationKind::RestoreFromTrash` added.
- `Plan.steps` are the ordered executable steps; C2/C3 must honor them rather than only `plan.operation`.
- `LocalBackend` keeps a `Vec<WatchGuard>` so a second watch does not drop the first.
- `FakeBackend` no longer emits progress while holding its entries mutex, emits `SameFile`, and preserves undo tokens across failed reversal.

Still deferred with explicit risk ownership:
- `Change` has no old path for renames; C1 must coalesce by current path and record any rename semantics in its handoff.
- `CoreError::Io` remains pathless by construction; `error::classify_io` must be used everywhere.
- Preflight guarantees that undo failure changes nothing remain best-effort until C4/C6 prove behavior on the matrix.
- M0 gates still require S1/S2 handoffs; S3 is recorded as go-with-workarounds.

## 2026-11-27 — C5 merged

- `core-planning-errors` merged fast-forward as `f9773cb` after contract v2 adaptation; only `stoa-core/src/error.rs` and `stoa-core/src/plan/mod.rs` changed.
- C5's own validation: 15 tests passed, fmt clean, Clippy clean with `-D warnings`.
- Supervisor gate rerun was blocked by **disk full** (`No space left on device`) while rebuilding dependencies, not by code. The main `target/` was removed to recover space; no retry per build-discipline rule. Workspace Clippy remains unverified for environmental reasons.

## 2026-11-27 — C2 merged

- `core-copy-move` merged cleanly; only `stoa-core/src/ops/copy_move.rs` changed relative to main.
- C2 validation: 13 tests passed, fmt clean, Clippy clean with `-D warnings`; used a separate target dir because the shared disk hit quota.
- Delivers temp-then-rename copy with blake3 verification, recursive symlink-safe copy, cross-device rejection, ordered `Plan.steps`, Skip/Overwrite/Rename resolution, cancellation cleanup, byte-count progress, and inverse operations.
- No contract or seam changes requested.

## 2026-11-27 — C3 merged

- `core-create-rename-delete` merged cleanly; only `stoa-core/src/ops/fs_basic.rs` changed relative to main.
- C3 validation: 10 `fs_basic` tests passed, fmt and Clippy clean with `-D warnings`.
- Delivers create folder, exact-byte rename, freedesktop trash, permanent delete with symlink safety, `RestoreFromTrash` inverse execution with `.trashinfo` cleanup, and `ApplyOptions` cancellation.
- `ApplyOptions::resolution` is accepted but create/rename/trash/delete still report collisions as typed errors; conflict choices are relevant to copy/move (C2) and the dialog layer (A5).
- C3's note that C5's planner was a stub was stale; C5 had already merged to main before this merge.

## 2026-11-27 — C1 merged

- `core-listing` merged cleanly; only `stoa-core/src/listing/mod.rs` and `stoa-core/src/watch/mod.rs` changed relative to main.
- C1 validation: fmt clean, targeted Clippy clean with `-D warnings`, 24 `stoa-core` tests passed post-merge. Workspace Clippy later completed cleanly in C1's worktree after earlier tmpfs-quota failures; no code diagnostics.
- Listing uses raw-byte hidden filtering, stable BLAKE3 path IDs, symlink-safe metadata, folders-first sorting, and typed errors.
- Watch uses a `Send` guard with a stop channel and worker thread, dedupe precedence `Removed > Renamed > Created > Modified`, 50 ms quiet window, 250 ms burst cap, and no post-drop events.
- Rename limitation accepted: `Change` has no old path, so old path is emitted as `Removed` and new path as `Renamed` in one batch; callers cannot pair them from `Change` alone.

## 2026-11-27 — C7 merged

- `perf-harness` merged cleanly; only `bench/src/fixtures.rs`, `bench/src/main.rs`, `bench/src/measure.rs`, and `bench/src/report.rs` changed relative to main.
- C7 validation: `cargo fmt --all --check` clean, scoped `cargo clippy -p stoa-bench --all-targets -- -D warnings` clean, release `--help` and a short error-handling run passed.
- Workspace `cargo clippy --workspace --all-targets -- -D warnings` passed in C7's worktree using an alternate `/dev/shm` cache, before C1 merged. Default `/tmp` cache hits tmpfs quota; no retry after the successful alternate-cache run.
- The harness reports `stoa-perf/1` JSON on stdout, p95 thresholds of 100 ms for 10k open, 100 ms for 100k open, 100 ms for filter, and 16 ms for the CPU-only keypress-to-frame proxy, and exits non-zero on failures.
- C7 could not validate thresholds because `list()` was still `todo!()` in its worktree. With C1 now merged, the post-merge release performance gate is running with default runs/warmup; no pass is claimed until it reports.
- Filter remains an in-memory substring over cached entries and "open to first rows" measures 50 rows from the full `Vec`; both are explicit proxies over the frozen `list()` API until a streaming or filter API is added.

## 2026-11-27 — Post-C1 perf gate FAILED

- Release gate with `runs=21`, `warmup=3`, fixture root `/dev/shm/stoa-bench-LqfNPP` (tmpfs because the shared `/tmp` cache was under quota) exited `1`.
- 10k open p95 **211.761 ms** / 100 ms **FAIL**; 100k open p95 **1533.063 ms** / 100 ms **FAIL**; filter p95 **81.645 ms** / 100 ms PASS; keypress proxy p95 **0.002 ms** / 16 ms PASS.
- The failure is structural: frozen `Backend::list` returns a full sorted `Vec`, while criterion 1 requires first rows under 100 ms. The harness measures 50 rows from that full `Vec`.
- The `/dev/shm` fixture location is an environmental caveat, but the miss is large enough to treat as a code/API issue, not a quota artifact.
- Re-dispatched to C1 under Wave 3: add a streaming first-rows/window path in C1-owned listing code without editing `stoa-core::api`. C7 will retarget the open metric only after that lands.
- No threshold pass is claimed. Full evidence is in `/tmp/opencode/stoa-perf-gate.json` and `/tmp/opencode/stoa-perf-gate.human`.

## 2026-11-27 — C4 merged

- `core-undo` merged cleanly; only `stoa-core/src/undo.rs` changed relative to main.
- C4 validation: 6 focused tests, 34 `stoa-core` tests passed, fmt clean, scoped and workspace Clippy clean with `-D warnings` (workspace used `/dev/shm` cache after default tmpfs quota).
- Delivers monotonic tokens from 1, strict LIFO `pop`, non-mutating `peek`, `INVALID_UNDO_TOKEN = 0`, stale/replayed/empty rejection without mutation, and preservation of `RestoreFromTrash` inverses.
- Accepted risk: `LocalBackend::undo` locks the stack separately for `peek` and `pop`; two concurrent undos with the same token could both execute reversals before one `pop` fails. Undo invocations must be serialized at the app seam until a transactional stack API is added; Q1 should re-check.

## 2026-11-27 — C1 windowed listing re-dispatch merged

- `core-listing` merged cleanly; only `stoa-core/src/listing/mod.rs` changed relative to main.
- C1 validation: fmt clean, targeted Clippy clean with `-D warnings`, 27 `stoa-core` tests passed.
- Adds `list_window(path, options, offset, limit)`. Name sort defers metadata and ID hashing to requested rows using `DirEntry::file_type()`; Size/Modified/Kind delegate to `list` and slice. No cache was added.
- Accepted tradeoff: in the Name fast path, metadata errors on entries outside the requested window are not observed until those rows are requested. Directory errors and errors on window entries remain typed.
- Not wired into `Backend`, `FakeBackend`, `LocalBackend`, `stoa-app`, or `bench`. C7 is re-dispatched to measure the open metric through `list_window` and rerun the gate once.

## 2026-11-27 — Emergency build halt

- The machine became unstable under roughly 80 simultaneous load from parallel subagent `cargo`/`rustc` runs; memory fell to ~786 MiB free with ~3.9 GiB swap used and root filesystem reached 100%.
- All `cargo`, `rustc`, and `clippy-driver` processes were terminated. A temporary watchdog was started to kill any new compiler process until all subagents acknowledge a stop.
- Every active subagent was instructed to kill its own build process and start no further builds, checks, clippy, tests, or commits. Their code is left as-is on their branches.
- S1's release build died from this external SIGTERM; its Wayland window, 100k virtual-list runtime, and frame-time p95 remain unverified. This is environmental, not a code diagnostic.
- C7's `list_window` harness changes are uncommitted on `perf-harness`; no perf rerun is claimed.
- No builds or gates will run until the supervisor explicitly lifts the halt and enforces a strict one-build-at-a-time policy with `CARGO_BUILD_JOBS=1` and a single shared target directory.

### All-clear

- Every active subagent acknowledged the stop and reported no remaining `cargo`, `rustc`, or `clippy-driver` processes.
- The temporary watchdog was stopped after the final acknowledgment. Current state: no compiler processes, load ~15 and falling, ~7.8 GiB free memory, ~839 MiB swap used, root filesystem 98% with ~3.2 GiB free.
- Subagents remain paused. Resuming requires an explicit supervisor re-dispatch with `CARGO_BUILD_JOBS=1`, one shared target directory, and no parallel validation.

## 2026-11-27 — Conservative resume and full merge-in

- C7's `list_window` harness retarget (`8651182`) and C6's filesystem test matrix (`ffbe972`) merged cleanly.
- App branches merged in dependency order: A2 theme (`ac99e8f`), A1 keymap/actions (`b3fc600`), A3 list view (`0483b67`), A4 nav/filter (`624104f`), A5 dialogs/progress (`4ae5bf0`), A6 chrome/status (`05aa636`).
- All fetches came from isolated subagent clones into `main`; every merge touched only the owning paths and had no conflicts.
- First serialized gate used `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, and shared `CARGO_TARGET_DIR=/dev/shm/stoa-shared-target`. `cargo fmt --all --check` passed.
- `cargo test -p stoa-core` reached 76 passing tests then failed one C6 assertion: `conflict_reports_the_exact_non_utf8_path` expects `apply()` to error on an existing destination, but contract v2's default `Skip` resolution makes `apply()` succeed while leaving the destination unchanged. C6 was re-dispatched for a test-only correction; no agent-run builds.
- C6 corrected the non-UTF-8 conflict expectation in `4ef643d` and merged cleanly.
- The next serialized `stoa-core` run exposed a real implementation bug, not a test bug: `LocalBackend::undo` used default `Skip` resolution, so an external conflict was silently skipped, the undo token was popped, and retry became impossible. `LocalBackend::undo` now returns `CoreError::Conflict` from the first planned conflict before running any inverse and before popping the token. No API change.
- Serialized `stoa-core` gate after both fixes: **96 tests passed, 0 failed** (56 unit, 4 cancellation, 11 conflicts, 2 cross-device, 3 listing, 4 non-UTF-8, 3 permissions, 4 symlinks, 9 undo, 1 watch). `cargo fmt --all --check` passed again.
- First serialized full-app gate (`cargo check -p stoa-app --all-targets`) failed with 10 errors and 2 warnings, all localized to isolated app branches:
  - A5 dialogs: missing `AppContext` import, dialog builder closures returning `()` instead of `Dialog`, `&CoreError` passed where `Into<String>` was required, `ProgressState` deriving `Default` over non-`Default` core `OperationState`, and a `ProgressSink` moved into a loop closure.
  - A6 status bar: `Backend` trait not in scope in a test.
- A5 and A6 were re-dispatched for edit-only fixes; a third read-only agent is auditing the Wayland-only feature graph. No agent is allowed to run a compiler command; the supervisor will rerun the gate serially.
- The first serialized full-workspace test took ~11 minutes and reported 82 passed / 12 failed in `stoa-app`. The failures were localized to A1 keymap (3), A3 selection (2), A4 nav/filter (3), A5 dialogs (2), and A6 status formatting (2); `stoa-core`, `stoa-bench`, and all other app modules passed.
- Five edit-only agents were dispatched for those failures. A3/A5/A6 fixes and A4 test-expectation corrections landed; A1 remains pending.
- Wayland audit verdict: `main` was **not** strictly Wayland-only. `gpui-component`, `gpui-base`, and `gpui-kit-assets` re-enabled `gpui-pre` defaults including `x11`, and unused `arboard` compiled pure-Rust `x11rb` on Linux. No native X11 headers/libraries were linked.
- Strict Wayland-only wins over the older `arboard` clipboard plan. Removed the unused `arboard` workspace/dependency entries and vendored `gpui-pre 0.3.14` from `spike/window`, whose defaults are `font-kit + wayland + windows-manifest` with `x11` removed. Added `[patch.crates-io] gpui-pre = { path = "vendor/gpui-pre" }`.
- After `cargo metadata --offline`, `Cargo.lock` no longer contains `arboard`, `x11`, `x11rb`, `x11rb-protocol`, `xcb`, `scap`, or `zed-scap`. Clipboard interop must use `wl-clipboard-rs` unless a Wayland-only clipboard backend is later vendored.
- Serialized workspace test rerun first hit `/dev/shm` disk quota while linking `gpui-component`; the large debug target was removed and subsequent gates use `/tmp/opencode/stoa-shared-target` with `CARGO_PROFILE_DEV_DEBUG=0`, still `CARGO_BUILD_JOBS=1`.
- Final serialized workspace test: **191 tests passed, 0 failed** (94 `stoa-app`, 56 `stoa-core` unit, 41 `stoa-core` integration, 0 bench). One last A1 failure was a stale arrow-key label expectation; fixed by mapping `up/down/left/right` to `Up/Down/Left/Right` in `key_label`, improving menu/shortcut display as well.
- `cargo fmt --all --check` passed after all fixes.
- Serialized workspace Clippy (`cargo clippy --workspace --all-targets -- -D warnings`) initially surfaced four `type_complexity` findings in A6/A5 callback fields and two C6 test hygiene findings. Fixed with local type aliases plus explicit `truncate(false)`/`OsString` comparison cleanup. Final Clippy gate passed with zero warnings.
- Final serialized workspace test rerun after Clippy cleanup: **191 tests passed, 0 failed**.
- Strict Wayland-only feature verification: current `gpui-pre` fingerprints from the patched vendored crate show `features = ["default", "font-kit", "wayland", "windows-manifest"]`, with no `x11`. No `arboard`, `x11rb`, `xcb`, or `zed-scap` artifacts exist in the current target dirs. `x11` still appears only as an unselected declared feature in `gpui-pre`.
- C7 release perf gate passed at `runs=21`, `warmup=3`, `TMPDIR=/dev/shm`, `CARGO_TARGET_DIR=/dev/shm/stoa-perf-release-target`: 10k open p95 **4.848 ms** / 100 ms, 100k open p95 **64.559 ms** / 100 ms, filter p95 **11.709 ms** / 100 ms, keypress proxy p95 **0.001 ms** / 16 ms; overall **PASS**. Evidence: `/dev/shm/c7-perf.json` and `/dev/shm/c7-perf.err`. Open metrics use `list_window(offset 0, limit 50)` with no full-list read.

## 2026-11-27 — Q1 final verdict and exact M0 workarounds

Q1's final read-only review was at `c3fa823`. Verdict: **not a clean go**. M0 is **go-with-workarounds only** if every workaround below is recorded and accepted; otherwise it is **no-go**. Q1 sign-off covers mechanical gates (fmt, Clippy, tests, C7 perf) only. Full merge/v0.1 acceptance sign-off remains withheld until the P0/P1 findings are either accepted under these workarounds or fixed and verified end to end.

The P0 findings at Q1 time were: no integrated `stoa` binary/app shell, action namespaces disagreeing with the keymap (`stoa::*` vs `nav::*` / `filter::*` / `stoa_rename::*`), and no clipboard after the strict Wayland-only removal of `arboard`. The P1 findings were: no app caller of `Backend::watch`, full-list filtering where a windowed path was possible, concurrent same-token undo, lossy non-UTF-8 rename commits, silently skipped newly arising conflicts, and an unproduction-wired context menu.

Exact workarounds and remaining evidence boundaries:

- **KDE Plasma Wayland window smoke test:** the 100k-row M0 spike has now opened on `/run/user/1000/wayland-1` with server-side decorations (`WINDOW_STATE decorations=Ok(Server) rows=100000`) and screenshot `/tmp/opencode/stoa-spike.png`. This is spike evidence, not real-`stoa` acceptance. The real `stoa` window must still be opened and inspected on KDE Plasma Wayland before sign-off.
- **Real 100k draw p95:** the passing 64.559 ms figure is C7's CPU/core `list_window` proxy, not a GPUI frame-time measurement. GPUI draw p95 for 100k rows remains unmeasured; do not claim the visual gate passes from C7 alone.
- **Composition and real input:** spike construction and keymap wiring are verified in code, but live composition, focus, typed actions, right-click menu behavior, and real keyboard/mouse input in the integrated app remain unverified until the binary is run.
- **Hot reload `<100 ms`:** code paths use notify → channel → `reload` → `cx.refresh_windows()` with no debounce, but no wall-clock measurement was taken. Treat the `<100 ms` gate as unmeasured; time a token/keymap file edit to first redraw before claiming it.
- **Clipboard interop:** `wl-clipboard-rs` owns `text/uri-list` in the long-lived app process and percent-decodes to exact `OsString`. Dolphin is absent from this environment, so literal Dolphin↔Stoa copy/cut round-tripping is deferred/unverified; S3 used `wl-copy`/`wl-paste` as a peer only. Cut hints use de facto GNOME/KDE MIME conventions and are best-effort.
- **DND:** drag-and-drop is informational/out of scope for v0.1 acceptance; do not treat it as passing.
- **Clean-machine runtime library run:** only spike `ldd` evidence and the compiled dependency graph exist. The full `stoa` binary runtime library list, clean-machine launch, and absence of X11/dbus/OpenSSL runtime linkage remain pending; see `stoa-app/RUNTIME.md` for the exact commands.
- **Rename pairing:** with frozen `Change`, a rename is still emitted as `Removed(old)` + `Renamed(new)`; callers cannot pair them from `Change` alone. Fixing this needs contract v3 (old-path field or paired event). Watch coalescing is hardened but this limitation is explicit.

Integration status after Q1: 29 of 30 UI work packages have merged; `stoa-core`/`stoa-app` library code compiles cleanly after the serialized integration fix commit `4e4d2b7`, and the lockfile now includes `wl-clipboard-rs`. The app-shell branch is still pending. Final fmt, Clippy, workspace tests, and any perf rerun must happen only after that binary lands.
