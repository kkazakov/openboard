# Contributing

Thanks for helping. OpenBoard is kept small on purpose: one person's projects, in a human-readable
git repository, with no accounts or servers. Changes that keep it lean are the easiest to take.

## Before you start

- **Bugs:** open an issue with what you did, what you expected, and what happened. A screenshot
  helps for anything you see.
- **Features:** open an issue first, so we can agree it fits before you write it.
- **Small fixes** (typos, wording, a broken link) can go straight to a pull request.

## Making a change

1. Build the platform you are changing:
   - macOS: `./build.sh --open` (see [Build from source](README.md#build-from-source)).
   - Linux: `cargo build --release --manifest-path gtk/Cargo.toml`, then run
     `gtk/target/release/openboard-gtk`.
2. Rules, storage, sync, history, and JSON changes go in the portable Rust core (`core/`), each with
   a test: `cd core && cargo test`. Use temporary repositories, never real user data.
3. The Linux app is the GTK4 crate in `gtk/`: `cd gtk && cargo test && cargo build --release`.
   After visual changes, run `tools/linux-snap.sh` and look at the ten screenshots it writes to
   `site/shared/shots/`; those are the images the README and website use.
4. The macOS app is in `Sources/OpenBoard/` and keeps its existing SwiftUI design. Generated bindings
   under `Sources/OpenBoardCore*` are made by `build.sh`; do not edit them.
5. Every new action gets a menu item and a keyboard shortcut (`Sources/OpenBoard/AppCommands.swift`
   on macOS; the window's actions and accelerators in `gtk/src/window.rs` on Linux).

The second half of `AGENTS.md` (Working on OpenBoard's code) is the map of the code and its rules;
it's written for AI agents, and it's just as useful for people.

Tests and snapshots use repositories in `/tmp`; they never touch your real data. The old SQLite file
is not migrated: a new repository starts empty and a JSON export seeds it.

## Pull requests

- One change per pull request, with a sentence on why.
- The focused checks pass: `cd core && cargo fmt --check && cargo clippy --all-targets -- -D warnings
  && cargo test`, and the same in `gtk/` for Linux changes.
- The release notes are written from pull request titles, so make yours read well as a line in a
  changelog: "Add due-date reminders", not "fix stuff".

By contributing you agree that your work is released under the [MIT license](LICENSE).
