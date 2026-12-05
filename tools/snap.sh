#!/bin/zsh
# Opens the installed app on a fresh sample repository in /tmp, saves a light and a
# dark PNG of every page to /tmp/OpenBoard-shots, then quits.
set -euo pipefail
name=OpenBoard
repo_dir=/tmp/$name-snap
repo="$repo_dir/repo"
shots=/tmp/$name-shots

rm -rf "$repo_dir" "$shots"
mkdir -p "$repo"
git -C "$repo" init -q -b main
printf '{"version": 1}\n' > "$repo/.openboard.json"
git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost add -A
git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost commit -qm "Start"
rm -rf "$HOME/Library/Saved Application State/com.igorsyrbu.openboard.savedState"

APP_REPO="$repo" APP_SEED=1 APP_SNAPSHOT="$shots" \
  "$HOME/Applications/$name.app/Contents/MacOS/$name"
