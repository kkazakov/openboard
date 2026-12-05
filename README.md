<p align="center">
  <img src="site/shared/icons/columns-light.png" alt="" width="96" height="96">
</p>

<h1 align="center">OpenBoard</h1>

<p align="center"><b>Plan. Organize. Execute.</b><br>
A small, native project manager for one person, on macOS and Linux, with room for your AI agents.</p>

<p align="center">
  <a href="https://github.com/igorsyrbu/openboard/releases/latest/download/OpenBoard.dmg">Download for macOS</a> ·
  <a href="https://github.com/igorsyrbu/openboard/releases/latest/download/OpenBoard-linux.tar.gz">Linux tarball</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="https://igorsyrbu.github.io/openboard/">Website</a>
</p>

<p align="center"><img src="site/shared/shots/board-light.png" alt="OpenBoard on Linux: a Backlog-first Kanban board with sample projects, labels, priorities, and due dates." width="900"></p>

No accounts, no hosted service, no seats. Your work lives in a human-readable git repository that you own,
and you can export it as JSON whenever you like.

| The Linux app | CPU when idle | Memory when idle | Accounts to make |
| --- | --- | --- | --- |
| 2.0 MB | 0.20% | 269 MB | 0 |

Measured on Linux (CachyOS, GNOME Wayland) with sample data: the release `openboard-gtk` binary,
then CPU and memory during a 10-second idle sample after the app settles from startup, with the window open. The macOS app uses the same
Rust core and SwiftUI; its figures differ and are not claimed here.

## One engine, two native apps

```text
             portable Rust core (core/)
   models · rules · git repository · sync · search · history · JSON
        /                 |                  |                 \
  SwiftUI app        GTK4 app           openboard CLI       MCP server
  (macOS)            (Linux)            (git commits)       (git commits + sync)
```

The core has no SQLite, no server, and no web view. It reads and writes the repository directly,
uses the system `git` executable for transport, and exposes the same `ProjectStore` to the macOS
app, the Linux app, the command, and the MCP server.

## Features

- **Git-native storage.** Every project is a root-level folder with `project.md`. Lanes are folders;
  each task is `<KEY>-N.md` with YAML front matter and your Markdown notes unchanged. Archived tasks
  live in `_archive/`. The repository is the only runtime store and is safe to read, diff, branch,
  and back up with ordinary git tools.
- **Kanban or list.** Backlog first, then your own lanes. Drag a card between lanes or reorder it in
  place; lane and order are persisted together. Every drag has a menu alternative.
- **Work items** with ids like `WEB-12`, four types, five priorities, colored labels, due dates,
  modules, cycles, and Markdown notes.
- **A task panel** with Details and **History**. History is derived on demand from
  `git log --follow`; there is no history file. Notes use a source editor plus an explicit rendered
  preview for headings, lists, checklists, quotes, and fenced code.
- **Projects** with an Overview, Board, Modules, and Labels page, project icons and colors, pins, and
  empty, loading, and error states.
- **Search** across every project, task, and module, grouped and keyboard operable.
- **Sync with your own remote.** A configurable ten-second worker commits after a short pause,
  fetches, pulls with rebase and autostash, and pushes. Offline commits stay local and retry. A
  same-field conflict resolves to the newer `updated_at` per field; the discarded document is kept
  in the app's state folder. A delete against an edit resurrects the edited task. There is no
  conflict modal.
- **CLI and MCP.** `openboard` lists, adds, edits, moves, and archives work by the names you see. It
  commits each write and never pushes. The MCP server is long-lived and runs the same worker as the
  app.
- **JSON is still the seed and export path.** A fresh repository starts empty; import a JSON export
  to seed it. Export everything or one project. Daily JSON backups live outside the repository.
- **No migration from SQLite.** Start a new git repository and bring your JSON export across.

## Screenshots

The website shows all ten Linux states in light and dark: Overview, Board, Task panel, Search, and
Settings. A few of them:

<p align="center">
  <img src="site/shared/shots/overview-light.png" alt="OpenBoard on Linux: the project overview with progress, due work, recent completions, labels, and modules." width="48%">
  <img src="site/shared/shots/task-panel-dark.png" alt="OpenBoard on Linux: a selected task with properties and rendered notes in the dark theme." width="48%">
</p>

## Install

### macOS

Download the [latest DMG](https://github.com/igorsyrbu/openboard/releases/latest/download/OpenBoard.dmg),
open it, and drag OpenBoard into Applications. The app is not notarized, so the first time macOS says
it cannot check the developer, open System Settings › Privacy & Security and click **Open Anyway**.
After that it opens normally. Updates are manual for now: download a new DMG and replace the app; the
repository stays where it is.

### Linux

Download the [Linux tarball](https://github.com/igorsyrbu/openboard/releases/latest/download/OpenBoard-linux.tar.gz).
It contains the GTK app, the CLI, a `.desktop` file, and an icon. Install the system libraries first:

```bash
# Debian / Ubuntu
sudo apt install libgtk-4-1 libadwaita-1-0 git
# Fedora
sudo dnf install gtk4 libadwaita git
# Arch
sudo pacman -S gtk4 libadwaita git
```

Then:

```bash
tar xf OpenBoard-linux.tar.gz
cd OpenBoard-linux-x86_64
bin/openboard-gtk
# optional desktop entry
install -Dm644 openboard.desktop ~/.local/share/applications/openboard.desktop
install -Dm644 openboard.png ~/.local/share/icons/hicolor/256x256/apps/openboard.png
```

There is no AppImage or Flatpak; the tarball uses your distribution's GTK4 and libadwaita.

## Your repository

```text
~/OpenBoard/
  .openboard.json          {"version": 1}
  personal-website/
    project.md             project, lanes, labels, modules, cycles, pins
    backlog/
    to-do/
      WEB-12.md            YAML front matter + Markdown notes
    in-progress/
    done/
    _archive/
  book/
    project.md
    ...
```

Task front matter carries the visible id, number, priority, type, due date, label and module names,
order, timestamps, and the internal `updated_at`/`updated_by` used for conflict resolution. The lane
folder is the authority for status; the front matter never repeats the lane.

Create a repository in the app (the default suggestion is `~/OpenBoard`), clone your own remote, or
open an existing folder. A folder without `.openboard.json` is refused, never initialized implicitly.
Repository path, remote, branch, poll interval, and appearance are machine-local settings kept
outside the repository; credentials are never stored in it.

## Build from source

### Linux

Requirements: Rust, GTK4, libadwaita, and git.

```bash
sudo apt install libgtk-4-dev libadwaita-1-dev git   # Debian/Ubuntu
cargo build --release --manifest-path gtk/Cargo.toml
gtk/target/release/openboard-gtk
```

`tools/linux-package.sh` writes `dist/OpenBoard-linux-x86_64.tar.gz` and
`dist/OpenBoard-linux.tar.gz` with both binaries, the desktop file, and the icon.
`tools/linux-measure.sh` records release binary size and steady-state idle CPU/RSS from `/proc`.
`tools/linux-snap.sh` captures the ten sample screenshots into `site/shared/shots/` from a temporary
repository.

### macOS

Requirements: macOS 15 or later, the Xcode Command Line Tools, and Rust. Xcode itself is not needed.

```bash
git clone https://github.com/igorsyrbu/openboard
cd openboard
./build.sh --open
```

This builds the Rust core, generates the Swift bindings, builds the app, installs it to
`~/Applications/OpenBoard.app`, and links the agent command to `~/.local/bin/openboard`.
`./build.sh --dmg` also writes `dist/OpenBoard-<version>.dmg`; `./build.sh --clean` removes build
output.

## Agents

```bash
openboard help                                  # the guide, for people and agents
openboard --repo ~/OpenBoard add WEB "Fix the footer links" --label Bug
claude mcp add openboard -- openboard mcp       # or any MCP client
```

`--repo` and `OPENBOARD_REPO` choose the repository; the default is `~/OpenBoard`. The command
commits each write and never pushes. The MCP server runs the sync worker and pushes on shutdown.
Agents use the same names and rules as the apps, and archive instead of delete. The full guide is
[AGENTS.md](AGENTS.md).

## Tests and checks

```bash
cd core && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cd gtk  && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo build --release
```

The core tests cover the store semantics, JSON round trips and the bundled sample, duplicate-id
correction, and real sync against temporary bare `file://` remotes: two clones, offline reconnect,
exit push, per-field last-writer-wins with the discarded copy, delete/edit resurrection, and the CLI
and MCP flows. The GTK tests cover the Markdown block parser. CI also builds the SwiftUI app on a Mac
against freshly generated bindings; that build is the only macOS proof in this repository.

## Safety

- No destructive git commands: OpenBoard never force-pushes, resets, cleans, or rewrites history.
- The user's identity, credential helper, SSH agent, proxy, and hooks are used as they are. A
  repository-local `OpenBoard <openboard@localhost>` identity is set only when none exists.
- A repository lock serializes the apps, the CLI, and an MCP server.
- Tests and capture tooling use only temporary repositories, remotes, config, and state.

## Contributing

Issues and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). The second half of
[AGENTS.md](AGENTS.md) maps the code and its rules.

## License

[MIT](LICENSE)
