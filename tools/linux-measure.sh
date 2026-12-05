#!/usr/bin/env bash
# Measures the release binary and idle CPU/RSS on Linux. Uses only a temporary repo/config/state.
# Usage: tools/linux-measure.sh [seconds]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
seconds=${1:-15}
bin=gtk/target/release/openboard-gtk
[[ -x "$bin" ]] || cargo build --release --manifest-path gtk/Cargo.toml --bin openboard-gtk
work=$(mktemp -d)
trap '[[ -n "${pid:-}" ]] && kill "$pid" 2>/dev/null || true; rm -rf "$work"' EXIT
repo="$work/repo"
mkdir -p "$repo"
git -C "$repo" init -q -b main
printf '{"version": 1}\n' > "$repo/.openboard.json"
git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost add -A
git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost commit -qm "Start"
cat > "$work/config.json" <<JSON
{"repo":"$repo","remote":"","branch":"","appearance":"light","density":"comfortable","poll_seconds":10}
JSON
size=$(stat -c %s "$bin")
OPENBOARD_REPO="$repo" OPENBOARD_CONFIG="$work/config.json" OPENBOARD_IMPORT="$root/samples/sample-data.json" \
  OPENBOARD_APPEARANCE=light OPENBOARD_STATE_DIR="$work/state" GDK_BACKEND=x11 setsid "$bin" >"$work/log" 2>&1 &
pid=$!
sleep 8
cpu0=$(awk '{print $14+$15}' "/proc/$pid/stat")
sleep "$seconds"
cpu1=$(awk '{print $14+$15}' "/proc/$pid/stat")
ticks=$(getconf CLK_TCK)
rss_kb=$(awk '/VmRSS/ {print $2}' "/proc/$pid/status")
cpu_percent=$(awk -v c="$((cpu1-cpu0))" -v t="$ticks" -v s="$seconds" 'BEGIN { printf "%.2f", (c/t/s)*100 }')
printf 'binary_bytes=%s\nbinary_human=%s\nidle_cpu_percent=%s\nidle_rss_kb=%s\nidle_rss_human=%s\n' \
  "$size" "$(numfmt --to=iec "$size")" "$cpu_percent" "$rss_kb" "$(numfmt --to=iec $((rss_kb*1024)))"
