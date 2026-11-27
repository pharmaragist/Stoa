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
| Latest UI/feature changes | Unverified live | Post-integration gates pass; sidebar, settings, properties, and list display options are compiled and unit-tested, but no live interaction evidence after the inline-create/reentrancy changes or the new UI surfaces |

## Live smoke results

Fill these entries only with explicit permission, from an isolated session, using the current release binary and recording the exact binary hash/path used. Do not touch the user's workspaces.

| Check | Result |
|---|---|
| Delete confirmation after `stoa::Trash` and `stoa::DeletePermanently` | PASS in opt-in isolated nested KWin via synthetic `stoa::Confirm` dispatch; `delete_file_exists=false`, no dialog panic; `/tmp/opencode/stoa-monitor-y2Dkgh-app.log`. Not keyboard input and not KDE/release acceptance |
| New folder creation: `Ctrl+Shift+N`, inline editor default `New folder`, typed name, `Enter`, and collision retry | `[LIVE SMOKE PENDING]` |
| Escape during inline create creates nothing | `[LIVE SMOKE PENDING]` |
| Double-click open on a file row | `[LIVE SMOKE PENDING]` |
| Keyboard matrix: `j/k/h/l`, `/`, `Esc`, `Enter`, `F2`, `Alt+Up/Left/Right`, `Ctrl+Z`, `Ctrl+C/X/V` | `[LIVE SMOKE PENDING]` |
| Text input: typing, backspace, selection, composition commit | `[LIVE SMOKE PENDING]` |
| Right-click context menu and grouped headings/shortcuts | `[LIVE SMOKE PENDING]` |
| Sidebar Places/Drives/Pinned navigation and Feedback row | `[LIVE SMOKE PENDING]` |
| Settings popup: icons, thumbnails, icon scale | `[LIVE SMOKE PENDING]` |
| Properties popup: single and multi-selection | `[LIVE SMOKE PENDING]` |
| 100k-row startup and real GPUI frame p95 | `[LIVE SMOKE PENDING]` |
| Token-file edit to visible redraw latency | `[LIVE SMOKE PENDING]` |
| Dolphin clipboard copy/paste in both directions | `[LIVE SMOKE PENDING]` |
| DND observations in both directions | `[LIVE SMOKE PENDING]` |
| Clean-machine launch | `[LIVE SMOKE PENDING]` |

## Evidence collection protocol

Run compiler commands under the serialized policy recorded in `DECISIONS.md`: one gate at a time, `CARGO_BUILD_JOBS=$(nproc)`, and a `/dev/shm` target. Do not run 100 concurrent compiler or subagent processes; that pattern previously caused a machine emergency and disk-quota failure. No compiler command should be run while another gate is active.

Verify the measured binary:

```sh
STOA_BIN=/dev/shm/stoa-window-target/release/stoa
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
