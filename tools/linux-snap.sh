#!/usr/bin/env bash
# Captures the five Linux app states in light and dark from a temporary, sample-seeded repository.
# Uses only a /tmp repo, config, and state; never touches the user's repository or appearance.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
binary="$root/gtk/target/release/openboard-gtk"
[[ -x "$binary" ]] || cargo build --release --manifest-path "$root/gtk/Cargo.toml" --bin openboard-gtk
out="$root/site/shared/shots"
work=$(mktemp -d)
trap '[[ -n "${pid:-}" ]] && kill "$pid" 2>/dev/null || true; rm -rf "$work"' EXIT
shots="$work/shots"
mkdir -p "$shots"

python3 - "$root/samples/sample-data.json" "$work/fixture.json" <<'PY'
import json, sys
source, target = sys.argv[1], sys.argv[2]
data = json.load(open(source))
replacements = {
    "The app itself: a native Mac project manager with a Rust core": "The app itself: a native project manager with a portable Rust core",
    "Command palette with ⌘K to jump to any task": "Command palette with Ctrl+K to jump to any task",
    "Rust core with SQLite storage": "Rust core with git repository storage",
    "Migration to schema 3: keys, numbers, labels": "Task keys, numbers, and labels",
    "Set up the build script without Xcode": "Set up the build script",
    "Investigate iCloud Drive as a backup target": "Investigate a cloud drive as a backup target",
}
for project in data["projects"]:
    project["notes"] = (project.get("notes") or "")
    for old, new in replacements.items():
        project["notes"] = project["notes"].replace(old, new)
for task in data["tasks"]:
    for key in ("title", "notes"):
        value = task.get(key) or ""
        for old, new in replacements.items():
            value = value.replace(old, new)
        task[key] = value
json.dump(data, open(target, "w"), indent=2)
PY

seed_repo() {
  local repo=$1
  rm -rf "$repo"
  mkdir -p "$repo"
  git -C "$repo" init -q -b main
  printf '{"version": 1}\n' > "$repo/.openboard.json"
  git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost add -A
  git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost commit -qm "Start OpenBoard repository"
}

dbus() {
  gdbus call --session --dest io.openboard.OpenBoard --object-path /io/openboard/OpenBoard \
    --method org.gtk.Actions.Activate "$1" "$2" "{}" >/dev/null 2>&1 || true
}

wait_window() {
  local name=$1
  for _ in $(seq 1 100); do
    local win
    win=$(xdotool search --name "$name" 2>/dev/null | tail -1 || true)
    if [[ -n "${win:-}" ]]; then echo "$win"; return 0; fi
    sleep 0.1
  done
  echo "no window named $name" >&2
  return 1
}

capture() {
  local win=$1 file=$2
  local raw="$work/raw.png"
  import -window "$win" "$raw"
  local width height
  width=$(identify -format '%w' "$raw")
  height=$(identify -format '%h' "$raw")
  if [[ "$width" == "1490" && "$height" == "950" ]]; then
    magick "$raw" -crop 1440x900+25+25 +repage "$shots/$file"
  elif [[ "$width" == "1440" && "$height" == "900" ]]; then
    cp "$raw" "$shots/$file"
  else
    magick "$raw" -gravity center -background white -extent 1440x900 "$shots/$file"
  fi
}

launch() {
  local theme=$1
  local repo=$work/repo-$theme
  local config=$work/config-$theme.json
  seed_repo "$repo"
  cat > "$config" <<JSON
{"repo":"$repo","remote":"","branch":"","appearance":"$theme","density":"comfortable","poll_seconds":10}
JSON
  pkill -f "$binary" 2>/dev/null || true
  sleep 0.4
  OPENBOARD_REPO="$repo" OPENBOARD_CONFIG="$config" OPENBOARD_IMPORT="$work/fixture.json" \
    OPENBOARD_APPEARANCE="$theme" OPENBOARD_STATE_DIR="$work/state-$theme" GDK_BACKEND=x11 \
    nohup "$binary" >"$work/app-$theme.log" 2>&1 &
  pid=$!
  for _ in $(seq 1 100); do
    if gdbus call --session --dest io.openboard.OpenBoard --object-path /io/openboard/OpenBoard \
      --method org.gtk.Actions.List >/dev/null 2>&1; then break; fi
    sleep 0.1
  done
  sleep 0.8
}

for theme in light dark; do
  launch "$theme"
  main=$(wait_window '^OpenBoard$')
  capture "$main" "overview-$theme.png"

  dbus section "[<'board'>]"
  sleep 0.5
  capture "$main" "board-$theme.png"

  dbus task "[<'OB-12'>]"
  sleep 0.4
  dbus preview "[]"
  sleep 0.6
  capture "$main" "task-panel-$theme.png"

  dbus search "[<'board'>]"
  sleep 0.8
  capture "$main" "search-$theme.png"

  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  pid=

  # A fresh window for Settings, so no dialog from the search state is left over.
  launch "$theme"
  main=$(wait_window '^OpenBoard$')
  dbus settings "[]"
  sleep 0.9
  settings=$(wait_window '^Settings$')
  capture "$settings" "settings-$theme.png"
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  pid=
done

for file in overview board task-panel search settings; do
  for theme in light dark; do
    identify "$shots/$file-$theme.png" | awk '{print $1, $3}'
  done
done

mkdir -p "$out"
cp "$shots"/*.png "$out"/
printf 'captured %s\n' "$(ls "$out"/*.png | wc -l) shots in $out"
