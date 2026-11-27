# Stoa runtime libraries and remaining M0 workarounds

Status: the M0 Binary/runtime-library gate is **unverified**. No `stoa` release binary exists on this branch, so no `ldd`, `readelf`, clean-machine, KDE window, real 100k GPUI frame, live input, or live hot-reload timing result is claimed here. This file records what is known and what the supervisor still has to run.

## Evidence used

- `SCOPE.md` lines 22-39 define the M0 gates. The Binary gate requires a release binary that runs on a clean machine and a list of its runtime libraries.
- `DECISIONS.md` lines 3-14 record S3's clipboard result. The only measured dynamic dependencies are from the throwaway `spikes/clipboard` release binary `target/release/uri-list`, not from a GPUI window.
- `DECISIONS.md` lines 109-123 record that S1's release build was killed by an external SIGTERM, leaving the Wayland window, 100k virtual-list runtime, and frame-time p95 unverified. Lines 140-149 record strict Wayland-only feature selection and the C7 release perf pass.
- The S1 spike graph on `spike/window` (`spikes/window/Cargo.lock`) contains `gpui-pre-platform`, `gpui-pre-linux`, `gpui-pre-wgpu`, `wayland-client`, `wayland-backend`, `wayland-sys`, `wayland-cursor`, `wayland-protocols`, `xkbcommon`, `wgpu`, `ash`, `khronos-egl`, `zed-font-kit`, `freetype-sys`, and `yeslogic-fontconfig-sys`. It contains no `arboard`, `x11`, `x11rb`, `xcb`, `scap`, or `zed-scap` package.
- The current workspace lockfile does not yet list `wl-clipboard-rs` or `gpui-pre-platform` after the edit-only scaffolding, and `stoa-app/Cargo.toml` has no `[[bin]]` target. Re-resolve and confirm a real `stoa` binary target before treating any of the expectations below as measurements.

## Theme token input for live reload tests

Stoa reads `~/.config/stoa/tokens.toml`. The matugen template is `~/.config/matugen/templates/applications/stoa.toml` (tracked in the Noon dotfiles as `dots/shared/home/.config/matugen/templates/applications/stoa.toml`) and is registered as `[templates.stoa]` in matugen's config. It emits partial `[light.colors]` and `[dark.colors]` overrides using the exact luciole/M3 role names; typography, spacing, shape, elevation, and motion stay at bundled defaults. A generated file from source color `#90cef3` is in place for hot-reload testing. To regenerate only Stoa without reloading the rest of the desktop palette, use a minimal matugen config pointing at that template and the same output path.

## Expected runtime libraries for a Wayland-only GPUI `stoa`

These are **expectations**, not measured results for `stoa`.

| Library | Basis | Status for `stoa` |
|---|---|---|
| `libc.so.6`, `libgcc_s.so.1`, `/lib64/ld-linux-x86-64.so.2` | Directly measured `NEEDED` entries for the S3 `uri-list` release binary. | Expected baseline. `readelf --version-info` on that spike required at most `GLIBC_2.39`; the full binary may require the same or a newer symbol version. |
| `libwayland-client.so.0` | S1 graph: `gpui-pre-linux` depends on `wayland-client` / `wayland-backend` / `wayland-sys`. | Expected once a real Wayland window is linked. Absent from the clipboard-only spike because that binary opens no window. `wayland-sys` can load dynamically, so it may appear in `LD_DEBUG=libs` output but not in `readelf -d`. |
| `libxkbcommon.so.0` | S1 graph: `gpui-pre-linux` depends on `xkbcommon`. | Expected for keyboard mapping in a real window. Not measured. |
| `libfontconfig.so.1`, `libfreetype.so.6` | S1 graph: `gpui-pre-wgpu` depends on `zed-font-kit`, which depends on `yeslogic-fontconfig-sys` and `freetype-sys`. | Expected for text shaping and font discovery. Not measured. |
| `libEGL.so.1`, `libGLESv2.so.2`, and/or `libvulkan.so.1` | S1 graph: `wgpu`, `khronos-egl`, and `ash` are present. | Renderer-backend dependent. These may be `dlopen`ed at runtime and therefore absent from `ldd` / `readelf -d`; confirm with `LD_DEBUG=libs`. |
| No `libX11.so*`, `libxcb.so*`, `libXext.so*`, `libXcursor.so*`, `libXrandr.so*`, `libXi.so*` | Strict Wayland-only graph: patched `gpui-pre` features are `default`, `font-kit`, `wayland`, `windows-manifest`; `x11` is declared but unselected. No X11 package in the S1 graph. | Expected absent. Any appearance is a regression and must block the gate. |
| No `libdbus-1.so*`, `libssl.so*`, `libcrypto.so*` in the recorded graph | `zbus` is pure Rust and no OpenSSL package is present in the S1 lockfile. | Expected absent, but still check the final binary. |

Clean-machine prerequisites from the S3 record: Linux x86-64 with glibc providing at least `GLIBC_2.39`, `libgcc_s.so.1`, and the loader; a live Wayland compositor socket with `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR` set; no X11 server or X11 headers. Clipboard interop additionally needs a compositor data-control protocol such as `zwlr_data_control_v1`; do not accept an X11 fallback. The clean-machine run itself is still pending.

## Exact remaining M0 workarounds

1. **KDE window smoke test — unverified.** S1's release build was killed externally and the spike environment used Niri, not KDE Plasma. Workaround: on a KDE Plasma Wayland session, start the release `stoa` binary with `DISPLAY` unset and record that a window opens and that decorations are acceptable. A pass requires a KDE session record; decorations may be server-side or client-side if they look right.
2. **Real 100k draw p95 — unverified.** C7's recorded pass is a CPU-only proxy: `keypress_to_frame_proxy` p95 0.001 ms against 16 ms, with open metrics using `list_window(offset 0, limit 50)` and no GPUI frame. Workaround: instrument a release GPUI run with 100,000 rows on KDE Plasma Wayland, collect frame-time p95 over repeated runs after warmup, and compare with the 16 ms gate. Do not substitute the C7 proxy value for the real frame measurement. The S1 spike used `FrameTimingCollector` with `WARMUP_FRAMES = 30` and `PHASE_FRAMES = 180`; reuse that protocol if possible.
3. **Composition and runtime input — unverified.** S2 used simulated keys and injected marked text through `ElementInputHandler` in a test context. Workaround: on the live KDE Wayland window, check typing, backspace, selection, and an IME composition commit in `Input`; record the IME and compositor used. Test-context composition is not a pass of real input.
4. **Hot-reload timing — unmeasured.** `stoa-app/src/theme/mod.rs` watches the token file and calls `cx.refresh_windows()` after a change; a keymap poll test fits its budget. No live-window measurement exists, and the code calls `refresh_windows()` while `SCOPE.md` names `refresh_all_windows()`. Workaround: edit the active token file in a running release window and time the visible update; record the measured latency against the 100 ms gate. Do not claim the gate from code inspection or unit tests.
5. **Dolphin clipboard interop — deferred.** S3 verified the `text/uri-list` MIME contract with `wl-copy` / `wl-paste`, but Dolphin was not installed. Strict Wayland-only remediation removed `arboard` and requires `wl-clipboard-rs`; the old `arboard::Get::file_list` path drops non-UTF-8 and canonicalization-failing paths. Workaround before M1: parse raw `text/uri-list` to exact `OsString` paths, keep clipboard ownership in the long-lived app, and repeat Stoa-to-Dolphin and Dolphin-to-Stoa copy/paste on a KDE machine with Dolphin. Until then, MIME-contract evidence is not end-to-end interop evidence.
6. **Drag and drop — informational only.** No DND implementation is in scope for v0.1 and no drag was observed in the spike environment. Workaround: follow the recorded raw `wl_data_source` / `wl_data_offer` observer steps for drags to and from Dolphin on a KDE machine, log MIME types and source actions, and record behavior. This is not a pass/fail gate.
7. **Binary and clean-machine run — pending.** The only measured `ldd` result is the S3 `uri-list` spike with `libgcc_s.so.1`, `libc.so.6`, and the loader. Workaround: once a release `stoa` binary exists, run the verification commands below, then copy only that binary to a clean x86-64 Linux machine with the declared runtime libraries and a Wayland session and start it there. Record the full `NEEDED` list, maximum glibc symbol version, and clean-machine result.

## Commands for the supervisor

Run compiler commands only under the serialized policy recorded in `DECISIONS.md`: `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, one shared target directory, and no parallel validation. No compiler command was run by the agent that wrote this file.

Precondition: a `stoa` binary target must exist. The current `stoa-app` crate has no `[[bin]]`, so use the S1 spike binary path instead if the supervisor has not added the target, and record that substitution.

```sh
export CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0
export CARGO_TARGET_DIR=/tmp/opencode/stoa-shared-target
export STOA_BIN="$CARGO_TARGET_DIR/release/stoa"
cargo build --release -p stoa-app --bins
test -x "$STOA_BIN" || printf 'stoa binary target missing\n'
```

Verify runtime libraries once `$STOA_BIN` is executable:

```sh
ldd "$STOA_BIN"
readelf -d "$STOA_BIN" | grep NEEDED
readelf --version-info "$STOA_BIN" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -n 1
readelf -h "$STOA_BIN" | grep 'Type:'
```

Check for forbidden X11 or missing-library linkage:

```sh
ldd "$STOA_BIN" | grep 'not found'
readelf -d "$STOA_BIN" | grep NEEDED | grep -E 'libX11|libxcb|libXext|libXcursor|libXrandr|libXi|libSM|libICE'
```

Any output from those two checks is a failure. Empty output is only meaningful after the preceding `ldd` and `readelf` commands succeeded.

Check runtime-loaded renderer and platform libraries; `ldd` and `readelf -d` do not show `dlopen`ed libraries:

```sh
LD_DEBUG=libs "$STOA_BIN" 2>&1 | grep -Ei 'wayland|xkbcommon|EGL|GLES|vulkan|fontconfig|freetype'
```

KDE window smoke test and clean-machine run:

```sh
printf '%s %s\n' "$XDG_SESSION_TYPE" "$WAYLAND_DISPLAY"
loginctl show-session "$XDG_SESSION_ID" -p Type
install -Dm755 "$STOA_BIN" /tmp/stoa-clean/stoa
env -u DISPLAY XDG_SESSION_TYPE=wayland XDG_RUNTIME_DIR=/run/user/$(id -u) /tmp/stoa-clean/stoa
```

The last command must be run in a KDE Plasma Wayland session (or on the clean Wayland machine) and record whether the window opens. Set `WAYLAND_DISPLAY` explicitly if it is not inherited.

Recheck the C7 proxy without treating it as the real GPUI frame measurement:

```sh
TMPDIR=/dev/shm cargo run --release -p stoa-bench -- --runs 21 --warmup 3 > /tmp/opencode/stoa-perf-recheck.json
```

Manual checks still required on KDE with Dolphin installed: real 100k GPUI frame p95; typed/backspaced/selected/IME-composed input; token-file edit to visible window latency under 100 ms; Stoa-to-Dolphin and Dolphin-to-Stoa `text/uri-list` copy/paste; and DND observer runs in both directions. Record each as verified with evidence or leave it explicitly unverified.
