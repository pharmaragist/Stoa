# Stoa runtime evidence and remaining M0 boundaries

Status: M0 verdict is **no-go**. This file records measured evidence only. It does not claim KDE Plasma acceptance, clean-machine launch, real 100k GPUI frame time, live input, live hot reload, Dolphin clipboard interop, DND observation, or live correctness of the latest UI/feature changes.

## Evidence base

- `SCOPE.md` M0 gates define the pass conditions, including a KDE Plasma Wayland window, 16 ms frame p95, Dolphin clipboard interop, hot reload under 100 ms, and a clean-machine release binary with a runtime-library list.
- `DECISIONS.md` records Q1's exact rule: `go-with-workarounds` only if every workaround is recorded and accepted; otherwise `no-go`. None of the eight workarounds has M0 acceptance.
- Integration is complete on `main`; the recorded head after the UX/reentrancy fixes is `22a77fa`, followed by `843bcef` for the component-root fix and the sidebar/settings/properties integration in the current working tree.
- Serialized gates at `22a77fa` all pass: `cargo fmt --all --check`, `cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`. The final test run reports **237 passed, 0 failed**.
- Post-integration gates also pass in the current tree: `fmt --check`, `check --workspace --all-targets`, `clippy --workspace --all-targets -- -D warnings`, and `test --workspace` with **253 passed, 0 failed**. Builds used a `/dev/shm` target, low debug info, mold for linking, and one gate at a time.
- `/dev/shm/c7-perf.json` is the C7 perf evidence.
- `/dev/shm/stoa-window-target/release/stoa` is the measured release binary.
- After the user's explicit `stop messing with my workspaces` instruction, no further live compositor launch, focus/input injection, screenshot, or workspace change is permitted without explicit permission. No such evidence has been generated since that instruction.

## Configuration and theme token input

Stoa reads configuration from `~/.config/stoa/`. `tokens.toml` may set a top-level `mode = "dark" | "light"`; the default is dark. Color overrides use the exact luciole/M3 role names and are merged into bundled tokens. Raw hex values belong only in `stoa-app/src/theme/tokens.rs`; no raw px nudges are allowed in component code.

The matugen template is `~/.config/matugen/templates/applications/stoa.toml` (tracked in the Noon dotfiles as `dots/shared/home/.config/matugen/templates/applications/stoa.toml`) and is registered as `[templates.stoa]` in matugen's config. It emits partial `[light.colors]` and `[dark.colors]` overrides; typography, spacing, shape, elevation, and motion stay at bundled defaults. A generated file from source color `#90cef3` is in place for hot-reload testing. To regenerate only Stoa without reloading the rest of the desktop palette, use a minimal matugen config pointing at that template and the same output path.

## Binary and linkage — measured, not clean-machine accepted

| Item | Evidence | Boundary |
|---|---|---|
| Binary path | `/dev/shm/stoa-window-target/release/stoa` | Release binary exists; clean-machine run not performed |
| ELF type | `readelf -h`: `Type: DYN (Position-Independent Executable file)` | Linkage evidence only |
| `NEEDED` entries | `libxkbcommon.so.0`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | Exact `readelf -d` result for this binary; no X11, D-Bus, or OpenSSL `NEEDED` entries |
| `ldd` | Resolves all listed libraries; no `not found` | Local machine only; does not prove a clean machine |
| glibc symbols | `readelf --version-info` requires up to `GLIBC_2.43` | Clean machine must provide at least `GLIBC_2.43` |
| Forbidden linkage | No NEEDED entry matching X11, xcb, D-Bus, OpenSSL, or SSL | Absence from `NEEDED` does not rule out every runtime `dlopen`; use `LD_DEBUG` as below |
| Runtime-loaded libraries | `LD_DEBUG=libs` showed `libwayland-client`, `libxkbcommon`, `libvulkan`, `libEGL` | These may be runtime-loaded and absent from `NEEDED`; observed on this machine, not a clean-machine pass |

## Window and visual evidence

- Real Niri Wayland window captures exist at:
  - `/tmp/opencode/stoa-startup-focused.png`
  - `/tmp/opencode/stoa-fixed-click.png`
- These are evidence that a real `stoa` window was opened on Niri. They are **not** evidence of KDE Plasma acceptance.
- The earlier spike evidence recorded `WINDOW_STATE decorations=Ok(Server) rows=100000` with `/tmp/opencode/stoa-spike.png`; it remains spike evidence, not integrated-app acceptance.
- A limited smoke run on a pre-inline-create build found fresh launch/no panic, startup listing, and new-folder creation PASS. Double-click open, keyboard matrix, and hot reload were UNVERIFIED. The current inline-create behavior has no live smoke result.
- Live run at 14:07 UTC crashed when a delete dialog opened: `component window state is missing; call gpui_component::init before gpui_kit::open_window`. The cause was Stoa opening a plain GPUI root instead of a `gpui_component::Root`; the fix wraps `StoaApp` in `gpui_component::Root::new`. A fresh binary launched at 14:16 UTC has no startup panic.
- Delete-dialog verification ran in the opt-in isolated nested KWin harness with `/dev/shm/stoa-gates-target/debug/stoa` and `STOA_DELETE_SMOKE=1` (app PID 591176, log `/tmp/opencode/stoa-monitor-y2Dkgh-app.log`). The smoke drove `stoa::Trash` (`trash_file_exists=false`) and then the permanent-delete confirmation via synthetic `stoa::Confirm` dispatch (`delete_file_exists=false`). No panic and no `component window state is missing` message appeared. The monitor was stopped with no recorded process alive or zombie. This proves the dialog mounts and confirms inside isolated Wayland; it is not live keyboard input, KDE Plasma acceptance, or a release-binary check. An earlier attempt that dispatched `Confirm` before the dialog took focus left the file intact and is superseded by this run.
- Malformed local font warnings garble OCR captures. Do not use OCR text from these screenshots as evidence of labels or shortcuts; record visual state from the window itself or fix the font source first.
- Operator relaunch after the startup-panic fix: "definitely better" but not accepted. New blockers are flat sidebar buttons, large-folder lag/unscrollability, wider icon scaling with an icon-drop threshold, a working resizable sidebar, restored alternating row backgrounds, a non-crashing context menu, real XDG/system folder icons, fixed font resolution, a click-to-edit location bar, and less code/main-thread work. See `DECISIONS.md` for the delegation map.
- The context-menu crash log contained repeated `ERROR wayland_backend::sys::client_impl: Protocol error 2 on object wl_surface@161` (`wl_surface` `invalid_size`). The operator rejected the native anchored popup and asked for the original prebuilt flat menu back, less cluttered.
- Any future visual testing must use an explicitly invoked isolated Wayland harness and must not touch the user's workspaces. See `stoa-app/MONITOR.md` for the opt-in policy once that document is present. Agents must not launch it during normal development.

## Performance evidence — passing proxies only

| Metric | p95 | Threshold | Result | Scope |
|---|---:|---:|---|---|
| 10k directory open to first rows | 4.848 ms | 100 ms | PASS | `list_window(offset 0, limit 50)`, release, 21 runs, 3 warmup |
| 100k directory open to first rows | 64.559 ms | 100 ms | PASS | Core/CPU proxy using `list_window(offset 0, limit 50)`; no full-list read; not a GPUI frame |
| 100k filter result | 11.709 ms | 100 ms | PASS | C7 in-memory filter proxy |
| Keypress-to-frame proxy | 0.001 ms | 16 ms | PASS | Explicit `proxy: true`, CPU-only selection walk; not GPUI draw p95 |

The C7 JSON reports overall `pass: true`. This does **not** satisfy the real 16 ms GPUI frame gate.

## Unverified boundaries

| Boundary | Status | Required evidence |
|---|---|---|
| KDE Plasma Wayland window | Unverified | Real release `stoa` window on KDE Plasma Wayland with `DISPLAY` unset; decorations acceptable |
| Clean-machine runtime | Unverified | Copy the binary to a clean x86-64 Linux machine with glibc at least 2.43, `libxkbcommon`, `libgcc_s`, `libm`, `libc`, loader, and a Wayland session; launch successfully |
| Real 100k GPUI draw p95 | Unmeasured | Instrument release GPUI frame time over repeated warmup runs; compare p95 with 16 ms |
| Hot reload under 100 ms | Unmeasured | Edit active token file in a running release window and time edit-to-visible-redraw |
| Live keyboard, focus, composition, and right-click menu | Unverified | Full keyboard matrix and context-switch smoke; Wayland virtual-input workaround is available because `ydotool` is unusable due to uinput permission and socket failures |
| Dolphin clipboard interop | Unverified | Stoa-to-Dolphin and Dolphin-to-Stoa `text/uri-list` copy/paste on KDE with Dolphin installed |
| DND | Informational but unrecorded | Observe drags to and from Dolphin; record MIME types and source actions |
| Rename pairing | Known limitation | Frozen `Change` emits `Removed(old)` plus `Renamed(new)`; callers cannot pair from `Change` alone; contract v3 or explicit acceptance required |
| Latest UI/feature changes | Startup PASS in isolated harness; interaction unverified | Post-integration gates pass; current debug binary starts cleanly in an isolated nested KWin session with no panic, no theme/keymap watcher failure, and no blank-icon warning. Keyboard, pointer, and dialog interactions remain unverified live |

## Latest UI-rebuild verification

After the operator's second visual-feedback round and the delegated edits landed, serialized gates were rerun with `CARGO_TARGET_DIR=/dev/shm/stoa-gates-target`, `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, and `CARGO_PROFILE_DEV_DEBUG=0`. `cargo fmt --all -- --check`, `cargo check -p stoa-app --bin stoa`, scoped `cargo clippy -p stoa-app --bin stoa -- -D warnings`, `cargo test -p stoa-app --lib` (325 passed), `cargo test -p stoa-core --lib` (94 passed), and `git diff --check` all pass.

The acceptance binary was relinked with the documented one-shot mold invocation at `/dev/shm/stoa-gates-target/debug/stoa`, SHA-256 `f66314289cae9922995eb7571e6fafac8b7948390ccbc33e42acb49eec5e3097`. `readelf -d` lists only `libfreetype.so.6`, `libxkbcommon.so.0`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, and the dynamic loader; no X11, XCB, or capture library is linked. This is a debug binary and is not frame-time evidence. Visual acceptance of this binary is still pending.

## 2026-11-30 icon, scale, scrollbar, and CPU gates

The in-repo target exception is in force for all gates below: `CARGO_TARGET_DIR=/home/pharmaracist/Projects/Stoa/target`, `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, and targeted `-p stoa-app --bin stoa` commands. Cargo commands were serialized; no compiler process overlapped another.

- `cargo fmt --all` clean.
- `cargo metadata --offline --format-version 1 --filter-platform x86_64-unknown-linux-gnu` refreshed `Cargo.lock` to use the patched vendored `gpui-base` path source.
- `git diff --check` clean; raw colors remain confined to `stoa-app/src/theme/tokens.rs`; no X11/XCB/`arboard` references remain in `stoa-app/src`; canonical-action assertions remain the only mentions of legacy `nav::`/`filter::` names.
- `cargo check -p stoa-app --bin stoa` clean.
- `cargo clippy -p stoa-app --bin stoa -- -D warnings` clean.
- `cargo test -p stoa-app --lib`: **341 passed, 0 failed**.
- `cargo test -p stoa-core --lib`: **94 passed, 0 failed**.

Profiler-harness gates after the full-listing guard and report rewrite:

- `cargo fmt --all` and `git diff --check` clean.
- `cargo check -p stoa-app --bin stoa --features profiler --offline` clean.
- `cargo clippy -p stoa-app --bin stoa --features profiler --offline -- -D warnings` clean.
- `cargo test -p stoa-app --bin stoa --features profiler --offline`: **2 passed, 0 failed**.

The optimized normal acceptance binary is preserved at `/tmp/opencode/stoa-profile/stoa-normal-release` with SHA-256 `bf2e555814b756f09970281b7567b1fb177be4a607dca63a1f7db0a172e8f4a4` and is restored as `/home/pharmaracist/Projects/Stoa/target/release/stoa`. The optimized profiler-enabled binary is preserved at `/tmp/opencode/stoa-profile/stoa-profiler-release` with SHA-256 `52fc305e2159c21b018097ab56c6ef0a24240fac4edec60fa85a10f1e3a3032d`; it is not left at `target/release/stoa`. The earlier normal and profiler hashes `7c6ede0a2960f012e22688e2044a31072da152cf658a5176b0f00f8a3ca2f982` and `ec4a8aaf624c1ffdc2933e5468ba10def025080965aa3017ed69e822ae9e7d39`, `04f012678c8ee1abed2ee8a194bca7433aeb898931ca4faf2ac288bfa606004a` and `376ee1a74fdb4085a81a1e8d5ffea9cf9a7756e6a5633b249c71b7588d7a3ed6`, `b32846b42c7983c4262fa7115b614006e335bfc5c9e5f05baa7be50f00988113` and `6dfaa55926469545f6a9635acd0c38de24793bd57fa75659991d6f1de0ebdca1`, `92aaf76bc84def26c62b494939b63b6fa29320ff122f87d912101f9cb47c3c92` and `8b7b7404af5f15a847f50586717e6bfe13967cafe9ef792888c8b677d39cb8d4`, and the still older `c9c63ef725bfee7ad6fed76c701e02f66000d420fde71f05d505b53874d108ce` and `d739772a1c413137b2eb1cebf20f3285a6f514e10b3dead3dd9a2eb4919bddcc` are stale. Both current optimized binaries report `Type: DYN (Position-Independent Executable file)`. `readelf -d` `NEEDED` entries are exactly `libxkbcommon.so.0`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, and `ld-linux-x86-64.so.2`; `ldd` resolves them with no `not found`. The maximum required GLIBC symbol version is `GLIBC_2.43`. Forbidden `NEEDED` checks for X11, XCB, D-Bus, OpenSSL, and SSL are empty. `LD_DEBUG=libs` was not rerun because that would launch the app into the live session without explicit permission. Visual acceptance is still pending; no commit is made until the operator explicitly accepts the rendered release UI. These gates do not by themselves provide GPUI frame-time evidence.

## 2026-11-30 grid view, fixed sidebar icons, and top-button background gates

The same in-repo target exception and serialized one-job commands apply.

- `cargo fmt --all` clean.
- `git diff --check` clean.
- `cargo check -p stoa-app --bin stoa` clean.
- `cargo clippy -p stoa-app --bin stoa -- -D warnings` clean.
- `cargo test -p stoa-app --lib`: **342 passed, 0 failed**.
- `cargo check -p stoa-app --bin stoa --features profiler --offline` clean.
- `cargo clippy -p stoa-app --bin stoa --features profiler --offline -- -D warnings` clean.
- `cargo test -p stoa-app --bin stoa --features profiler --offline`: **2 passed, 0 failed**.

Grid view is a persisted `ViewMode` in the single `SettingsStore`; the settings popup exposes only the List/Grid checkbox. Grid bands still render through `v_virtual_list` with one uniform token-derived item size per band and no per-row allocation or formatting in `render`. Sidebar icons are fixed at `typography.sm.size` and no longer read `icon_size_scale`; `theme.transparent` is now a transparent semantic surface instead of the shadow role that painted custom top buttons black. A follow-up layout fix restores the Name/Size/Modified/Kind header before the virtual rows and makes each row's content full width so its cells align to the header columns. The gates above were rerun after that fix. No commit, push, or tag is made.

## 2026-11-30 scrollbar, responsive grid, and content-padding gates

The same in-repo target exception and serialized one-job compiler policy apply.

- `cargo fmt --all` and `git diff --check` clean.
- `cargo check -p stoa-app --bin stoa` clean.
- `cargo clippy -p stoa-app --bin stoa -- -D warnings` clean.
- `cargo test -p stoa-app --lib`: **353 passed, 0 failed**, including the new responsive `grid_columns` test.
- `cargo check -p stoa-app --bin stoa --features gpui-pre/profiler` clean.
- `cargo clippy -p stoa-app --bin stoa --features gpui-pre/profiler -- -D warnings` clean.
- `cargo test -p stoa-app --lib --features gpui-pre/profiler`: **353 passed, 0 failed**. The feature-gated binary harness contains zero tests; the two profiler tests are in the library suite.
- Optimized normal and profiler release builds succeeded, were preserved under `/tmp/opencode/stoa-profile/`, and were verified with the final hashes and static linkage evidence recorded above.

Implementation notes for this pass:

- The always-on vertical scrollbar is an overlay on only the virtual rows viewport. It shares the virtual list's scroll handle, so dragging the thumb moves the same offset the range callback reads; it does not cover the header, filter, or status bar.
- Grid mode is no longer a fixed four-column list wearing tile clothes. The list column header is hidden, alternating row backgrounds are disabled for grid tiles, and the number of columns is derived from the measured view width, a token-derived tile width, and a token gap. One virtual item is one band of entries; focus, selection, thumbnail requests, and scroll mapping use the same column count.
- Sidebar content padding was increased with `spacing.md` horizontal and `spacing.sm` vertical on headings, dividers, and place/drive/pin rows. Navigation controls and buttons were intentionally left on their existing token sizes.
- The status bar remains in the view-area column and excludes the sidebar; the location bar stays at its reduced token scale; XDG thumbnail requests remain background-only and visible-row-only. Sidebar icons stay fixed at the default token size while list icons continue to honor `icon_size_scale`.

These are code-level and compile-time gates only. No compositor, app, or input injection was started for this pass; rendered scrollbar position, grid wrapping, and sidebar spacing still need the operator's visual confirmation.

## 2026-12-01 hairline borders, soft radii, and subdued focus gates

The same in-repo target exception and serialized one-job compiler policy apply.

- `cargo fmt --all` and `git diff --check` clean.
- `cargo check -p stoa-app --bin stoa --offline` clean.
- `cargo clippy -p stoa-app --bin stoa --offline -- -D warnings` clean.
- `cargo test -p stoa-app --lib --offline`: **355 passed, 0 failed**, including the new hairline/radii and shared-border token tests.
- `cargo check -p stoa-app --bin stoa --features profiler --offline` clean.
- `cargo clippy -p stoa-app --bin stoa --features profiler --offline -- -D warnings` clean.
- `cargo test -p stoa-app --lib --features profiler --offline`: **355 passed, 0 failed**.
- Optimized normal and profiler release builds succeeded, were preserved under `/tmp/opencode/stoa-profile/`, and were verified with the final hashes and static linkage evidence recorded above.

Implementation notes for this pass:

- A `shape.hairline` token supplies a 1px border/separator width through `ThemeMetrics::border_width` and `SemanticThemeTokens::spacing.hairline`. Custom sidebar, status, list-header, and drag-hover edges now use that one width instead of the 2px `spacing.xxs` nudge.
- Border ink is one semantic role at 0.5 alpha, promoted from the sidebar divider to `theme.border`, `theme.input`, and every gpui-component border role. Views no longer apply ad hoc `.alpha(0.5)` at the edge.
- gpui-component's 3px outside focus halo is disabled. Focus now uses its clipped-friendly 1px path with a subdued themed primary ink at 0.65 alpha.
- Shape radii were lowered through tokens (`extra_small` 2px, `small` 4px, `medium` 6px, `large` 8px, `extra_large` 12px) so tiles, popups, and controls stay soft without large rounded corners.

These are code-level and compile-time gates only. No compositor, app, or input injection was started for this pass; rendered border weight, focus appearance, and corner radii still need the operator's visual confirmation.

## 2026-12-01 location typography, grid alignment, and icon policy gates

The same in-repo target exception and serialized one-job compiler policy apply.

- `cargo fmt --all` and `git diff --check` clean.
- `cargo check -p stoa-app --bin stoa --offline` clean.
- `cargo clippy -p stoa-app --bin stoa --offline -- -D warnings` clean.
- `cargo test -p stoa-app --lib --offline`: **359 passed, 0 failed**, including the new full-color/symbolic resolver, symbolic-name-in-regular-directory, and icon-path tests.
- `cargo check -p stoa-app --bin stoa --features profiler --offline` clean.
- `cargo clippy -p stoa-app --bin stoa --features profiler --offline -- -D warnings` clean.
- `cargo test -p stoa-app --lib --features profiler --offline`: **359 passed, 0 failed**.
- Optimized normal and profiler release builds succeeded, were preserved under `/tmp/opencode/stoa-profile/`, and were verified with the final hashes and static linkage evidence recorded above.

Implementation notes for this pass:

- The location input moved from `Size::Small` to `Size::Medium`, and the nav bar inherited `typography.sm.size` instead of `typography.xs.size`, so both breadcrumbs and the editable path are a little larger without a raw pixel nudge.
- Grid tiles now use a separate full-color-only XDG resolver path set. A theme asset that exists only as `-symbolic`, or only inside a symbolic directory, cannot be selected for grid artwork; the bundled Lucide icon remains the fallback. List icons keep their existing full-color-first-with-symbolic-fallback behavior.
- Sidebar Places, Drives, and Pins rows now use symbolic-only XDG resolver paths at the previously fixed token size, so view scale and icon-scale settings cannot swap them to full-color artwork. Symbolic detection accepts either a `-symbolic` asset name or a symbolic directory, matching both layouts used by the installed themes.
- Grid bands keep a token-derived fixed tile width and left-align the icon and label. Tiles no longer stretch across the band or justify their contents to the center; columns still wrap from the measured view width by that fixed tile width and gap.

These are code-level and compile-time gates only. No compositor, app, or input injection was started for this pass; rendered typography, grid alignment, and icon treatment still need the operator's visual confirmation.

Operator acceptance checklist for this binary:

1. Quit any old Stoa instance before launching `/home/pharmaracist/Projects/Stoa/target/release/stoa` (normal release SHA-256 `bf2e555814b756f09970281b7567b1fb177be4a607dca63a1f7db0a172e8f4a4`) directly.
2. Confirm list and sidebar use the current system icon theme (`Tela-dark` on this host), list icons remain visible across the full allowed range including the saved lowest scale, and sidebar rows stay symbolic at the fixed default token size.
3. Confirm folders use full-color system artwork rather than symbolic folder icons, and that Places/Drives show `Root` on Drives only while EFI and `/` stay out of Places.
4. Scroll a large folder and confirm CPU use is acceptable and the vertical scrollbar is visible and draggable inside the view area only.
5. Confirm Ctrl+scroll updates list icons only, sidebar icons stay fixed, settings persist after the debounce settles, and no full-window/root rebuild stalls input.
6. Confirm the status bar starts after the sidebar, the location bar text is slightly larger and readable, and spacing is consistent with token padding everywhere.
7. Confirm `Ctrl+1` switches to List and `Ctrl+2` switches to Grid as in a normal file manager, and that the settings popup List/Grid toggle persists.
8. In Grid, confirm there is no list column header, no alternating row stripes, full-color non-symbolic icons, fixed-width columns with left-aligned icon and label, responsive wrapping, and smooth virtualized scrolling with thumbnails/icons.
9. Confirm the Pinned area hides when empty and pin drag/drop still works; confirm sidebar content padding is increased while navigation buttons keep their fixed size.
10. Confirm every border and separator is a soft 1px line in the same subdued ink as the sidebar divider, corners are modest rather than harsh, and keyboard focus shows a slim themed 1px indicator instead of the old bright halo.
11. Report acceptance or any remaining blocker. No commit, push, or tag happens until acceptance is explicit.

### Profiler evidence in progress

The operator selected a profiler run after the release binary still showed excessive scrolling CPU. A feature-gated diagnostic harness was added behind `stoa-app/profiler`: with `STOA_PROFILE_OUT` set it waits for the real listing to reach `STOA_PROFILE_ENTRIES`, warms up, enables GPUI tracing, dispatches real `PlatformInput::Scroll` events on the retained window, sets the Full debug overlay, collects frame events plus the foreground journal, writes a plain-text report, and quits. The report emits p50/p95/p99/max and 60/120 Hz overrun counts for draw, dirty-to-draw, dirty-to-present, draw-to-present, work, and present, plus per-refresh frame stats and foreground view timings. Optional `STOA_PROFILE_RUNS`, `STOA_PROFILE_WARMUP`, and `STOA_PROFILE_DELAY_MS` override the defaults of 21, 10, and 16 ms. The normal release path is unchanged.

Real fixtures were prepared without touching the workspace: `/tmp/opencode/stoa-profile/10000` and `/tmp/opencode/stoa-profile/100000` contain 10,000 and 100,000 empty `.txt` entries. The operator chose to run the profiler personally, so no profiler binary, compositor, or app has been launched by the agent for this pass.

Use the already built, preserved optimized profiler binary at `/tmp/opencode/stoa-profile/stoa-profiler-release` with SHA-256 `52fc305e2159c21b018097ab56c6ef0a24240fac4edec60fa85a10f1e3a3032d`. It is a PIE and has the same clean Wayland-only `NEEDED` and GLIBC evidence recorded above. The normal acceptance binary remains untouched at `/home/pharmaracist/Projects/Stoa/target/release/stoa`. If a rebuild is ever needed, use the same serialized build command and restore the normal binary afterward:

```sh
cd /home/pharmaracist/Projects/Stoa
CARGO_TARGET_DIR=/home/pharmaracist/Projects/Stoa/target CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 cargo build --release -p stoa-app --bin stoa --features profiler --offline
cp /home/pharmaracist/Projects/Stoa/target/release/stoa /tmp/opencode/stoa-profile/stoa-profiler-release
cp /tmp/opencode/stoa-profile/stoa-normal-release /home/pharmaracist/Projects/Stoa/target/release/stoa
```

Run the 10k fixture in the isolated monitor, wait for the report, then stop only the recorded instance:

```sh
cd /home/pharmaracist/Projects/Stoa
rm -f /tmp/opencode/stoa-profile/10000.txt
scripts/stoa-visual-monitor.sh --start --socket stoa-profile-10000 --settle 8 --yes \
  --app env STOA_PROFILE_PATH=/tmp/opencode/stoa-profile/10000 \
          STOA_PROFILE_OUT=/tmp/opencode/stoa-profile/10000.txt \
          STOA_PROFILE_ENTRIES=10000 \
          /tmp/opencode/stoa-profile/stoa-profiler-release
while [ ! -f /tmp/opencode/stoa-profile/10000.txt ]; do sleep 1; done
cat /tmp/opencode/stoa-profile/10000.txt
scripts/stoa-visual-monitor.sh --stop --socket stoa-profile-10000
```

Repeat for 100k with a distinct socket and report path:

```sh
cd /home/pharmaracist/Projects/Stoa
rm -f /tmp/opencode/stoa-profile/100000.txt
scripts/stoa-visual-monitor.sh --start --socket stoa-profile-100000 --settle 8 --yes \
  --app env STOA_PROFILE_PATH=/tmp/opencode/stoa-profile/100000 \
          STOA_PROFILE_OUT=/tmp/opencode/stoa-profile/100000.txt \
          STOA_PROFILE_ENTRIES=100000 \
          /tmp/opencode/stoa-profile/stoa-profiler-release
while [ ! -f /tmp/opencode/stoa-profile/100000.txt ]; do sleep 1; done
cat /tmp/opencode/stoa-profile/100000.txt
scripts/stoa-visual-monitor.sh --stop --socket stoa-profile-100000
```

Using the preserved path avoids overwriting `target/release/stoa`. Paste both reports back here; they have not been generated by the agent.

## Live smoke results

Fill these entries only with explicit permission, from an isolated session, using the current release binary and recording the exact binary hash/path used. Do not touch the user's workspaces.

| Check | Result |
|---|---|
| Post-consolidation startup, isolated config, real Wayland compositor | PASS in opt-in isolated nested KWin with the current debug binary and a temporary HOME/config/fixture. Log `/tmp/opencode/stoa-monitor-k0D138-app.log` shows GPU adapter selection and no panic, theme failure, keymap failure, or missing-icon warning. `grim` reported `compositor doesn't support the screen capture protocol`; no PNG was produced. Not keyboard input and not KDE/release acceptance |
| Delete confirmation after `stoa::Trash` and `stoa::DeletePermanently` | PASS in opt-in isolated nested KWin via synthetic `stoa::Confirm` dispatch; `delete_file_exists=false`, no dialog panic; `/tmp/opencode/stoa-monitor-y2Dkgh-app.log`. Not keyboard input and not KDE/release acceptance |
| New folder creation: `Ctrl+Shift+N`, inline editor default `New folder`, typed name, `Enter`, and collision retry | `[LIVE SMOKE PENDING]` |
| Escape during inline create creates nothing | `[LIVE SMOKE PENDING]` |
| Double-click open on a file row | `[LIVE SMOKE PENDING]` |
| Keyboard matrix: `j/k/h/l`, `/`, `Esc`, `Enter`, `F2`, `Alt+Up/Left/Right`, `Ctrl+Z`, `Ctrl+C/X/V` | `[LIVE SMOKE PENDING]` |
| Text input: typing, backspace, selection, composition commit | `[LIVE SMOKE PENDING]` |
| Right-click context menu and grouped headings/shortcuts | `[LIVE SMOKE PENDING]` |
| Sidebar Places/Drives/Pinned navigation and resize handle | `[LIVE SMOKE PENDING]` |
| Settings popup: icons, thumbnails, icon scale, `Ctrl+,` | `[LIVE SMOKE PENDING]` |
| Properties popup: single and multi-selection | `[LIVE SMOKE PENDING]` |
| 100k-row startup and real GPUI frame p95 | `[LIVE SMOKE PENDING]` |
| Token-file edit to visible redraw latency | `[LIVE SMOKE PENDING]` |
| Dolphin clipboard copy/paste in both directions | `[LIVE SMOKE PENDING]` |
| DND observations in both directions | `[LIVE SMOKE PENDING]` |
| Clean-machine launch | `[LIVE SMOKE PENDING]` |

## Current acceptance artifact

The operator rejected `/dev/shm` binaries and explicitly required user-facing builds inside Stoa's folder. The current acceptance artifact is therefore
`/home/pharmaracist/Projects/Stoa/target/release/stoa`, built with
`CARGO_TARGET_DIR=/home/pharmaracist/Projects/Stoa/target`, `CARGO_BUILD_JOBS=1`,
and `CARGO_INCREMENTAL=0`. The old `/dev/shm/stoa-gates-target/debug/stoa` result
is retained only as historical evidence and is not acceptable for visual sign-off.

The current optimized in-repo binary is the normal release SHA-256
`bf2e555814b756f09970281b7567b1fb177be4a607dca63a1f7db0a172e8f4a4`. It includes
the XDG thumbnail engine, system-icon corrections, lowest-scale list icons,
`Ctrl+1`/`Ctrl+2` view switching, the view-area scrollbar, responsive left-aligned
grid with full-color-only grid icons, symbolic-only sidebar row icons, a slightly
larger location bar, token-consistent sidebar content padding, 1px subdued
borders, soft token radii, and a slim themed focus indicator. The operator must
quit any old instance and launch the optimized in-repo binary directly. Visual
acceptance is still pending; no commit is made until the operator explicitly
accepts the rendered UI.

## Evidence collection protocol

Run compiler commands under the serialized policy recorded in `DECISIONS.md` and `docs/GPUI_PRACTICE.md`: one gate at a time, `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, and user-facing gates under `CARGO_TARGET_DIR=/home/pharmaracist/Projects/Stoa/target` per the explicit in-repo exception. Do not run 100 concurrent compiler or subagent processes; that pattern previously caused a machine emergency and disk-quota failure. No compiler command should be run while another gate is active.

Verify the measured binary:

```sh
STOA_BIN=/home/pharmaracist/Projects/Stoa/target/release/stoa
ldd "$STOA_BIN"
readelf -h "$STOA_BIN" | grep 'Type:'
readelf -d "$STOA_BIN" | grep NEEDED
readelf --version-info "$STOA_BIN" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -n 1
```

Forbidden linkage check; any output is a failure, and empty output is meaningful only after the preceding commands succeeded:

```sh
readelf -d "$STOA_BIN" | grep NEEDED | grep -E 'libX11|libxcb|libXext|libXcursor|libXrandr|libXi|libSM|libICE|libdbus|libssl|libcrypto'
ldd "$STOA_BIN" | grep 'not found'
```

Runtime-loaded platform/renderer libraries; use a timeout because the app stays open:

```sh
timeout 5s env -u DISPLAY LD_DEBUG=libs "$STOA_BIN" 2>&1 |
  grep -Ei 'wayland|xkbcommon|EGL|GLES|vulkan|fontconfig|freetype'
```

KDE Plasma smoke check; run only with explicit user permission, in a real KDE Wayland session, and record `WAYLAND_DISPLAY` if it is not inherited:

```sh
printf '%s %s %s\n' "$XDG_SESSION_TYPE" "$XDG_SESSION_ID" "$WAYLAND_DISPLAY"
loginctl show-session "$XDG_SESSION_ID" -p Type
env -u DISPLAY XDG_SESSION_TYPE=wayland "$STOA_BIN"
```

Clean-machine check: copy only the release binary plus the measured runtime prerequisites, then launch with a Wayland compositor and no X11 fallback. Record the machine, glibc version, `ldd` output, and whether the window opens.

C7 proxy recheck, without treating it as GPUI frame evidence:

```sh
TMPDIR=/dev/shm cargo run --release -p stoa-bench -- --runs 21 --warmup 3 \
  > /tmp/opencode/stoa-perf-recheck.json
```

Re-verdict rule: if every item in the `DECISIONS.md` workaround ledger is accepted, the outcome may become `go-with-workarounds`. If any row remains unaccepted, M0 remains `no-go`.
