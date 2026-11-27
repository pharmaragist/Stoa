#!/usr/bin/env bash
# scripts/stoa-visual-monitor.sh
#
# Opt-in, isolated visual test harness for Stoa. It starts a NESTED KWin
# Wayland compositor on a private socket, with a private session bus and a
# private XDG_RUNTIME_DIR. It never changes the invoking shell's environment
# and never touches the user's compositor, windows, focus, or workspaces.
#
# This script is deliberately explicit: see --help and stoa-app/MONITOR.md.

set -u
umask 077

LOG_DIR=/tmp/opencode
DEFAULT_SOCKET="stoa-monitor-$(id -u)"

action=""
socket_name="$DEFAULT_SOCKET"
socket_explicit=0
settle="2"
assume_yes=0
completed=0
state=""
runtime_dir=""

declare -a app_cmd=()

die() {
  printf 'stoa-visual-monitor: %s\n' "$*" >&2
  exit 2
}

usage() {
  cat <<EOF
stoa-visual-monitor.sh — opt-in ISOLATED nested Wayland visual harness

Usage:
  $0 --start [--socket NAME] [--settle SECONDS] [--app CMD ARG...] [--yes]
  $0 --stop  [--socket NAME]
  $0 --help

  --start   Launch a nested KWin compositor on a private socket. A warning is
            printed and a TTY confirmation (type START) is required unless
            --yes is given. --yes is for deliberate non-interactive use only.
  --stop    Stop ONLY compositors/apps whose PIDs are recorded in this
            harness's PID files under $LOG_DIR/stoa-monitor-*.pid. Without
            --socket, all recorded instances are stopped.
  --socket  Socket name (default: $DEFAULT_SOCKET). The socket is created in a
            fresh private runtime directory, never in the user's runtime dir.
  --settle  Seconds to wait after launching --app before attempting capture
            (default: 2).
  --app     Optional command to launch inside the nested compositor. It MUST be
            the last option; everything after it is the command and its args.
  --yes     Skip the interactive START prompt after printing the warning.

Evidence is written to $LOG_DIR/stoa-monitor-*.log and *.png. No build is run,
no input is injected, no window is focused, and no workspace is changed.
Agents must NOT run this script during normal development; only an explicit
human invocation is allowed.
EOF
}

print_warning() {
  cat >&2 <<'EOF'
WARNING — isolated Stoa visual monitor starting
  * A NESTED KWin Wayland compositor will run on a private socket, with a
    private D-Bus session and a private XDG_RUNTIME_DIR.
  * Your shell's WAYLAND_DISPLAY, current compositor, windows, focus, and
    workspaces are NOT touched. No ydotool/xdotool/focus/workspace action runs.
  * grim screen copy is attempted ONCE. KWin's virtual backend may not expose
    a screen-copy protocol grim understands; failure is reported, not retried.
  * This harness is for deliberate human use only, not normal agent development.
EOF
}

# Linux /proc starttime is used to make sure --stop only signals the exact
# process this harness recorded, not a reused PID.
proc_start() {
  local line rest
  line=$(cat "/proc/$1/stat" 2>/dev/null) || return 1
  rest=${line##*) }
  set -- $rest
  [ $# -ge 20 ] || return 1
  printf '%s\n' "${20}"
}

pid_matches() {
  local pid=$1 expected=$2 actual
  case "$pid" in
    ''|*[!0-9]*) return 1 ;;
  esac
  [ "$pid" -gt 1 ] 2>/dev/null || return 1
  actual=$(proc_start "$pid") || return 1
  [ -n "$actual" ] && [ "$actual" = "$expected" ]
}

terminate_pid() {
  local pid=$1 expected=$2 attempt
  pid_matches "$pid" "$expected" || return 0
  kill -TERM "$pid" 2>/dev/null || true
  for attempt in 1 2 3 4 5; do
    pid_matches "$pid" "$expected" || return 0
    sleep 0.2
  done
  if pid_matches "$pid" "$expected"; then
    printf 'WARNING: tracked PID %s did not exit on TERM; sending KILL to that PID only\n' "$pid" >&2
    kill -KILL "$pid" 2>/dev/null || true
  fi
}

# State file keys (never sourced): socket, runtime_dir, pid/starttime pairs,
# and evidence paths. Only the harness writes these files.
st_socket=""
st_runtime=""
st_kwin_pid=""
st_kwin_start=""
st_dbus_pid=""
st_dbus_start=""
st_app_pid=""
st_app_start=""

read_state() {
  local file=$1 key value
  st_socket=""; st_runtime=""
  st_kwin_pid=""; st_kwin_start=""
  st_dbus_pid=""; st_dbus_start=""
  st_app_pid=""; st_app_start=""
  [ -f "$file" ] || return 1
  while IFS='=' read -r key value || [ -n "$key" ]; do
    case "$key" in
      socket)      st_socket=$value ;;
      runtime_dir) st_runtime=$value ;;
      kwin_pid)    st_kwin_pid=$value ;;
      kwin_start)  st_kwin_start=$value ;;
      dbus_pid)    st_dbus_pid=$value ;;
      dbus_start)  st_dbus_start=$value ;;
      app_pid)     st_app_pid=$value ;;
      app_start)   st_app_start=$value ;;
    esac
  done < "$file"
  [ -n "$st_kwin_pid" ] || [ -n "$st_dbus_pid" ] || [ -n "$st_app_pid" ]
}

stop_one() {
  local file=$1
  read_state "$file" || return 0

  if [ -n "$st_app_pid" ]; then
    terminate_pid "$st_app_pid" "$st_app_start"
  fi
  if [ -n "$st_kwin_pid" ]; then
    terminate_pid "$st_kwin_pid" "$st_kwin_start"
  fi
  if [ -n "$st_dbus_pid" ]; then
    terminate_pid "$st_dbus_pid" "$st_dbus_start"
  fi

  printf 'stopped recorded Stoa monitor instance (%s, socket %s)\n' "$file" "$st_socket"
  rm -f "$file"
  case "$st_runtime" in
    "$LOG_DIR"/stoa-monitor.*) rmdir "$st_runtime" 2>/dev/null || true ;;
  esac
}

stop_action() {
  local filter=${1:-} file
  local -a files=()

  for file in "$LOG_DIR"/stoa-monitor-*.pid; do
    [ -f "$file" ] || continue
    if [ -n "$filter" ]; then
      read_state "$file" || continue
      [ "$st_socket" = "$filter" ] || continue
    fi
    files+=("$file")
  done

  if [ ${#files[@]} -eq 0 ]; then
    if [ -n "$filter" ]; then
      printf 'no recorded Stoa monitor instance for socket %s\n' "$filter"
    else
      printf 'no recorded Stoa monitor instances under %s\n' "$LOG_DIR"
    fi
    return 0
  fi

  for file in "${files[@]}"; do
    stop_one "$file"
  done
}

cleanup_on_failure() {
  [ "$completed" -eq 1 ] && return 0
  trap - EXIT HUP INT TERM
  if [ -n "$state" ] && [ -f "$state" ]; then
    stop_one "$state"
  fi
  if [ -n "$runtime_dir" ] && [ -d "$runtime_dir" ]; then
    case "$runtime_dir" in
      "$LOG_DIR"/stoa-monitor.*) rmdir "$runtime_dir" 2>/dev/null || true ;;
    esac
  fi
}

validate_socket_name() {
  case "$socket_name" in
    ''|.*|*..*|*[!A-Za-z0-9._-]*) return 1 ;;
  esac
  [ "${#socket_name}" -le 80 ]
}

validate_settle() {
  [[ "$settle" =~ ^[0-9]+([.][0-9]+)?$ ]]
}

validate_app() {
  local resolved
  case "${app_cmd[0]}" in
    -*) die "--app command must not start with '-'" ;;
    */*)
      [ -x "${app_cmd[0]}" ] || die "--app command is not executable: ${app_cmd[0]}"
      ;;
    *)
      resolved=$(type -P "${app_cmd[0]}" 2>/dev/null || true)
      [ -n "$resolved" ] || die "--app command not found in PATH: ${app_cmd[0]}"
      app_cmd[0]=$resolved
      ;;
  esac
}

state_set() {
  printf '%s=%s\n' "$1" "$2" >> "$state"
}

start_action() {
  local kwin_bin dbus_bin dbus_pid dbus_start kwin_pid kwin_start app_pid app_start
  local runtime_id compositor_log app_log capture_log capture kwin_pid_tmp
  local attempt reply capture_ok=0

  type -P kwin_wayland >/dev/null 2>&1 || die "kwin_wayland is not installed"
  type -P dbus-run-session >/dev/null 2>&1 || die "dbus-run-session is not installed"
  validate_socket_name || die "invalid --socket name: $socket_name"
  validate_settle || die "invalid --settle value: $settle"
  if [ ${#app_cmd[@]} -gt 0 ]; then
    validate_app
  fi

  print_warning
  if [ "$assume_yes" -eq 0 ]; then
    [ -t 0 ] || die "refusing to start without an explicit TTY confirmation; pass --yes only if you deliberately invoked this harness"
    printf 'Type START to launch the isolated nested compositor: ' >&2
    IFS= read -r reply || die "no confirmation received"
    [ "$reply" = "START" ] || die "aborted by user"
  fi

  [ -d "$LOG_DIR" ] || mkdir -p "$LOG_DIR" || die "cannot create $LOG_DIR"
  [ -d "$LOG_DIR" ] && [ -w "$LOG_DIR" ] || die "$LOG_DIR is not writable"

  runtime_dir=$(mktemp -d "$LOG_DIR/stoa-monitor.XXXXXX") || die "cannot create private runtime directory"
  runtime_id=${runtime_dir##*/}
  runtime_id=${runtime_id#stoa-monitor.}
  state="$LOG_DIR/stoa-monitor-$runtime_id.pid"
  compositor_log="$LOG_DIR/stoa-monitor-$runtime_id-compositor.log"
  app_log="$LOG_DIR/stoa-monitor-$runtime_id-app.log"
  capture_log="$LOG_DIR/stoa-monitor-$runtime_id-capture.log"
  capture="$LOG_DIR/stoa-monitor-$runtime_id.png"
  kwin_pid_tmp="$runtime_dir/kwin.pid"

  printf '# stoa visual monitor state; generated by %s\n' "$0" > "$state"
  state_set socket "$socket_name"
  state_set runtime_dir "$runtime_dir"
  state_set compositor_log "$compositor_log"
  state_set app_log "$app_log"
  state_set capture_log "$capture_log"
  state_set capture "$capture"

  # Private session bus + nested KWin. The shim records the PID that becomes
  # kwin_wayland after exec. The parent shell's environment is never modified.
  dbus-run-session -- bash -c '
    pidfile=$1
    runtime=$2
    shift 2
    printf "%s\n" "$$" > "$pidfile"
    exec env -u DISPLAY -u WAYLAND_DISPLAY -u XAUTHORITY \
      XDG_RUNTIME_DIR="$runtime" XDG_SESSION_TYPE=wayland "$@"
  ' stoa-monitor-shim "$kwin_pid_tmp" "$runtime_dir" \
      kwin_wayland --virtual --socket "$socket_name" --width 1280 --height 800 \
      > "$compositor_log" 2>&1 &
  dbus_pid=$!
  dbus_start=$(proc_start "$dbus_pid" || true)
  state_set dbus_pid "$dbus_pid"
  state_set dbus_start "$dbus_start"

  kwin_pid=""
  for attempt in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    if [ -s "$kwin_pid_tmp" ]; then
      IFS= read -r kwin_pid < "$kwin_pid_tmp" || true
      break
    fi
    pid_matches "$dbus_pid" "$dbus_start" || die "dbus-run-session exited before KWin started; see $compositor_log"
    sleep 0.1
  done
  case "$kwin_pid" in
    ''|*[!0-9]*) die "KWin did not report a usable PID; see $compositor_log" ;;
  esac
  kwin_start=$(proc_start "$kwin_pid" || true)
  [ -n "$kwin_start" ] || die "KWin PID $kwin_pid vanished; see $compositor_log"
  state_set kwin_pid "$kwin_pid"
  state_set kwin_start "$kwin_start"

  for attempt in $(seq 1 150); do
    [ -S "$runtime_dir/$socket_name" ] && break
    pid_matches "$kwin_pid" "$kwin_start" || die "KWin exited before its socket appeared; see $compositor_log"
    sleep 0.1
  done
  [ -S "$runtime_dir/$socket_name" ] || die "no Wayland socket at $runtime_dir/$socket_name; see $compositor_log"

  if [ ${#app_cmd[@]} -gt 0 ]; then
    env -u DISPLAY -u WAYLAND_DISPLAY -u XAUTHORITY \
      XDG_RUNTIME_DIR="$runtime_dir" \
      WAYLAND_DISPLAY="$socket_name" \
      XDG_SESSION_TYPE=wayland \
      QT_QPA_PLATFORM=wayland \
      "${app_cmd[@]}" > "$app_log" 2>&1 &
    app_pid=$!
    app_start=$(proc_start "$app_pid" || true)
    state_set app_pid "$app_pid"
    state_set app_start "$app_start"
    printf 'launched app PID %s inside the nested compositor (log: %s)\n' "$app_pid" "$app_log"
  fi

  if [ "$settle" != "0" ]; then
    sleep "$settle"
  fi

  # One capture attempt only. No retries, no fallback to the real desktop.
  if type -P grim >/dev/null 2>&1; then
    if env -u DISPLAY -u WAYLAND_DISPLAY -u XAUTHORITY \
         XDG_RUNTIME_DIR="$runtime_dir" \
         WAYLAND_DISPLAY="$socket_name" \
         grim "$capture" > "$capture_log" 2>&1; then
      capture_ok=1
      state_set capture_ok 1
      printf 'screen copy: %s\n' "$capture"
    else
      printf 'WARNING: grim screen-copy failed; KWin virtual may not expose a screen-capture protocol grim understands (wlroots screencopy / org.kde.kwin.screencopy). Not retrying and not falling back to your desktop. See %s\n' "$capture_log" >&2
      state_set capture_ok 0
    fi
  else
    printf 'grim is not installed; no screen-copy attempted\n'
    state_set capture_ok unavailable
  fi

  completed=1
  trap - EXIT HUP INT TERM

  printf '\nIsolated nested compositor is running:\n'
  printf '  socket name : %s\n' "$socket_name"
  printf '  socket path : %s/%s\n' "$runtime_dir" "$socket_name"
  printf '  runtime dir : %s\n' "$runtime_dir"
  printf '  PID state   : %s\n' "$state"
  printf '  compositor  : %s\n' "$compositor_log"
  printf '  app log     : %s\n' "$app_log"
  printf '  capture log : %s\n' "$capture_log"
  if [ "$capture_ok" = "1" ]; then
    printf '  capture     : %s\n' "$capture"
  else
    printf '  capture     : %s\n' "$capture_ok"
  fi
  printf '\nStop with: %s --stop --socket %s\n' "$0" "$socket_name"
  printf 'Your own WAYLAND_DISPLAY and windows were not changed.\n'
}

trap cleanup_on_failure EXIT HUP INT TERM

while [ $# -gt 0 ]; do
  case "$1" in
    --start)
      action=start
      shift
      ;;
    --stop)
      action=stop
      shift
      ;;
    --socket)
      [ $# -ge 2 ] || die "--socket requires a NAME"
      socket_name=$2
      socket_explicit=1
      shift 2
      ;;
    --settle)
      [ $# -ge 2 ] || die "--settle requires SECONDS"
      settle=$2
      shift 2
      ;;
    --yes)
      assume_yes=1
      shift
      ;;
    --app)
      shift
      app_cmd=("$@")
      break
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown option: $1 (try --help)"
      ;;
  esac
done

case "$action" in
  start)
    start_action
    ;;
  stop)
    if [ "$socket_explicit" -eq 1 ]; then
      stop_action "$socket_name"
    else
      stop_action
    fi
    completed=1
    trap - EXIT HUP INT TERM
    ;;
  *)
    usage >&2
    die "choose --start or --stop (explicit user invocation required)"
    ;;
esac
