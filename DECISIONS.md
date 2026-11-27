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
