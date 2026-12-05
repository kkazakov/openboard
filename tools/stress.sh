#!/bin/zsh
# Repeats everyday actions in the installed app on a copy of a repository in /tmp and prints memory
# after each round: footprint (what Activity Monitor shows), malloc in use, and malloc held.
# Usage: tools/stress.sh [rounds] [actions] [repository]
#   actions: comma list of tabs,select,type,search,sheet (default: all)
#   repository: a git repository to copy (default: an empty sample repository)
# Extra settings: APP_STRESS_HOLD=<s> keeps the app open at the end (to inspect it with heap or
# footprint), MallocStackLogging=1 records allocation stacks for malloc_history.
set -euo pipefail
name=OpenBoard
rounds=${1:-20}
actions=${2:-}
source=${3:-}
dir=/tmp/$name-stress
rm -rf "$dir" && mkdir -p "$dir"
repo="$dir/repo"
if [[ -n $source ]]; then
  cp -R "$source" "$repo"
  seed=0
else
  mkdir -p "$repo"
  git -C "$repo" init -q -b main
  printf '{"version": 1}\n' > "$repo/.openboard.json"
  git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost add -A
  git -C "$repo" -c user.name=OpenBoard -c user.email=openboard@localhost commit -qm "Start"
  seed=1
fi
APP_REPO="$repo" APP_SEED=$seed APP_STRESS=$rounds APP_STRESS_ONLY=$actions \
  "$HOME/Applications/$name.app/Contents/MacOS/$name" 2>&1 | grep --line-buffered STRESS
