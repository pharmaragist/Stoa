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
