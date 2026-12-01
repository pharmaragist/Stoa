# Stoa isolated visual monitor (opt-in)

`scripts/stoa-visual-monitor.sh` is a deliberately opt-in harness for looking at
Stoa inside a **nested, isolated** Wayland compositor. It exists so visual
checks cannot disturb an active desktop session.

No compositor, window manager, screenshot tool, or input-injection tool was run
while this document and the harness were written. Running the harness is a
separate, explicit human action.

## Why it is isolated

- The nested KWin compositor runs with a **private `XDG_RUNTIME_DIR`** created
  under `/tmp/opencode/stoa-monitor.XXXXXX`, so its socket path is unique and
  never shares the user's runtime socket directory.
- The socket name defaults to `stoa-monitor-<uid>` (for UID 1000:
  `stoa-monitor-1000`) and can be overridden with `--socket NAME`.
- KWin runs under `dbus-run-session`, so it gets a private session bus instead
  of the user's.
- The composing process and any `--app` command are launched with `DISPLAY`,
  `WAYLAND_DISPLAY`, and `XAUTHORITY` **unset in the child environment only**.
  The invoking shell's `WAYLAND_DISPLAY` is never read, changed, or exported.
- There is no `ydotool`, `xdotool`, window focusing, key injection, or workspace
  switching. The current compositor, its windows, and focus are untouched.
- The script performs no build; any binary passed to `--app` must already exist.

## Running it (human only)

Print the warning, require the operator to type `START`, then launch the nested
compositor and (optionally) an app inside it:

```sh
cd /home/pharmaracist/Projects/Stoa
scripts/stoa-visual-monitor.sh --start --app /path/to/stoa
```

`--app` must be the **last** option; every argument after it is passed to the
app as its command line. Without `--app`, only the nested compositor starts.

For a deliberate non-interactive invocation, the same warning is still printed,
but the prompt is skipped with `--yes`:

```sh
scripts/stoa-visual-monitor.sh --start --yes --settle 3 --app /path/to/stoa --some-flag
```

`--settle SECONDS` (default `2`) controls how long to wait for the app to draw
before attempting one screen copy. On success the script prints the private
socket name, socket path, runtime directory, PID state file, and log paths. If
you want to run another command against that nested compositor yourself, do so
in a subshell using the printed values, for example:

```sh
( unset DISPLAY
  export XDG_RUNTIME_DIR=/tmp/opencode/stoa-monitor.XXXXXX
  export WAYLAND_DISPLAY=stoa-monitor-1000
  /path/to/stoa )
```

The harness itself never modifies your interactive shell.

## Stopping it

```sh
scripts/stoa-visual-monitor.sh --stop
scripts/stoa-visual-monitor.sh --stop --socket stoa-monitor-1000
```

`--stop` without `--socket` stops **all** instances this harness recorded;
`--socket` narrows it to one socket name. It never uses `pkill`, `killall`,
process-group kills, or window-manager commands. For each recorded PID it
checks the Linux `/proc` start time before signalling, so a recycled PID is not
killed. Compositor, app, and private D-Bus processes started by the harness are
stopped in that order; only their own PID files are removed.

If startup fails before the harness is fully running, its trap stops only the
processes it recorded and removes the private runtime directory it created.

## Evidence paths

All evidence lives under `/tmp/opencode` and matches `stoa-monitor-*`:

| Path | Contents |
|---|---|
| `/tmp/opencode/stoa-monitor-*.pid` | Recorded PID/start-time state for `--stop`; not a shell script to source. |
| `/tmp/opencode/stoa-monitor-*-compositor.log` | Nested KWin / D-Bus session output. |
| `/tmp/opencode/stoa-monitor-*-app.log` | Output from the optional `--app` command. |
| `/tmp/opencode/stoa-monitor-*-capture.log` | Single `grim` attempt output, including protocol errors. |
| `/tmp/opencode/stoa-monitor-*.png` | Screen copy, only if `grim` succeeded. |
| `/tmp/opencode/stoa-monitor.XXXXXX/<socket>` | The isolated Wayland socket for that run. |

## Current limitation: screen copy on KWin virtual

`grim` is used only if it is installed, and only **once** per run. Earlier
attempts showed that KWin's virtual backend may not expose a screen-copy
protocol that `grim` understands (`wlroots` screencopy or
`org.kde.kwin.screencopy`). In that case the harness prints a warning pointing
at the capture log and exits successfully: it does **not** retry, switch
backends, or fall back to capturing the user's real desktop. A missing or black
PNG is therefore not evidence of a visual pass.

This nested harness is a convenience for inspection, not a substitute for the
real KDE Plasma Wayland checks recorded in `RUNTIME.md`. Sign-off still needs a
window smoke test and frame/input/hot-reload evidence on a real session,
recorded by the operator.

## Rule for agents

Agents must **not** launch this harness during normal development. It is for an
explicit human invocation only: the script prints a warning and requires typed
`START` confirmation (or the deliberate `--yes` flag). Do not run it
automatically as part of tests, builds, or verification loops, and do not use it
to justify claims about the user's live Wayland session.

## OpenCode tool

The repository also ships an auto-loaded OpenCode plugin at
`.opencode/plugins/stoa-monitor/index.ts`. It exposes a Code Mode tool called
`stoa_monitor` because the plugin registers namespace `stoa` and tool name
`monitor`:

```js
await tools.stoa.monitor({ mode: "run", app: "/path/to/stoa", settle: 3 })
```

Modes:

- `run`: start the isolated compositor with the optional app, attempt one
  capture, then **always** call `--stop` in a `finally` block. This is the mode
  to use for repeatable testing; it leaves no recorded compositor, app, or
  private D-Bus process behind.
- `start`: leave an isolated compositor running for deliberate inspection. It
  returns the recorded PID/start-time state. Call `stop` when finished.
- `stop`: stop only PIDs recorded by the harness and verify that no recorded
  process is still alive or a zombie.
- `status`: read-only report of recorded PID state, live processes, zombies,
  and stale entries.

Every mutating mode asks OpenCode permission for action `stoa-monitor` with the
`isolated-wayland` resource before running the script. The tool never uses a
shell string, never injects input, never changes focus or workspaces, and never
touches the user's `WAYLAND_DISPLAY`.

`run` and `stop` return a `clean` boolean plus the process report. `clean: true`
means no recorded process is alive or a zombie. If a stop cannot prove cleanup,
the tool reports the exact PID state instead of claiming success.

## Delete-dialog smoke hook

For the isolated dialog-path check only, launching Stoa with
`STOA_DELETE_SMOKE=1` runs a self-contained startup smoke: create a temporary
directory with two files, enqueue `stoa::Trash`, select the survivor, open the
`stoa::DeletePermanently` confirmation, and dispatch `stoa::Confirm` once the
dialog is in the dispatch tree. It waits on operation completion signals rather
than polling, prints `STOA_DELETE_SMOKE ...` lines to stdout/stderr, and is never
active unless that variable is set. Use it only through this harness; it is not
a substitute for real keyboard input or KDE Plasma acceptance.
