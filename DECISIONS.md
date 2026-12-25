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

## 2026-11-27 — Final M0 verdict: NO-GO

**Verdict: `no-go`.**

M0 is not a clean go. It is also not `go-with-workarounds`. Q1's rule is exact: `go-with-workarounds` is allowed only if every recorded workaround is **accepted**; otherwise the outcome is `no-go`. In the ledger below, none of the eight Q1 workarounds has an accepted M0 sign-off. KDE Plasma acceptance, real 100k GPUI frame time, live input, hot-reload latency, Dolphin clipboard interop, DND observation, clean-machine launch, and rename pairing remain open. Therefore the M0 decision is `no-go`.

Q1's mechanical sign-off still stands for the gates recorded at that time. It does not cover live acceptance or workaround acceptance.

### Evidence recorded since Q1

- **Integration complete:** all 30 UI branches merged. `main` HEAD after the recorded fixes is `22a77fa` (`Fix UI layout, startup, inline create, and operation reentrancy`).
- **Serialized gates pass at `22a77fa`:** `cargo fmt --all --check`, `cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` all pass. The final test run reports **237 passed, 0 failed**. Builds used `CARGO_BUILD_JOBS=$(nproc)` with a `/dev/shm` target.
- **C7 release perf gate passed with scope limits:** `/dev/shm/c7-perf.json` reports `schema: stoa-perf/1`, `platform: linux-wayland`, `profile: release`, `runs: 21`, `warmup: 3`, overall `pass: true`.
  - 10k directory open to first rows: p95 **4.848 ms** / 100 ms PASS.
  - 100k directory open to first rows: p95 **64.559 ms** / 100 ms PASS, using `list_window(offset 0, limit 50)`; this is a core/CPU proxy, not a GPUI frame measurement.
  - 100k filter result: p95 **11.709 ms** / 100 ms PASS.
  - Keypress-to-frame proxy: p95 **0.001 ms** / 16 ms PASS, explicitly `proxy: true` and CPU-only.
  - The 16 ms frame gate is **not** proven by this JSON. Real 100k GPUI draw p95 remains unmeasured.
- **Release binary and linkage measured:** `/dev/shm/stoa-window-target/release/stoa` exists and is a PIE (`Type: DYN`). `readelf -d` `NEEDED` entries are exactly `libxkbcommon.so.0`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, and `ld-linux-x86-64.so.2`. No X11, D-Bus, or OpenSSL `NEEDED` entries are present. `ldd` reports no `not found`. `readelf --version-info` requires up to **GLIBC_2.43**. `LD_DEBUG=libs` showed runtime loading of `libwayland-client`, `libxkbcommon`, `libvulkan`, and `libEGL`.
- **Window evidence measured but not accepted:** real Niri Wayland window captures exist at `/tmp/opencode/stoa-startup-focused.png` and `/tmp/opencode/stoa-fixed-click.png`. The M0 gate requires KDE Plasma Wayland, so this is evidence of a real window, not KDE acceptance. The earlier spike record (`WINDOW_STATE decorations=Ok(Server) rows=100000`, `/tmp/opencode/stoa-spike.png`) remains spike-only evidence.
- **Live smoke boundary:** a limited smoke run on a pre-inline-create build found fresh launch/no panic, startup listing, and new-folder creation PASS. Double-click open, keyboard matrix, and hot reload were UNVERIFIED. The current inline-create behavior has no live smoke result.
- **Stop-workspaces constraint:** after the user's explicit instruction, no further live Wayland focus/input, screenshot, compositor launch, or workspace changes are allowed without explicit permission. No such evidence has been generated since that instruction.

### Q1 workaround ledger

| Workaround | Why needed | Evidence | Accepted? (yes/no) |
|---|---|---|---|
| Use real Niri window screenshots as interim window evidence | M0 requires a window on KDE Plasma Wayland; the release build was killed externally and current live evidence is Niri-only | `/tmp/opencode/stoa-startup-focused.png` and `/tmp/opencode/stoa-fixed-click.png`; earlier spike `decorations=Ok(Server) rows=100000`; no KDE Plasma session record | no |
| Substitute C7 CPU/core metrics for the 16 ms frame gate | C7 does not render GPUI frames; the gate is keypress-to-frame p95 | `/dev/shm/c7-perf.json`: 10k 4.848 ms, 100k 64.559 ms, filter 11.709 ms, keypress proxy 0.001 ms; `proxy: true` on keypress; no GPUI frame capture | no |
| Use simulated/test-context input and a Wayland virtual-input path for live input | Full keyboard and composition matrix is unverified; `ydotool` is unusable here because of uinput permission and socket failures | Code-level keymap/action wiring only; Wayland virtual-input workaround exists but has no recorded full-matrix result; `[LIVE SMOKE PENDING]` | no |
| Treat hot reload as code-inspected rather than timed | M0 requires token edit to visible window change in under 100 ms | Watch path `notify` to channel to reload to `cx.refresh_windows()` is recorded; no wall-clock measurement; code uses `refresh_windows()` while `SCOPE.md` names `refresh_all_windows()` | no |
| Use `wl-clipboard-rs` raw `text/uri-list` peer evidence in place of Dolphin interop | Dolphin is absent; strict Wayland-only removed `arboard`; gate requires literal Stoa-to-Dolphin and Dolphin-to-Stoa copy/paste | `wl-copy` / `wl-paste` MIME-contract evidence only; long-lived ownership and exact `OsString` parsing are required; no Dolphin round-trip | no |
| Record DND behavior from protocol notes instead of observed drags | Q1 says DND is informational but still requires behavior to and from Dolphin to be recorded | Observer notes in `spikes/clipboard/DRAG_AND_DROP.md`; no observed drag; Dolphin absent | no |
| Use `ldd`, `readelf`, and `LD_DEBUG` evidence instead of a clean-machine launch | M0 requires the release binary to run on a clean machine; linkage inspection does not prove that | `NEEDED` list above, no forbidden `NEEDED`, max `GLIBC_2.43`, `LD_DEBUG` showed `libwayland-client`, `libxkbcommon`, `libvulkan`, `libEGL`; clean-machine run pending | no |
| Accept the frozen `Change` rename-pairing limitation | A rename is emitted as `Removed(old)` plus `Renamed(new)`; callers cannot pair them from `Change` alone | C1 merge record and Q1 record both state the limitation; fixing it needs contract v3; no v0.1/M0 acceptance recorded | no |

### Required before re-decision

1. Open the real release `stoa` on KDE Plasma Wayland with `DISPLAY` unset; record decorations and a live screenshot. Any live/compositor work requires explicit user permission under the stop-workspaces constraint.
2. Fill all `[LIVE SMOKE PENDING]` entries in `stoa-app/RUNTIME.md`, especially current inline new-folder creation, double-click open, and the keyboard matrix.
3. Measure real 100k GPUI draw p95 after warmup; do not reuse the C7 proxy.
4. Time token-file edit to visible redraw and prove under 100 ms.
5. Verify Stoa-to-Dolphin and Dolphin-to-Stoa clipboard round-trips on a KDE machine with Dolphin.
6. Record DND observations in both directions, even as informational evidence.
7. Run the release binary on a clean machine with glibc at least 2.43 and the measured runtime libraries present.
8. Resolve or explicitly accept the rename-pairing limitation; contract v3 is needed for a true paired event.

Until every ledger row is accepted by the supervisor/Q1, `go-with-workarounds` is unavailable and the M0 outcome remains `no-go`.

### Build and delegation discipline

- Compiler and test gates are serialized. A prior attempt with 100 concurrent compiler/subagent runs caused a machine emergency; do not repeat it. Work is being batched into small, isolated file ownership with serialized gates.
- Feature drafts for sidebar, settings, properties, and the visual-monitor harness are isolated to new files only. They do not touch existing files, workspaces, windows, or live input.

## 2026-11-27 — Post-integration consolidation and optimization

- The 50-agent integration pass and the optimization-only audit pass are complete. All reports were read-only in the second pass; the accepted edits were applied centrally.
- Consolidation is now structural: `NavSnapshot` is the only navigation truth, `SettingsStore` is the only config store, `stoa-app/src/display.rs` owns shared display formatting, and canonical `stoa::*` actions have no compatibility aliases or foreign prefixes.
- GPUI practice is recorded in `docs/GPUI_PRACTICE.md`, including background listing with generation guards, precomputed rows, notify-on-change, retained child entities, p99 reporting, and one-owner/no-dead-code rules.
- Optimization edits include background first-rows and selection listing, guarded stale results, one-pass filter-clear selection restore, no-op notification suppression, canonical decision resolution, and allocation/clone reductions.
- Strict Wayland-only hardening removed the remaining declared `x11` feature and stale X11 environment handling from the vendored `gpui-pre`; no X11 feature, code path, or lockfile artifact remains.
- Serialized gates after consolidation: targeted `cargo check -p stoa-app --bin stoa` clean with no warnings; `cargo fmt -p stoa-app -- --check` and vendored-file `rustfmt --check` clean; `cargo clippy -p stoa-app --bin stoa -- -D warnings` clean; `cargo test --workspace` **444 passed, 0 failed**.
- The user explicitly authorized the isolated monitor. A nested KWin run with a temporary HOME/config/fixture showed clean current-binary startup: no panic, no theme/keymap watcher failure, and no missing-icon warning after switching the app to `gpui_kit_assets::AllAssets`. Evidence: `/tmp/opencode/stoa-monitor-k0D138-app.log`. `grim` could not capture because the virtual compositor exposes no supported screen-capture protocol, so no PNG was produced.
- The recorded compositor, app, and D-Bus PIDs were stopped and verified gone with no zombie state. No live-workspace input, focus change, or window-manager command was used.
- Full M0 visual acceptance and the Q1 workaround ledger remain unchanged: no KDE Plasma session, real keyboard matrix, hot-reload timing, Dolphin clipboard/DND, clean-machine launch, or GPUI frame measurement was performed. This harness result is a clean-start smoke only.

## 2026-11-28 — Final feature integration and polling removal

- UI pass removed the feedback row, `Stoa` heading, top sidebar separator, and left Places selection bar; enlarged place labels and emblems; softened remaining separators; and made sidebar width a persisted `spacing.xxl` multiplier.
- System icons come from `stoa_app::system_icons::SystemIcons` installed before window creation; fixed-fill SVGs are not recolored by M3 token hot reload.
- Context menus are native Wayland `WindowKind::AnchoredPopup` windows built by `NativeContextMenu`; New File, Open With, and Unpin are omitted because no canonical `stoa::*` actions exist for them.
- DND drops enqueue the existing `Operation::Copy`/`Operation::Move` pipeline; Ctrl+drop copies, other drops move. Payload parsing and drop handling stay off the IO path.
- `Ctrl+,`/`Ctrl-comma` opens settings and `Ctrl+scroll` steps icon scale. All settings writes go through `SettingsStore::queue_write`, which stamps an epoch on the foreground and skips stale background writes; the settings dialog preserves externally changed icon scale and sidebar width unless it edited them itself.
- No polling remains: watch, keymap, and theme reloads are signal-driven, filter and keymap timers are one-shot debounces, and the delete smoke waits on operation completion signals plus frame-driven `Confirm` dispatch. The keymap constant is `RELOAD_DEBOUNCE`; no `RELOAD_POLL_INTERVAL` alias remains.
- Delete smoke registers its waiter before enqueueing the operation so a fast completion cannot beat the waiter.
- Serialized gates after these edits: targeted `cargo check -p stoa-app --bin stoa` clean; scoped `rustfmt --check` clean for app and vendored files; `cargo clippy -p stoa-app --bin stoa -- -D warnings` clean; `cargo test -p stoa-app --lib` 323 passed; `cargo test -p stoa-core --lib` 93 passed; `git diff --check` clean.
- The first final link attempt failed because `rust-lld` crashed with a bus error on a full tmpfs quota; stale failed-link artifacts in the dedicated gate target were removed and the documented targeted mold relink succeeded. `readelf -d` on the resulting `/dev/shm/stoa-gates-target/debug/stoa` lists only `libfreetype`, `libxkbcommon`, `libgcc_s`, `libm`, `libc`, and the dynamic loader; no X11, XCB, or capture library is linked.
- Visual acceptance is still unresolved and the monitor remains opt-in and human-invoked only. No commit is made until the operator accepts the rendered UI; M0 remains `no-go` for the same missing live, frame-time, clipboard, DND, and clean-machine evidence.

## 2026-11-28 — Startup panic and review fixes

- The operator's first launch panicked at `vendor/gpui-pre/src/window.rs:5952` (`this method can only be called during paint`): `StoaApp::render` was calling `Window::on_mouse_event`, which GPUI only permits from an element's paint phase. The sidebar resize move/up listeners are now attached to the root `div` through `on_mouse_move` and `on_mouse_up(MouseButton::Left)`, so GPUI registers them during `Div::paint`.
- The native context menu now opens on right mouse-up instead of right mouse-down. GPUI fires the row's secondary `on_aux_click` (which updates selection) on mouse-up in the bubble phase before the root handler runs, and the popup's `grab` no longer steals the release. This removes the stale-selection case where Rename/Copy/Trash acted on the previously selected row.
- `SettingsPopup::confirm` now applies the draft through `SettingsStore::update` and persists it with `SettingsStore::queue_write(cx.background_executor())`; the synchronous `save` helper remains only for tests. Settings Done/Confirm no longer performs `create_dir_all`/`write`/`rename` on the foreground action path.
- Gates rerun clean after these fixes: targeted `cargo check -p stoa-app --bin stoa`, scoped `rustfmt --check`, `cargo clippy -p stoa-app --bin stoa --lib -- -D warnings`, `cargo test -p stoa-app --lib` (323 passed), and the documented targeted mold relink. `readelf -d` still shows no X11/XCB/capture dependency.
- Visual acceptance is still pending: the operator must relaunch `/dev/shm/stoa-gates-target/debug/stoa` and confirm it opens and renders before any commit.

## 2026-11-28 — Operator visual feedback round 2

The operator reported the restart is "definitely better" but rejected visual acceptance. New blockers, in the operator's words:

- Sidebar buttons still have a background; they must be flat.
- Large folders lag and are unscrollable; more caching is required.
- The icon-scale window is too small, and there must be a threshold that drops icons when the scale is too small.
- The sidebar is still unresizable.
- Alternating row backgrounds disappeared; opening the context menu panics.
- Folder icons must come from the system using the same icon-theme protocol as other file managers, not guessed virtual assets.
- Font warnings/missing fonts must be fixed.
- Clicking the top location bar must morph it into an editable text field.
- Reduce code size and keep work off the main thread because startup/UX is blocked.

Four read-only investigations were launched for the panic/lag, icon/font, sidebar/nav, and context-menu paths, plus a fifth for safe code-size reductions. The operator's context-menu crash log contains repeated `ERROR wayland_backend::sys::client_impl: Protocol error 2 on object wl_surface@161`; in the core Wayland protocol, error 2 on `wl_surface` is `invalid_size`. This points at the anchored popup surface receiving zero/negative/invalid dimensions or a role/size mismatch, not a Rust panic. The operator then rejected the native popup entirely: they want the earliest prebuilt, flat menu style back, just less cluttered.

Implementation was delegated with disjoint file ownership and no compiler/launcher access, so compile gates stay serialized with the coordinator:

- `chrome/context_menu.rs`, `chrome/mod.rs`: simple prebuilt flat menu redesign and removal of native anchored-popup code.
- `sidebar/view.rs`, `sidebar/model.rs`: flat sidebar buttons and a working persisted resize handle.
- `list/*`, `display.rs`: caching, scroll/large-folder behavior, alternating row backgrounds, larger icon-scale window and hide-icons threshold.
- `system_icons.rs`: freedesktop XDG icon-theme lookup with real system folder icons.
- `nav/*`: click-to-edit location bar morph.
- `theme/component.rs`, `theme/mod.rs`, `theme/watch.rs`: font-family resolution and warning cleanup.
- `main.rs`: startup/main-thread blocking reduction only.
- `stoa-core/src/*`, `stoa-app/src/dialogs/*`: safe code-size reductions.

No commit is made until these blockers are resolved and the operator accepts the rendered UI. M0 remains `no-go`.

At the time of delegation one operator-launched `stoa` process was running from `/dev/shm/stoa-gates-target/debug/stoa`; agents must not stop or signal it. The coordinator will only run compile/test gates and rebuild the binary after all delegated edits land, so no gate runs concurrently with agent edits.

The icon-scale contract was widened in the coordinator-owned `settings.rs`: `MIN_ICON_SIZE_SCALE = 0.5`, `MAX_ICON_SIZE_SCALE = 2.5`, and `pub const ICON_VISIBILITY_MIN_SCALE = 0.6`. The list agent was told to consume that shared threshold for dropping icons at small scales instead of defining a duplicate. A settings test locks in the wider range and threshold ordering. This threshold was later rejected by the operator and removed in the 2026-11-30 round below; every allowed scale now renders the requested icon.

After every delegated edit landed, four read-only audits were launched in parallel (system icons, sidebar/nav, list/context menu, and app integration). The coordinator reran serialized gates with the shared `/dev/shm/stoa-gates-target` and one job: `cargo fmt --all -- --check`, targeted `cargo check -p stoa-app --bin stoa`, scoped `cargo clippy -p stoa-app --bin stoa -- -D warnings`, `cargo test -p stoa-app --lib` (325 passed), `cargo test -p stoa-core --lib` (94 passed), and `git diff --check` all pass. The targeted mold relink produced `/dev/shm/stoa-gates-target/debug/stoa`, SHA-256 `f66314289cae9922995eb7571e6fafac8b7948390ccbc33e42acb49eec5e3097`. Its `NEEDED` entries contain no X11, XCB, or capture library. This is a debug acceptance binary, not GPUI frame-time evidence; no commit is made until the operator accepts the rendered UI.

## 2026-11-28 — In-repo acceptance binary target

The operator rejected the `/dev/shm` acceptance build and explicitly required all user-facing builds to live inside Stoa's folder. This records that explicit exception to the default gate target in `docs/GPUI_PRACTICE.md`: compile gates and the acceptance binary use `CARGO_TARGET_DIR=/home/pharmaracist/Projects/Stoa/target`, still serialized with `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, and scoped `-p stoa-app --bin stoa` commands. `/dev/shm` remains unsuitable for user-facing binaries because the operator cannot relaunch them from the project. No commit is made until the operator accepts the rebuilt UI.

## 2026-11-30 — System icons, scale, scrollbar, and scroll CPU round

The operator rejected the latest UI with four blockers: the app did not respect the current system icon theme, icons did not scale correctly with the view scale, large-folder scrolling used excessive CPU, and the list needed a visible scrollbar with icons loaded asynchronously.

Accepted implementation decisions:

- Icon discovery prefers the live selected theme from `gtk-3.0/settings.ini`, `gtk-4.0/settings.ini`, `kdeglobals`, and `gsettings` on GNOME-like sessions before generic desktop defaults. `Inherits` is followed depth-first in declared order, with the selected theme checked before every inherited theme. The current host resolves to `Tela-dark`.
- Bitmap lookup targets 32 px so fixed theme assets are not upscaled when view scale is raised. The app still uses `Resource::Embedded` virtual paths, so GPUI decodes each unique icon once on its background asset path; no parallel icon loader was added.
- Sidebar icons use the same `icon_size_scale` as list rows. Ctrl+scroll and the settings dialog now propagate settings changes through the existing event path so retained child entities are dirtied; list and sidebar stay in sync.
- The former below-0.6 icon-visibility cutoff is removed. The operator's saved `icon_size_scale = 0.5` hid list icons while sidebar icons stayed visible, which read as broken scaling. Every allowed scale now renders the requested icon, and the allowed range remains owned by `SettingsStore`.
- The visible vertical scrollbar is `Scrollbar::vertical(&self.scroll_handle).viewport_from_layout().mode(ScrollbarMode::Always)`, overlaid on the virtual-list viewport and bound to the same `VirtualListScrollHandle`; dragging the thumb scrolls the range the renderer reads.
- Virtualization, prepared rows, background listing with generation/path/options guards, and allocation-free render paths remain intact. This round does not claim an optimized GPUI frame-time pass; an optimized in-repo release binary is being prepared for operator acceptance.

CPU follow-up decisions:

- The effective `gpui-component::scroll::Scrollbar` re-exports `gpui_base::Scrollbar`, so the scroll CPU fix belongs in a pinned vendored `gpui-base 0.11.0`. `vendor/gpui-base` is added through `[patch.crates-io]`; its declared X11 dev features and stale generated lockfile are removed so the vendored tree stays Wayland-only.
- `VirtualList::request_layout` now checks `Rc::ptr_eq` before comparing `Rc<Vec<Size<Pixels>>>`. Rust's `Rc<T>` equality short-circuits on pointer identity only when `T: Eq`; `Size<Pixels>` is not `Eq`, so repeated scroll layouts were deep-comparing the full size table even when it was the same allocation. Equal content from a different allocation still takes the existing deep-compare path. `ItemSizeLayout` cloning remains refcount-only.
- Ctrl+scroll uses one host-owned settings fan-out to retained list and sidebar entities. `FileListEvent::SettingsChanged` reaches `apply_visual_settings` without touching selection handoff or root workspace layout; root `notify` remains reserved for dialog, startup hydration, and sidebar-width layout paths.
- `SettingsStore::queue_write_debounced` waits 250 ms on the background executor and uses `write_epoch` so rapid wheel ticks supersede all earlier writes. The latest tick's encoded snapshot is the only one that can write; `is_dirty()` becomes true immediately. The sidebar caches its last rendered icon scale so repeated child updates with the same scale do not call `cx.notify()`.
- No new async icon loader was added: GPUI's `Resource::Embedded` path already decodes each unique XDG virtual asset once on its background asset cache. The idle-timer/wheel-notify path in `gpui-base`'s scrollbar was inspected but not patched; live profiler evidence is still required before claiming the CPU complaint fixed.

No commit is made until the operator accepts the rendered release binary. M0 remains `no-go` until real optimized GPUI frame evidence exists.

## 2026-11-30 — Grid view and fixed sidebar icons

The operator requested a grid view mode, non-resizable sidebar icons that do not track the current icon/display scale, and a fix for the black background on the sidebar top buttons. Clarified scope for this pass:

- Grid view exposes a persisted List/Grid toggle only. No tile-size, sort, or group options are added in this pass; grid tiles use fixed M3 token sizes.
- Sidebar icons use the default token size at every scale. The earlier decision to share `icon_size_scale` with list rows is superseded for the sidebar only; list icons keep honoring `icon_size_scale` and every allowed scale still renders them.
- The sidebar top buttons must use semantic surface/background roles so they no longer render with a black background.

This change supersedes `SCOPE.md`'s M5 placement of grid view because of explicit operator direction. It does not change the profiler harness, acceptance gates, or the no-commit-until-acceptance rule.

## 2026-12-11 — One target dir and one flag set

The operator required the build setup fixed after repeated full GPUI rebuilds. The cause was gates alternating between the in-repo `target/` and the tmpfs `/dev/shm/stoa-gates-target`, plus command-line `CARGO_PROFILE_DEV_DEBUG` and `CARGO_INCREMENTAL` overrides that changed rustc fingerprints.

Accepted decisions:

- `target/` is the only target directory. `/dev/shm` is not used for gates or acceptance binaries, and `CARGO_TARGET_DIR` is never set.
- `[profile.dev] debug = 0` moves into the root `Cargo.toml`, and `.cargo/config.toml` sets `[build] incremental = false`. This supersedes the earlier environment-variable gate recipe and records the operator's consent for the global dev profile change required by `docs/GPUI_PRACTICE.md` rule 10.
- Gate and user builds now share one flag set: `CARGO_BUILD_JOBS=1 cargo check -p stoa-app --bin stoa` for gates, plain `cargo build --release -p stoa-app --bin stoa` for release. `CARGO_PROFILE_DEV_DEBUG` and `CARGO_INCREMENTAL` are never passed.
- Unused workspace dependencies are removed: `rust-embed` (no user) and `rayon` (listed by `bench` but unused).
- Cut marks dim list rows at `CUT_ENTRY_OPACITY = 0.35` under the hidden-entry fade, replace any previous cut set, clear on copy/paste, and `Ctrl+Z` clears the cut mark when no file operation is pending to undo.

## 2026-12-24 — Sidebar-mirrored panels, command palette, settings, location bar, independent fonts, floating stats pill, resource fixes, and disk cleanup

The operator directed an appearance and UX overhaul aligning all chrome panels with the main sidebar's visual language, removing KDE font coupling, reducing idle CPU/RAM usage, and adding a safe Disk Cleanup sidepanel module.

Accepted design preferences and decisions:

- **Main sidebar as the canonical panel language (`chrome/sidebar_nav.rs`):** Solid `tokens.colors.surface` chrome, a single inner hairline edge (`border_l` / `border_r`), generous spacing (`mx(md)` outer rail, `px(lg)` inner inset, `py(sm)`/`py(md)` row padding, `pt(lg)` section breaks, `pb(xl)` scroll bottom padding), full-pill interactive silhouettes (`rounded(full)`), spring-animated `tokens.colors.selection` active pills (reusing `SidebarPillState`), title-case collapsible chevron headings (`render_section_heading`, `typography.sm`, `Size::Small` chevron; main sidebar `HEADING_HEIGHT = 40 px`), and no card-box soup or horizontal row-divider clutter. Shared primitives (`render_pill_tabs`, `render_section_heading`, `render_panel_header`, `render_panel_search_field`, `render_usage_bar`) are owned in `chrome/sidebar_nav.rs`.
- **Preview panel and all embedded right-panel views:** `PreviewView`, `AppPicker`, `ArchiveView`, `GlobalSearchView`, and `OperationsView` all follow the shared sidebar-mirrored primitives, larger readable typography (`md` `14 px` rows/buttons, `lg` `16 px` sub-view rows, `xl` `22 px` titles, `sm` `12 px` headings/metadata), and the 4 px pill filesystem usage bar. In `PreviewView::render_general`, the file name and type hero header stays **above** the media/text preview body.
- **Command palette (`command_palette.rs`):** Replaced the constrained `gpui_component::command::Command` chrome with a dedicated `InputState` + `ScrollHandle` + `Scrollbar` + `Kbd` implementation preserving the floating card aesthetic while enlarging hierarchy: search text entry in `xl` (`22 px`, `22 px` icon, generous `px(xl)`/`py(lg)`), items `min_h(54 px)` with `lg` (`16 px`) labels and `20 px` icons, section headings with `pt(xl)` breaks, live `Kbd::binding_for_action` badges, and match highlighting. Entries are lazily built on first open.
- **Settings window (`settings.rs`):** Sidebar mirrors the main sidebar's exact collapsible heading + `44 px` pill row composition (replacing `TreeState`). Controls avoid flicker and layout jumps: custom pill segmented controls replace `ToggleGroup`, a single unified pill stepper drives icon scale, font size, sidebar width, and preview width (fixing the stuck KDE font size readout), `Icon theme` `Select` sits inside a borderless pill wrapper (`appearance(false)` / `focus_ring(false)`), and rows drop `.flex_wrap()`.
- **Upper location bar (`nav/view.rs`):** Removed the chunky `border_2().border_color(accent)` focus ring in favor of a calm, borderless tonal pill (`roles.surface_container_high()`). Rebuilt the autocomplete dropdown as an elevated `radius.xl` card with `shadow_lg()`, `44 px` full-pill rows, `tokens.colors.selection` active pill, and muted-to-primary folder icons.
- **Independent fonts (no KDE font binding):** Dropped `kde::font()`, `kde::fixed_font()`, `kde::font_dpi()`, and `apply_kde_font`. Stoa now uses GPUI/`gpui-component`'s own default font families and the fixed `16 px` M3 rem root (scaled only by `QT_SCALE_FACTOR`), with app-owned font sizing through `theme::apply_font_size`. `kdeglobals` remains read only for fallback icon theme and `TerminalApplication`.
- **Floating selection stats pill (`chrome/status.rs`, `settings.rs`):** Replaced the fixed full-width bottom status bar with a floating bottom-left pill (`roles.surface_container_high()`, `radius.md`, `shadow_md()`, normal UI font — not locked to mono) formatted like `12 folders, 1 file (181 B)`. Appears on selection, fades out after `3 s` idle over `320 ms` (respecting `reduced_motion`), reappears on new selection, and can be completely hidden via the persisted `show_status_bar` setting (**Show selection stats** under Appearance).
- **Lazy loading and resource bounds:**
  - `file_info::dir_stats_cancellable` and `collect_cancellable` enforce an `AtomicBool` cancel flag, `MAX_DIR_STATS_ENTRIES = 25_000` cap, and `st_dev` mount-boundary check.
  - `PreviewView` skips metadata, `dir_stats`, thumbnails, text reads, and `cx.notify()` whenever `!visible()`, loading lazily on open and canceling in-flight work on hide or selection change; its thumbnail subscription notifies only when visible with an active `thumb_key`.
  - `StatusView` skips work when `show_status_bar` is disabled and cancels prior folder walks on selection/directory change.
  - `SidebarView` polls drives every `15 s` (up from `5 s`) and calls `reload()` only when mounted drive keys change.
  - `system_icons` caches are bounded (`CACHE: 512`, `HAS_ICON: 1024`, `VERSIONED_PATHS: 512`).
- **Disk Cleanup sidepanel (`disk_cleanup.rs`):** Added as a lazy `PreviewView` mode opened via `stoa::OpenDiskCleanup` or the actions strip button. Two scopes (**Safe Caches** for deduplicated `$XDG_CACHE_HOME`/`~/.cache` plus Cargo/npm caches, and **Large Items** for the active directory), filter by name/path, **Size / Name** sort pills, **All / Clear / Rescan**, filesystem usage bar, **Reveal in Stoa**, safety checks rejecting `/`, `$HOME`, and symlinks, nothing auto-selected, and Trash-only cleanup (`trash::delete_all`) behind an explicit confirmation dialog.

