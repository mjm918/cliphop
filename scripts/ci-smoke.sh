#!/usr/bin/env bash
# Runs two test copies of the app on this computer and checks that text copied
# here goes from one copy to the other through a real session.
#
#   scripts/ci-smoke.sh target/debug/cliphop
#
# Made for the build machines. It works on a desk computer too, but it
# REPLACES WHAT IS ON YOUR CLIPBOARD.
#
# Needs a test build (`pnpm tauri build --debug --no-bundle`): only test builds
# have the `CLIPHOP_*` switches used here.

set -uo pipefail

bin="${1:?give the path to a test build of the app}"
[ -f "$bin.exe" ] && bin="$bin.exe"
[ -f "$bin" ] || { echo "No app at $bin"; exit 1; }

work="$(mktemp -d)"
host_log="$work/host.log"
member_log="$work/member.log"
: > "$host_log"
: > "$member_log"
host_pid=""
member_pid=""

# Say more than usual about the clipboard, so a failure here explains itself.
export RUST_LOG="warn,swarm_discovery=error,cliphop_lib=debug,cliphop_core=info"

stop_all() {
  [ -n "$member_pid" ] && kill "$member_pid" 2>/dev/null
  [ -n "$host_pid" ] && kill "$host_pid" 2>/dev/null
  wait 2>/dev/null
}
trap stop_all EXIT

fail() {
  echo "FAILED: $1"
  echo "----- first copy -----"
  cat "$host_log"
  echo "----- second copy -----"
  cat "$member_log"
  exit 1
}

# wait_for <text> <seconds> <what went wrong> <file>...
# Waits until the text shows up in any one of the files.
wait_for() {
  local text="$1" tries=$(($2 * 2)) problem="$3"
  shift 3
  while [ "$tries" -gt 0 ]; do
    grep -qF -- "$text" "$@" 2>/dev/null && return 0
    sleep 0.5
    tries=$((tries - 1))
  done
  fail "$problem"
}

copy_text() {
  case "$(uname -s)" in
    Darwin) printf '%s' "$1" | pbcopy ;;
    Linux) printf '%s' "$1" | xclip -selection clipboard -in >/dev/null 2>&1 ;;
    *) powershell.exe -NoProfile -Command "Set-Clipboard -Value '$1'" ;;
  esac
}

echo "Starting the first copy (it starts a session)..."
CLIPHOP_PROFILE=smoke-a CLIPHOP_AUTO=host CLIPHOP_AUTO_ALLOW=1 "$bin" 2> "$host_log" &
host_pid=$!
wait_for "phase=Hosting" 90 "the first copy did not start a session" "$host_log"

code="$(grep -o 'code=[0-9 ]*' "$host_log" | tail -1 | tr -cd '0-9')"
[ "${#code}" -eq 12 ] || fail "could not read the session code"

echo "Starting the second copy (it joins with the code)..."
CLIPHOP_PROFILE=smoke-b CLIPHOP_AUTO="join:$code" "$bin" 2> "$member_log" &
member_pid=$!
wait_for "phase=Joined" 120 "the second copy did not get into the session" "$member_log"

# Both copies watch this computer's one clipboard. Whichever sees the new text
# first sends it, and the other one must then show it as received.
text="cliphop smoke $RANDOM$RANDOM"
echo "Copying \"$text\"..."
sleep 2
copy_text "$text"
wait_for "Text/Ready/$text" 60 "the copied text did not get from one copy to the other" "$host_log" "$member_log"

echo "OK: two copies joined a session and shared the clipboard."
