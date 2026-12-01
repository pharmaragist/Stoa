# Stoa agent entrypoint

Read `docs/GPUI_PRACTICE.md` before editing, reviewing, benchmarking, or launching anything in this repository. That document is mandatory for `stoa-app`, `bench`, and all runtime or performance work. It contains the rules, the reasons behind them, Stoa-specific examples, and the reviewer checklist. A violation is a review blocker, not a style preference.

Non-negotiables in one line:

- Measure optimized builds only; debug frames and CPU proxies are not frame-time evidence.
- Preserve `v_virtual_list` virtualization; never render all rows; keep allocations out of `render`.
- Move sync listing and IO off the foreground with generation or stale-result guards; notify only on real state changes.
- Load results into existing child entities; do not force full-window rerenders for ordinary updates.
- Use GPUI `profiler` and the overlay when investigating frame time; report p50/p95/p99/max, dirty-to-draw, and 60/120 Hz overruns.
- Keep Wayland-only, exact `OsString`/`PathBuf`, canonical `stoa::*` actions, and M3 semantic tokens.
- Prefer bundled logic: one state owner, one config/store, shared utilities; no dead code, redundancy, duplicate implementations, compatibility aliases, or parallel state structs.
- Monitor runs are opt-in, private, and must leave no zombies; no live input or workspace changes without explicit permission.

Default compile gate, when a gate is assigned:

```sh
CARGO_TARGET_DIR=/dev/shm/stoa-gates-target CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo check -p stoa-app --bin stoa
```

No global Cargo profile changes, no mold settings committed globally, and no workspace-wide gates unless explicitly asked. Serialize compiler work; one gate at a time.
