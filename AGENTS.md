# Working with OpenBoard tasks

OpenBoard is a local project manager whose only runtime store is a git repository. You can read and
change its work items with the `openboard` command or its MCP server (`openboard mcp`). Both use the
same rules as the apps, every change is written immediately, and each logical edit becomes a git
commit after a short pause.

## Names

- Projects have a key: `WEB`. Use it wherever a project is asked for (the name works too).
- Tasks have an id: `WEB-12` (project key, dash, number). Ids follow the project key and are not
  reused.
- Status is a lane. Use the lane name ("In Progress", "Review") or a status word:
  `backlog`, `todo`, `doing`, `done`. A project may have several lanes of one status.
- Labels and modules are named per project. Unknown names are refused with the list of real ones;
  run `openboard projects` to see them. Agents can't create labels or modules.
- Priority: `none`, `low`, `medium`, `high`, `urgent`. Type: `task`, `bug`, `feature`, `improvement`.
- Due dates are `YYYY-MM-DD`.

## Command

Every command prints JSON. Errors go to stderr with exit code 1 and say what to fix. Choose the
repository with `--repo <path>` or `OPENBOARD_REPO`; the default is `~/OpenBoard`. Every write
commits locally before the command exits and never pushes.

```
openboard projects                                  projects, keys, lanes, labels, modules
openboard tasks WEB [--status doing] [--label Bug] [--module Launch] [--all] [--archived]
                                                    open work items in board order (--all adds done,
                                                    --archived lists the archived ones instead)
openboard show WEB-12                               one item with notes and change history
openboard search "header bug" [--limit 20]          search every project
openboard add WEB "Title" [--notes …] [--status todo] [--priority high] [--type bug]
              [--due 2026-12-01] [--label Bug] [--label Design] [--module Launch] [--top]
openboard edit WEB-12 [--title …] [--notes …] [--append-notes …] [--status doing]
              [--priority …] [--type …] [--due 2026-12-01 | --no-due]
              [--label …]… [--add-label …] [--remove-label …] [--module … | --no-module]
openboard move WEB-12 "In Progress"                 same as edit --status
openboard done WEB-12                               move to the Done lane
openboard archive WEB-12                            hide it from the board; kept, with its history
openboard restore WEB-12                            bring an archived item back to its lane
openboard delete WEB-12 --yes                       delete for good (no undo); prefer archive
openboard mcp                                       run as an MCP server on stdin and stdout
```

Notes are Markdown (headings, lists, `- [ ]` checklists, quotes, code, bold, italic, links); the apps
show them with a source editor and a rendered preview.

`--label` repeats; on `edit` it replaces all labels, while `--add-label` and `--remove-label`
change some. `--append-notes` adds a paragraph to the notes; prefer it to rewriting `--notes`.

## MCP

Add it to Claude Code with `claude mcp add openboard -- openboard mcp --repo ~/OpenBoard`. Tools:
`list_projects`, `list_tasks`, `get_task`, `search_tasks`, `create_task`, `update_task`,
`archive_task`, `restore_task`. They take the same fields as the command, in snake_case
(`append_notes`, `add_labels`, `include_done`, `archived`). There is no delete tool: archive instead,
which the user can undo in the app. The MCP server is long-lived, starts the sync worker, and pushes
on shutdown; the CLI never pushes.

## Good habits

- Read before you write: `show` the task, or `tasks` the lane, so you don't duplicate work.
- Keep titles short and put detail in notes. Add what you did with `append_notes`.
- Move a task to `doing` when you start it and to `done` when it's finished.
- The repository is the user's own. To get rid of a duplicate or dropped item, archive it; delete
  only when the user asks.

## Where the data is

The git repository chosen when the app was set up, usually `~/OpenBoard`. It contains
`.openboard.json` and one folder per project with `project.md`, lane folders, task `.md` files, and
`_archive/`. Pass `--repo <path>` or set `OPENBOARD_REPO` for another repository, for example a copy
in `/tmp` for trying things out. Never write to a real user's repository in tests.

<!-- The app's built-in guide (`openboard help`, the MCP server's instructions) ends above this line. -->

# Working on OpenBoard's code

For agents and people changing OpenBoard itself: a portable Rust core with two native shells, a git
repository as the only store, and no server. macOS uses SwiftUI; Linux uses GTK4 and libadwaita.

## Layout

- `core/` Rust crate `openboard-core`: models, validations, repository documents, system-git
  transport, sync, history, search, JSON import/export, the CLI, and the MCP handler.
  - `src/repository.rs` the on-disk format: `.openboard.json`, project folders, `project.md`, lane
    folders, task front matter and notes body, `_archive/`, locking, duplicate-id correction, conflict
    document merging.
  - `src/store.rs` the public `ProjectStore`: every read reloads the working tree under a lock, every
    mutation validates the whole workspace, and each edit queues a debounced commit. Task ids are
    `KEY-N`; lane ids are project-scoped (`<project-id>/<lane-slug>`) while lane folders are slugs.
  - `src/git.rs` all git work through the system `git` executable. Never force-push, reset, clean, or
    rewrite history. Identity is repo-local `OpenBoard <openboard@localhost>` only when none exists.
  - `src/sync.rs` the two-second debounce, ten-second worker, fetch/pull `--rebase --autostash`,
    push, per-field last-writer-wins from stages 1/2/3, discarded copies, and History from
    `git log --follow -p`.
  - `src/transfer.rs` JSON format version 8, older and OpenAgile files, merge/replace, sample import.
  - `src/agent.rs` tools, MCP handler, and command parser. The first part of `AGENTS.md` (above the
    marker) is the built-in guide, so keep it in step with the tools.
  - `src/cli.rs` `--repo`/`OPENBOARD_REPO`, default `~/OpenBoard`; commits but never pushes. The MCP
    server starts the worker and pushes on shutdown.
- `gtk/` the Linux app, a binary crate `openboard-gtk` that depends on `../core` directly. No UniFFI,
  no webview. `window.rs` is the Adwaita shell, sidebar, overview, modules, labels, and sync banner.
  `board.rs` is the Backlog-first board/list, drag and drop, and card menus. `task_panel.rs` is the
  inspector: details, source/preview notes, History. `dialogs.rs` has task/project/lane/label/module
  dialogs, search, settings, archived tasks, and JSON import/export. `markdown.rs` parses notes into
  native GTK widgets. `config.rs` keeps machine-local settings outside the repository.
- `Sources/OpenBoard/` the SwiftUI app. `OpenBoardApp.swift` opens the configured repository or shows
  `RepositoryBootstrap.swift` (create/clone/open). `AppModel.swift` starts the sync worker, polls
  `dataVersion`, and exposes sync status; the rest of the views keep the existing design. Generated
  bindings under `Sources/OpenBoardCore*` are made by `build.sh`; never edit them.
- `samples/sample-data.json` an export with five projects and 56 tasks. A Rust test imports it, so
  keep it in step with the export format.
- `site/` the landing page: plain HTML/CSS/JS with no build step. `site/shared/shots/` has exactly ten
  1440×900 Linux screenshots (`{overview,board,task-panel,search,settings}-{light,dark}.png`);
  `shared/facts.js` holds the measured numbers and download links.
- `packaging/linux/` the `.desktop` file and icon; `tools/linux-package.sh`, `tools/linux-measure.sh`,
  and `tools/linux-snap.sh` build, measure, and capture on Linux.
- `.github/workflows/` CI checks the core and GTK on Ubuntu and builds the SwiftUI app on macOS;
  release publishes the DMG and Linux tarball, then deploys the site.

## Build and check

- Core: `cd core && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`.
  Tests use temporary repositories only, including a bare `file://` remote for sync.
- GTK: `cd gtk && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo build --release`.
  It needs GTK4 and libadwaita development packages.
- macOS: `./build.sh` builds the core, generates bindings, builds the app, and installs it.
  `./build.sh --dmg` writes the DMG. The macOS CI job builds but does not run the app; runtime is
  verified on a Mac.
- Linux artifacts: `tools/linux-package.sh` writes the tarball; `tools/linux-measure.sh` records
  release binary bytes and steady-state idle CPU/RSS; `tools/linux-snap.sh` captures the ten
  screenshots from a temporary sample-seeded repository.
- A change is done when the focused test suites pass and, for UI, the new screenshots were inspected.

## Rules

- The repository format is the contract: `.openboard.json` version 1, `project.md` front matter,
  lane-slug folders, `<KEY>-N.md`, `_archive/`, and front matter that never repeats lane or status.
  Keep notes bodies unchanged. `archived_lanes` in `project.md` records where an archived task came
  from so restore returns it to its lane.
- Git is the only store. Do not add SQLite, a history sidecar, a linked git library, or a webview.
- Never run destructive git commands on a user's repository, and never write tests against real
  application data. Use `/tmp` repositories, config, state, and remotes.
- The core is formatted with `cargo fmt` and has no clippy warnings; CI enforces both.
- Keep the built-in guide above the marker in this file accurate for both the CLI and MCP; stdout
  must stay protocol-clean for MCP.
- The macOS app keeps its existing SwiftUI design; only repository bootstrap, sync status, and
  storage plumbing change. Do not edit generated bindings.
- System controls and colors only in GTK; no per-project theme editor, space pager, glass effects, or
  live Markdown formatting. Notes are source plus an explicit preview.
