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
cargo check -p stoa-app --bin stoa
```

Never pass `CARGO_TARGET_DIR`, `CARGO_PROFILE_DEV_DEBUG`, or `CARGO_INCREMENTAL`: the repository fixes the dev profile, incremental mode, and `target/` directory. Different flags or target dirs force full GPUI rebuilds.

No global Cargo profile changes beyond the committed `[profile.dev] debug = 0`, no mold settings committed globally, and no workspace-wide gates unless explicitly asked. Run one gate at a time; never cap Cargo job parallelism.
