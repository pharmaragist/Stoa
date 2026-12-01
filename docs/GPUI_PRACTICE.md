# Stoa GPUI performance and runtime practice

Status: mandatory. This document applies to `stoa-app`, `bench`, runtime scripts, and any agent or reviewer touching Stoa performance, rendering, listing, theming, actions, or live verification. Where a convenience conflicts with a rule here, the rule wins unless the supervisor records an explicit exception in `DECISIONS.md`.

Evidence anchors: `SCOPE.md` defines the M0 gates and the 16 ms frame target. `DECISIONS.md` records that M0 is `no-go` because real GPUI frame time, live input, hot-reload latency, KDE acceptance, Dolphin clipboard, DND, and clean-machine launch are not accepted. `stoa-app/RUNTIME.md` records the passing CPU proxies and explicitly states they are not GPUI frame evidence. `stoa-app/MONITOR.md` defines the only permitted live verification harness.

## 1. Measure only optimized builds

Rule: all performance claims require an optimized build. Use `cargo run --release -p stoa-app --bin stoa` or `cargo run --release -p stoa-bench` for measurement. `cargo check` is a compile gate only.

Why: debug builds keep overflow checks, unoptimized inlining, larger data layouts, and debug instrumentation. A fast debug frame does not prove a release frame, and a slow debug frame says nothing about the release path. Setting `CARGO_PROFILE_DEV_DEBUG=0` reduces disk cost for gates; it does not turn a debug build into an optimized build.

Stoa application: the C7 report records 10k open p95 4.848 ms, 100k open p95 64.559 ms, filter p95 11.709 ms, and keypress proxy p95 0.001 ms in release. The keypress result is `proxy: true` and CPU-only. It does not prove the 16 ms GPUI frame gate. The S1 release build was killed externally, so real 100k draw p95 remains unmeasured. Do not reuse those numbers as frame evidence.

Enforcement: reviewers reject any claim of frame-time compliance backed by a debug run, a `cargo check`, an unlabeled profile, or the C7 proxy alone. Every performance report must name the binary path, profile, runs, warmup, fixture size, and whether the metric touched GPUI.

## 2. Use GPUI `profiler` and the overlay for frame investigations

Rule: when investigating draw cost, build the app with the GPUI `profiler` feature enabled and inspect the built-in overlay and foreground journal. Do not add ad hoc timing prints to `render` as a substitute.

Diagnostic invocation:

```sh
CARGO_TARGET_DIR=/dev/shm/stoa-gates-target CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo run --release -p stoa-app --bin stoa --features gpui-pre/profiler
```

Use `gpui::DebugFrameOverlayMode` with `Window::cycle_debug_frame_overlay_mode()` or `set_debug_frame_overlay_mode()`, and reset samples with `reset_debug_frame_overlay_stats()` after warmup. The overlay lives in `vendor/gpui-pre/src/debug_overlay.rs`; it paints current, high-percentile, max, and frame-count data directly into the scene without layout or view invalidation. For dirty timing and frame boundaries read `gpui::profiler::journal`, including `dirty_to_present_duration()`, `FrameTiming`, `ForegroundEvent`, and frame-skip records.

Why: the pinned GPUI keeps frame timestamps only when `profiler` is enabled. The overlay intentionally bypasses normal layout, text, and invalidation to avoid recursively dirtying the frame it measures. The journal exposes dirty-to-present intervals and frame skips that draw-duration alone cannot show.

Stoa application: use this for the 100k-row list, scroll bursts, `j/k` keypress bursts, filter typing, and theme reload. Record whether the overlay was Minimal or Full and how many samples were retained. Keep the overlay out of the default user path; it is diagnostic state, not a product feature.

Enforcement: reviewers reject frame investigations that never enable `profiler`, rely on the overlay without warmup or sample count, or treat a draw-duration histogram as a complete responsiveness measurement.

## 3. Preserve `v_virtual_list` virtualization; never render all rows

Rule: the file list must render through `gpui_component::v_virtual_list` using its range callback and item-size vector. Never replace it with `entries.iter().map(...)`, never build one div per entry, and never materialize hidden rows to measure or format them.

Why: Stoa's target directory has 100k entries. Rendering all rows destroys the frame budget, allocates 100k element trees, and makes scrolling and selection latency depend on directory size. Virtualization is the structural reason the 100k gate is plausible.

Stoa application: `stoa-app/src/list/view.rs` passes `self.item_sizes.clone()` to `v_virtual_list` and renders only `render_rows(range, cx)`. Keep `item_sizes` aligned with `entries`. When entries change through path, sort, hidden toggle, display option, filter, or watch refresh, update the model once and let the virtual list request only the visible range. Do not add a "temporarily render everything for debugging" branch.

Enforcement: reviewers reject any patch that renders a full `Vec<Entry>`, adds a `View all rows` path, or changes the virtual list to a regular flex column.

## 4. Keep allocation and formatting out of `render`

Rule: `render` and range-render callbacks must not allocate `String` or `Vec` proportional to visible rows. Precompute row display data when the underlying data changes and store it alongside each entry. Use `&'static str` or `SharedString::new_static` for fixed labels.

Why: render runs on the frame critical path. Per-row `format!`, `to_string_lossy().into_owned()`, MIME lookup, timestamp formatting, and size formatting add allocator pressure and inflate dirty-to-draw time even when the visible range is small.

Stoa application: `PreparedRow` is the single row cache. `prepare_rows` builds exact `EntryKey`s, lossy display strings, size, modified text, MIME-based kind label, glyph, and a lossless path key once in `set_entries`, display-option refresh, and theme-token refresh. `render_rows` only clones the prepared `SharedString`s and assembles visible elements. Do not reintroduce `to_string_lossy().into_owned()`, `format_size`, MIME lookup, or time formatting inside `render_rows`.

Keep `Entry.name` and `Entry.path` exact in the model; the display strings are derived cache data. Invalidate the cache on path change, sort or filter change, display-option change, and theme-token change. Reading copied token values such as `Hsla` and `Pixels` from `cx.theme()` in render is acceptable; formatting, allocating, and filesystem calls are not.

Enforcement: reviewers reject new `String::new()`, `format!`, `to_string()`, `to_owned()`, `collect()`, `mime_guess`, `time` formatting, or path display conversion inside `render`, `render_rows`, or `RenderOnce` bodies unless it is a fixed static label through `SharedString::new_static`.

## 5. Move sync listing and IO off the foreground; guard stale results

Rule: directory listing, `Backend::list`, `list_window`, `df`, clipboard reads, large metadata walks, and any blocking filesystem or subprocess work must not run directly in a foreground `Context` method or in `render`. Dispatch it to GPUI's background executor and apply the result only after generation and identity checks.

Why: foreground blocking converts disk latency into dropped frames. Asynchronous results can also arrive after the user changed directory, sort, filter query, or display mode; applying them without guards reintroduces stale listings, which `SCOPE.md` v0.1 item 9 forbids.

Stoa application: `FileList::spawn_listing` is the single background-listing path for both first rows and full loads; `StatusView::refresh_selection` uses the same background-and-guard shape with a selection generation plus directory identity. `FilterBar::on_query_changed` is the reference debounce shape: debounce on the foreground, run `backend.filter` through `background_executor().spawn`, then check generation and query in `this.update` before `cx.notify()`. `StatusView::set_directory` also checks that the active path still matches before storing free-space results.

Required pattern:

```rust
let generation = self.load_generation.wrapping_add(1);
self.load_generation = generation;
let path = self.path.clone();
let options = self.options.clone();
let backend = self.backend.clone();

cx.spawn(async move |this: WeakEntity<Self>, cx| {
    let result = cx
        .background_executor()
        .spawn(async move { backend.list(&path, &options) })
        .await;

    let _ = this.update(cx, |this, cx| {
        if generation != this.load_generation {
            return;
        }
        match result {
            Ok(entries) => this.apply_entries(entries, cx),
            Err(error) => this.apply_error(error, cx),
        }
        cx.notify();
    });
})
.detach();
```

Increment or otherwise invalidate the generation on every path change, sort change, hidden-file toggle, display-option change, filter query change, filter clear, and watch-driven refresh. `cx.notify()` belongs only in the accepted-result branch. Timers may schedule work; timers are not a substitute for moving the work itself off the foreground.

Enforcement: reviewers reject any new synchronous filesystem call or subprocess in `Context<Self>` mutators, action handlers invoked on the foreground, or render paths without a documented, bounded exception and a stale-result guard.

## 6. Notify only on real state changes

Rule: call `cx.notify()` only when rendered state actually changed. Compare before assign. Coalesce repeated updates from loops, watch batches, and background completions. Never notify from render.

Why: every notify dirties an entity and can schedule another frame. Redundant notifications from selection clones, unchanged filter queries, repeated display settings, or watch storms turn harmless input into frame-budget overruns.

Stoa application: `FilterController::set_query` returns `None` when the query is unchanged, and `FilterController::set_entries` plus `FilterBar::set_entries` now compare before rebuilding and notifying. `main.rs::drain_watch` coalesces all queued watch signals into one refresh, and filter clear restores exact keys through `FileList::restore_keys` in one pass instead of notifying per clicked row. `set_show_hidden`, `set_display_options`, and `set_entries` must keep comparing current state before rebuilding data and notifying.

Use `cx.emit` for semantic events such as `SelectionChanged` or `OpenPath`, but do not emit an event for a no-op state transition. A stale background result rejected by its generation guard must not notify.

Enforcement: reviewers reject unconditional notify at the end of mutators, notify inside loops, and notify in render or in a stale-result branch.

## 7. Trust retained child entities; avoid full-window rerenders

Rule: update the smallest entity whose state changed. GPUI retains child entities across root renders; do not rebuild the app root or call global window refresh for ordinary data updates.

Why: full-window refresh re-renders chrome, sidebar, status, filter, and list together, multiplying allocation and layout work. It also destroys the locality that lets `v_virtual_list` and retained `InputState` keep their state.

Stoa application: `StoaApp` owns `Entity<FileList>`, `Entity<FilterBar>`, `Entity<StatusView>`, `Entity<NavBar>`, `Entity<SidebarView>`, and `Entity<KeymapService>`. Use `self.list.update(...)`, `self.filter.update(...)`, `self.nav.update(...)`, or `self.status.update(...)` directly. `main.rs::drain_watch` forwards each event to its owning list and lets that entity notify; it no longer calls `cx.refresh_windows()` for ordinary file changes.

Narrow exception: theme-token and keymap hot reload legitimately affect the whole window. Use the pinned GPUI API (`App::refresh_windows`) only for those reload paths, record the deviation from the older `refresh_all_windows` wording in `SCOPE.md`, and never use hot reload as precedent for ordinary data changes.

Enforcement: reviewers reject new `refresh_windows` calls outside theme or keymap reload, entity reconstruction to refresh data, and root-level notify used as a substitute for child-entity notify.

## 8. Benchmark responsiveness, not throughput

Rule: performance reports must measure responsiveness percentiles and frame overruns, not only operations per second or total bytes copied. Report p50, p95, p99, and max for every latency metric.

Why: p95 alone hides rare stalls; throughput hides the user-visible tail. Stoa's acceptance criteria are interactive: first rows under 100 ms, filter under 100 ms, and keypress-to-frame under 16 ms. The harness now reports p50/p95/p99/min/max but still lacks GPUI dirty-to-draw and present evidence, so CPU results remain incomplete for frame review.

Required metrics:

- Action-to-dirty: input event or navigation command to the entity invalidation it causes.
- Dirty-to-draw: first invalidation to draw start and draw end, from GPUI journal data.
- Draw-to-present: scene submission through presentation, including frame-skip reasons.
- End-to-end: keypress, scroll step, filter keystroke, or directory open to presented frame.
- Frame-budget overruns at 60 Hz (16.67 ms) and 120 Hz (8.33 ms): count, rate, p99, and worst observed frame, with refresh rate stated.

Use warmup, at least 21 measured runs, the 10k and 100k fixtures, a local warm cache, release binaries, and the same Wayland generation for comparable runs. Keep raw samples or a reproducible command. Do not present a CPU-only proxy as a UI metric or compare a 60 Hz p95 against an 8.33 ms budget.

Stoa application: `bench/src/measure.rs` records `p50_ms`, `p95_ms`, `p99_ms`, `min_ms`, and `max_ms`, and both JSON and human reports emit them. `keypress_to_frame_proxy` remains labeled `proxy: true` and must stay separate from real GPUI frame results.

Enforcement: reviewers reject throughput-only reports, missing p99 or max, unlabeled refresh rate, or any claim that the C7 JSON proves the M0 frame gate.

## 9. Serialize gates and use targeted Cargo commands

Rule: the default compile gate is targeted and reproducible:

```sh
CARGO_TARGET_DIR=/dev/shm/stoa-gates-target CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo check -p stoa-app --bin stoa
```

Do not substitute `cargo check --workspace`, `cargo test --workspace`, or workspace Clippy unless explicitly asked. Run one compiler gate at a time with the same target directory.

Why: a prior burst of parallel compiler runs drove the machine to roughly 786 MiB free memory and nearly 4 GiB of swap, forcing an emergency halt. `/dev/shm` avoids root-disk pressure; `CARGO_BUILD_JOBS=1` bounds memory; `CARGO_INCREMENTAL=0` avoids stale incremental artifacts; `CARGO_PROFILE_DEV_DEBUG=0` reduces debug-info size; `-p stoa-app --bin stoa` avoids rebuilding unrelated crates.

Stoa application: use this gate for app changes. Use similarly scoped commands for assigned crate work. Workspace-wide fmt, Clippy, and test gates are supervisor-requested events, not routine agent checks.

Enforcement: reviewers reject evidence from unassigned workspace gates, parallel compiler runs, or commands with a different target directory that hides failures.

## 10. No global Cargo profile changes without explicit consent

Rule: do not edit `[profile.dev]`, `[profile.release]`, workspace-wide `RUSTFLAGS`, or global `.cargo/config.toml` linker settings without explicit user or supervisor consent recorded in `DECISIONS.md`.

Why: profile and rustflags changes invalidate every dependency fingerprint. In this repository that means rebuilding GPUI, `gpui-component`, and all of `stoa-core`, with known disk-quota and memory consequences. A local build convenience becomes a whole-workspace cost.

Enforcement: reviewers reject profile, rustflags, or global linker changes that have no consent record and no measured necessity.

## 11. Mold relinks only `stoa-app`

Rule: when mold is needed, apply it to the final `stoa-app` binary only. Do not set mold globally in `.cargo/config.toml`, `RUSTFLAGS`, or profile settings.

Use a one-shot final-target invocation under the same serialized environment:

```sh
CARGO_TARGET_DIR=/dev/shm/stoa-gates-target CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo rustc -p stoa-app --bin stoa -- -C link-arg=-fuse-ld=mold
```

Why: `cargo rustc` passes the extra linker argument only to the selected target. Global rustflags would invalidate all dependency artifacts for a change that only matters at the final link step.

Enforcement: reviewers reject committed mold configuration and any linker flag that enters the dependency build graph.

## 12. Wayland only; no X11

Rule: Stoa is Linux Wayland only. Do not add X11 features, headers, libraries, fallbacks, or tooling paths. Launch verification uses `env -u DISPLAY` in a Wayland session.

Why: `SCOPE.md` fixes Wayland-only. `DECISIONS.md` records that strict Wayland-only removed `arboard` and its transitive `x11rb`, and vendored `gpui-pre` with `x11` removed. No `arboard`, `x11`, `x11rb`, `xcb`, or `zed-scap` artifacts may return.

Stoa application: clipboard work uses `wl-clipboard-rs` and raw `text/uri-list`; clipboard ownership stays in the long-lived app process. `xdotool` is an X11 tool and is not acceptable. `ydotool` is not a substitute either; the recorded uinput permission and socket failures make it unusable here. Verify with `NEEDED`, `ldd`, and `LD_DEBUG=libs` evidence, and record any runtime-loaded Wayland/EGL/Vulkan libraries.

Enforcement: reviewers reject X11 declarations, X11 tooling in test instructions, clipboard code that reintroduces `arboard`, or claims of Wayland acceptance from a session without `DISPLAY` unset.

## 13. M3 tokens through semantic roles only

Rule: all colors, spacing, radii, typography, elevation, and motion in views come from semantic token roles. Raw hex literals live only in `stoa-app/src/theme/tokens.rs`; raw pixel nudges are confined to the token layer that converts rem and shape values. Component code must not invent colors or px values.

Why: `SCOPE.md` v0.1 item 10 requires token-driven theming with light and dark modes and no raw hex or pixel nudges in app code. Matugen generates partial role overrides; bypassing roles makes generated palettes and hot reload ineffective.

Stoa application: use the matugen/M3 role vocabulary recorded in `DECISIONS.md` (`primary`, `on_primary`, `primary_container`, `on_primary_container`, `secondary`, `on_secondary`, `secondary_container`, `on_secondary_container`, `tertiary`, `on_tertiary`, `tertiary_container`, `on_tertiary_container`, `error`, `on_error`, `error_container`, `on_error_container`, `surface`, `on_surface`, `on_surface_variant`, `surface_container_low`, `surface_container`, `surface_container_high`, `surface_container_highest`, `outline_variant`, `shadow`, `scrim`, `hover`, `on_hover`) and the semantic roles mapped in `theme/component.rs` (`background`, `foreground`, `surface`, `muted`, `accent`, `destructive`, `border`, `primary_foreground`, and related roles). `list/view.rs` must select `tokens.colors.*`, `tokens.spacing.*`, and `tokens.typography.*`; it must not contain `#RRGGBB`, `rgb(...)`, or literal `px(...)` adjustments.

Enforcement: reviewers reject raw hex, `rgb`, `rgba`, or free-standing `px(...)` outside `theme/tokens.rs` and the explicit token conversion in `theme/component.rs`, and reject styling that does not respond to theme hot reload.

## 14. Exact paths for operations; lossy text only for display

Rule: keep filesystem identity as `OsString` and `PathBuf` through listing, selection, conflict detection, planning, operations, undo, watch coalescing, and clipboard payloads. Use lossy conversion only when producing human-readable UI text.

Why: `SCOPE.md` fixes exact filenames. `DECISIONS.md` records that `arboard::Get::file_list` dropped non-UTF-8 and canonicalization-failed paths, so raw `text/uri-list` must be percent-decoded to `OsString`. Stoa's test matrix includes non-UTF-8 names; lossy values are not safe operation keys.

Stoa application: `Entry.name` and `Entry.path` stay exact. `display_name` may produce lossy `SharedString` for a row cell. Conflict dialogs, selection keys, `NavigateToPath`, `PreviewPaths`, trash/delete/copy/move, and undo tokens must compare exact paths. Do not call `canonicalize()` merely to display a path or to form an operation key.

Enforcement: reviewers reject `to_string_lossy` outside display formatting and tests, `String` path fields, or conversion through URI text before an operation is planned.

## 15. Canonical `stoa::*` actions only

Rule: every action used by keymap, context menu, dialogs, or smoke hooks has a canonical `stoa::*` name. Do not introduce `nav::`, `filter::`, `stoa_rename::`, or local aliases in new code.

Why: `actions/mod.rs` exposes `canonical_name` and `action_by_name` over the canonical `stoa::*` definitions. Duplicate names break bindings, menu labels, action dispatch, and the isolated delete smoke hook that dispatches `stoa::Confirm`. Legacy aliases and foreign prefixes are removed; every action has one canonical name.

Stoa application: add new unit actions to `define_unit_actions!` or define a namespaced struct with `#[action(namespace = stoa, no_json)]`. Use `stoa::GoToParent`, `stoa::StartFilter`, `stoa::Confirm`, and `stoa::SortByType`. Legacy aliases and foreign prefixes are removed; do not reintroduce `GoParent`, `ConfirmRename`, `nav::`, or `filter::`. Menu shortcuts come from the same keymap service that resolves actions.

Enforcement: reviewers reject new non-`stoa` namespaces, new compatibility aliases, hand-written action-name strings that bypass `canonical_name`, and menu labels disconnected from the keymap.

## 16. One owner, one source of truth; bundled logic

Rule: prefer logic bundled with the data it owns. Every concept has one owning module or entity and one authoritative state struct. Configuration has one store. Helpers reused by more than one module live in one shared utility. Dead code, redundant state, a second implementation of the same concept, compatibility aliases, and parallel state structs are forbidden.

Why: duplicated state drifts. `main` mirrors of child state create two answers to the same question, duplicate notify paths, and extra full-window work. Copy-pasted formatting or path logic diverges on non-UTF-8 names, units, and token updates. Unused modules and aliases keep retired concepts alive and make reviewers guess which path is authoritative.

Stoa application:

- `NavBar` and `NavController` own navigation state and the location input. `NavSnapshot` is the read-only view of that state. `main` must not keep parallel `location_open`, location text, or current-path fields; it calls `NavController`, applies `NavEvent`, and renders the owner's input. Treat existing `StoaApp` location mirrors as debt, not a pattern.
- `SettingsStore` is the single configuration source. `SettingsPopup` and its draft hold transient UI state for live preview and cancel only. Commit through the store; do not read or write config through popup-local copies or a second settings struct.
- Sidebar enablement reads `NavSnapshot` from the navigation owner. Do not introduce `SidebarNavState`, `sidebar_back_enabled`, or any other parallel navigation mirror. Sidebar may cache rendered rows and pinned paths, not navigation truth.
- `stoa-app/src/display.rs` is the single owner of display formatting: `display_name`, UTC/compact timestamps, decimal/binary sizes, and kind labels. Views and properties re-export or call those helpers instead of reimplementing them. Location resolution stays in the navigation owner, and role lookups stay in the theme owner; do not copy `format_bytes`, location parsing, or token mapping into a view.
- Orphan modules are deleted, along with their `mod` declarations, re-exports, tests, and call sites. Do not preserve unused code behind `#[allow(dead_code)]`, a compatibility wrapper, or an alias "just in case."

Enforcement: reviewers reject any patch that adds a second authoritative copy of state, a duplicate helper, a new compatibility alias, unused modules, or logic in `main` that belongs to an existing owner. Legacy exceptions must be recorded in `DECISIONS.md` with a removal path.

## 17. Monitor is opt-in, private, and leaves no zombies

Rule: agents must not launch the visual monitor, a compositor, a window manager, screenshot tools, or input injection during normal development. `scripts/stoa-visual-monitor.sh` and the `stoa_monitor` Code Mode tool are for explicit human invocation only.

Why: the user's `stop messing with my workspaces` constraint forbids touching the live desktop. The harness exists to isolate visual checks in a nested compositor with a private `XDG_RUNTIME_DIR`, private session bus, and `DISPLAY`, `WAYLAND_DISPLAY`, and `XAUTHORITY` unset in child processes only.

Stoa application: require typed `START` or deliberate `--yes`. Use a unique socket such as `stoa-monitor-<uid>`. Never use `pkill`, `killall`, process-group kills, or window-manager commands. `--stop` checks `/proc` start times before signalling recorded PIDs and stops compositor, app, and private D-Bus in that order. `stoa_monitor` mode `run` must always call `stop` in `finally`; `start` requires an explicit `stop`; `status` is read-only. `clean: true` means no recorded process is alive or a zombie. Evidence lives under `/tmp/opencode/stoa-monitor-*`.

Enforcement: reviewers reject automated monitor launches, claims about the user's live Wayland session from harness captures, and any stop path that does not verify no zombies remain.

## Reviewer checklist

- [ ] Performance evidence names a release/optimized binary, profile, runs, warmup, fixture size, and whether GPUI actually rendered.
- [ ] No debug frame, CPU-only C7 proxy, or throughput number is presented as proof of the 16 ms GPUI frame gate.
- [ ] Frame investigation enables the GPUI `profiler` feature and uses the overlay or journal with warmup and sample counts recorded.
- [ ] Reports include p50, p95, p99, and max plus dirty-to-draw and 60/120 Hz frame-budget overruns.
- [ ] The list still uses `v_virtual_list` with aligned item sizes; no path renders all rows.
- [ ] `render` and range callbacks contain no per-row `String`/`Vec` allocation, formatting, MIME lookup, timestamp formatting, or filesystem access.
- [ ] Row display strings are precomputed on data change and invalidated on path, sort, filter, display-option, and token changes.
- [ ] Sync listing and IO are off the foreground and guarded by generation plus path/query/options identity checks.
- [ ] Stale background results never call `cx.notify()`.
- [ ] `cx.notify()` occurs only on real state changes and is coalesced in loops and watch batches.
- [ ] Child entities are updated directly; `refresh_windows` appears only in theme or keymap hot reload.
- [ ] Compile gates use `CARGO_TARGET_DIR=/dev/shm/stoa-gates-target CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo check -p stoa-app --bin stoa` when assigned, one gate at a time.
- [ ] No workspace-wide gate was run without explicit request.
- [ ] No global profile, rustflags, or linker configuration changed without explicit consent in `DECISIONS.md`.
- [ ] Mold, if used, relinks only `stoa-app` through a targeted `cargo rustc` invocation.
- [ ] Wayland-only remains intact: no X11 features, headers, tooling, `arboard`, or X11 fallback.
- [ ] Exact `OsString`/`PathBuf` flow through operations; lossy text is display-only.
- [ ] All actions use canonical `stoa::*` names resolved by the keymap service.
- [ ] All styling uses M3 semantic roles; raw hex is confined to `theme/tokens.rs`; no raw px nudges in views.
- [ ] Logic is bundled with the data it owns; `main` delegates to the owner instead of reimplementing its behavior.
- [ ] Each concept has one authoritative state owner and no parallel state struct or mirrored field.
- [ ] `NavBar`/`NavController` own navigation state and the location input; `main` has no duplicate location, `location_open`, or current-path mirror and reads `NavSnapshot`.
- [ ] `SettingsStore` is the only configuration source; popup draft state is transient preview/cancel state and never a second config authority.
- [ ] Sidebar enablement reads `NavSnapshot`; no `SidebarNavState` or equivalent parallel navigation state exists.
- [ ] Reused formatting and path helpers have one shared implementation; no view copies `display_name`, byte formatting, location resolution, or token-role mapping.
- [ ] No dead code remains; orphan modules, re-exports, and unused helpers are deleted with their call sites.
- [ ] No redundancy or second implementation of the same concept exists.
- [ ] No compatibility aliases or foreign action prefixes exist; actions resolve only through `stoa::*`.
- [ ] Monitor use is opt-in and private; no agent launched it during normal work; stop verification reports no zombies.
