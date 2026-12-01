# Stoa — Scope

Minimal, keyboard-first file manager for Linux (Wayland only), written in Rust with GPUI. Package `stoa-fm`, binary `stoa`.

## Fixed decisions

| Topic | Decision |
|---|---|
| Platform | Linux, Wayland only. No X11 code or headers. |
| UI stack | `gpui-pre` (pinned snapshot) + `gpui-component` (most component-rich option). Upgrades are deliberate, never automatic. |
| Key model | Modal. Plain letters navigate (`j/k/h/l`). `/` enters search/filter. `Esc` leaves it. |
| Space | Opens the preview when a file or multiple items are selected. |
| Undo | Dolphin behavior: one linear stack (`Ctrl+Z`) covering rename, move, copy, new folder, move to trash. Permanent delete is not undoable. No redo. |
| Crash safety | Copy to a temp name, then rename into place. No operation journal. |
| Folder colors | xattr `user.stoa.color`. Hide the action on filesystems without xattr support. |
| Filenames | `OsString` / `PathBuf` everywhere. Non-UTF-8 names display lossily and are operated on exactly. |
| Symlinks | Proposed: copy links as links, never follow them on delete. |
| Thumbnails | Use the freedesktop shared cache (`~/.cache/thumbnails`). |
| Clipboard | `arboard` with `wayland-data-control`. File copy/paste must interoperate with Dolphin via `text/uri-list`. |
| Workspace | Two crates to start: `stoa-core` (listing, ops, undo, no UI dependency) and `stoa-app` (GPUI shell, theme, keymap). |

## M0 — Spike (go / no-go)

Throwaway code. Every gate must pass or have a written workaround.

| Gate | Pass condition |
|---|---|
| Window | Opens on KDE Plasma Wayland. Decorations are acceptable (server-side, or client-side that looks right). |
| Virtual list | 100k rows in a release build. Scroll and keypress frame time p95 under 16 ms. |
| Components | `Table` or `VirtualList`, `Sidebar`, `Menu`, `Dialog`, `Command`, `Input` all compile and render at the pinned version. |
| Theming | A Rust token struct drives the component theme. Light and dark both work. |
| Focus and keys | Actions bound with key contexts. Context switches between list, search input, and dialog. |
| Text input | Typing, backspace, selection, and basic composition work in `Input`. |
| Clipboard | Copy files in Stoa and paste in Dolphin, and the reverse. If `arboard` cannot carry `text/uri-list`, pick another approach before M1. |
| Hot reload | Editing the token file changes the window within 100 ms via `refresh_all_windows()`. |
| Drag and drop | Informational only. Record behavior to and from Dolphin. |
| Binary | Release binary runs on a clean machine. List the runtime libraries it needs. |

Outcome: go, go with workarounds, or no-go. On no-go, reassess the UI toolkit before writing any core code.

## v0.1 — In scope

Each item is done when its acceptance criteria hold.

1. **Listing.** Opens a directory and streams entries. First rows visible under 100 ms for a 100k-entry local directory. Folders first. Hidden files toggle. Sort by name, size, date, type with a header indicator.
2. **Navigation.** `Enter` opens folders, or files with the default app. `Backspace` and `Alt+Up` go to the parent. `Alt+Left/Right` move through history. Breadcrumbs are clickable. `Ctrl+L` opens the location bar.
3. **Selection.** Arrows and `j/k` move. `Shift+arrow` extends a range. `Ctrl+click` toggles. `Ctrl+A` selects all. Focus is always visible. Selection survives sort and refresh where the items still exist.
4. **Filter.** `/` filters the current directory instantly, off the UI thread and debounced. `Esc` clears it and restores focus and selection.
5. **Create and rename.** `Ctrl+Shift+N` creates a folder and enters inline rename. `F2` renames inline. `Enter` confirms, `Esc` cancels, and a name collision shows an error.
6. **Copy, cut, paste.** `Ctrl+C/X/V`. A conflict dialog offers skip, overwrite, or rename, with apply to all. Progress is shown and the operation is cancellable. Nothing is ever overwritten silently.
7. **Delete.** `Delete` moves to trash. `Shift+Delete` deletes permanently after a confirmation dialog.
8. **Undo.** `Ctrl+Z` reverses the last undoable operation. If the filesystem changed so the reversal would conflict, it fails with a clear message and changes nothing.
9. **External changes.** `notify` events are coalesced. A bulk copy by another program does not rebuild the list hundreds of times. No stale listings.
10. **Theme.** M3 tokens as Rust structs: color roles, type scale, shape, and elevation, in light and dark. No raw hex and no pixel nudges in app code. Editing the token file hot reloads.
11. **Keymap.** Defaults are KDE-style. A user TOML file overrides any action. Duplicate bindings are flagged on load. Shortcuts shown in menus come from the same keymap.
12. **Context menu.** Right-click offers the same actions as the keyboard map, with shortcuts shown.
13. **Status bar.** Selection count, selection size, and free space.
14. **Errors.** Every failed operation reports what failed and why. No silent failure.
15. **View mode.** A persisted List/Grid toggle. Grid tiles remain virtualized and use fixed token-derived sizes.

## Out of v0.1

Tabs, split panes, preview panel, properties, folder colors, thumbnails, batch rename, activity panel beyond a basic progress indicator, drag and drop, saved searches, archives, D-Bus and KDE integration, springs and motion, remote filesystems, plugins.

Explicit non-goals: accessibility pass for now, seed-color picker, built-in editor, sync, telemetry, auto-update.

## Key contexts

| Context | Behavior |
|---|---|
| `list` | Plain letters are commands. `j/k/h/l` navigate. `/` enters search. `Space` previews. `Backspace` goes up. |
| `search` | All keys are text. `Esc` exits. `Enter` accepts and returns to the list. |
| `location` | Text input. `Enter` goes. `Esc` cancels. |
| `dialog` | Focus is trapped. `Enter` confirms, `Esc` cancels. |
| `global` | Modifier shortcuts always win in every context. |

## Core engine spec

- An `Operation` enum: create folder, rename, copy, move, trash, delete.
- Each operation is planned first (conflict detection, same-file detection, moving a folder into itself, cross-device handling) and then executed.
- Each operation has states: queued, running, cancelled, failed, done.
- Typed errors with `thiserror`. `anyhow` only at the app boundary.
- Test matrix on temp dirs: conflicts, symlinks, cross-device moves, permission failures, cancellation mid-copy, undo of each undoable operation, and non-UTF-8 names.

## Performance harness

Built in M1, before any UI exists.

- Fixtures: 10k and 100k entry directories, generated by script.
- Conditions: release build, local NVMe, warm cache, p95 over repeated runs.
- Thresholds: directory open to first rows under 100 ms. Keypress to frame under 16 ms. Filter result for 100k entries under 100 ms. Network filesystems are exempt from the 100 ms target.

## Milestones

| Milestone | Exit criteria |
|---|---|
| M0 Spike | All gates above pass or have workarounds. Decision recorded. |
| M1 Headless core | `stoa-core` implements listing and all Tier 1 operations with the test matrix green and the perf harness running. |
| M2 Keyboard shell | List view, navigation, selection, filter, and the key contexts working end to end on real directories. |
| M3 Theme and keymap | M3 token theme with light and dark, hot reload for tokens and keymap, conflict detection. |
| M4 Dependable ops | Conflict dialog, progress and cancel, trash, undo, external change refresh. This is v0.1. |
| M5 Layout | Tabs, split panes, persisted layout. |
| M6 Panels | Preview and properties sharing the right dock slot, thumbnails, folder colors. |
| Later | Batch rename, drag and drop, D-Bus and KDE integration, archives. |

## Agent build plan

One supervisor and 17 subagents. The supervisor never writes feature code. Subagents never edit files they do not own.

### Supervisor

- Owns `SCOPE.md`, the decision record, the task graph, and the contract crate surface (`stoa-core::api`: types, traits, error enums, and an in-memory fake backend).
- Freezes the contracts before dispatching a wave. Any contract change goes through the supervisor and is announced to every affected agent.
- Assigns each subagent a branch and a git worktree, reviews every handoff, merges in dependency order, and runs the gates after each merge.
- Escalation path: a blocked or failing subagent is retried once with a narrower brief, then reassigned.

### Subagents

| ID | Name | Owns | Delivers (v0.1 items) |
|---|---|---|---|
| S1 | spike-window | `spikes/window` | Wayland window, decorations, 100k-row virtual list, frame-time p95 (M0) |
| S2 | spike-components | `spikes/components` | `gpui-component` gates, token-driven theme, `Input` and text entry (M0) |
| S3 | spike-clipboard | `spikes/clipboard` | `text/uri-list` clipboard with Dolphin, drag and drop notes, runtime libraries (M0) |
| C1 | core-listing | `stoa-core/listing`, `stoa-core/watch` | Streaming listing, sort, hidden files, coalesced `notify` events (1, 9) |
| C2 | core-copy-move | `stoa-core/ops/copy_move` | Temp-then-rename copy and move, cross-device, cancellation, progress events (6) |
| C3 | core-create-rename-delete | `stoa-core/ops/fs_basic` | Create folder, rename, freedesktop trash, permanent delete (5, 7) |
| C4 | core-undo | `stoa-core/undo` | Dolphin-style linear undo stack with conflict-checked reversal (8) |
| C5 | core-planning-errors | `stoa-core/plan`, `stoa-core/error` | Conflict and same-file detection, folder-into-itself, typed errors (6, 14) |
| C6 | core-tests | `stoa-core/tests`, `fixtures` | Test matrix on temp dirs, symlinks, non-UTF-8 names, permission failures |
| C7 | perf-harness | `bench` | 10k and 100k fixtures, benchmarks, pass/fail thresholds wired into CI |
| A1 | app-keymap | `stoa-app/keymap`, `stoa-app/actions` | Actions, key contexts, TOML keymap, conflict detection, hot reload (11) |
| A2 | app-theme | `stoa-app/theme` | M3 token structs, light and dark, component theme mapping, token hot reload (10) |
| A3 | app-list-view | `stoa-app/list` | Virtualized list, columns, sort header, selection model, focus (1, 3) |
| A4 | app-navigation-filter | `stoa-app/nav`, `stoa-app/filter` | Breadcrumbs, location bar, history, off-thread `/` filter (2, 4) |
| A5 | app-dialogs-progress | `stoa-app/dialogs` | Conflict dialog, delete confirmation, progress and cancel, inline rename, error display (5, 6, 7, 14) |
| A6 | app-chrome | `stoa-app/chrome` | Context menu with shortcuts, status bar with selection and free space (12, 13) |
| Q1 | reviewer | read-only on all paths | Independent review against the checklist, `rustfmt`, workspace Clippy, GPUI conventions |

### Waves

1. **Wave 0.** S1, S2, S3 run alone. Outcome: the M0 go / no-go decision. Nothing else starts, because a no-go changes the UI toolkit.
2. **Contract freeze.** The supervisor writes `stoa-core::api` and the in-memory fake backend.
3. **Wave 1, after a go.** C1 to C7 and A1 to A6 start together, all 13 in parallel. The app agents build against the fake backend, so none of them waits for the real core.
4. **Wave 2.** Q1 reviews each branch as it lands. The supervisor swaps the fake backend for the real core and runs the integration pass.
5. **Wave 3.** Any failed gate is re-dispatched to the owner of the failing path.

### Rules for every agent

- Work only inside the owned paths, on your own branch and worktree.
- Code to the frozen contract. Never edit `stoa-core::api`. Request a change from the supervisor instead.
- No code comments inside files. Names and types carry the meaning.
- Done means the mapped acceptance criteria hold, `rustfmt` and Clippy are clean, and the agent's tests pass.
- Handoff report: what was built, which criteria it covers, which tests prove it, anything blocked, and any contract change requested.

### Merge gates

A branch merges only when all of these pass:

- `cargo fmt --check`
- workspace Clippy with warnings denied
- all `stoa-core` tests, using the C6 matrix
- the perf harness thresholds from C7
- Q1 sign-off

## Ground rule

Happy path is easy. Unhappy paths are the work.
