# Agents Flow: Portable git-native engine, native GTK4 Linux app, docs and screenshot refresh

<!-- Agents Flow skill: 3.2.0 -->

## Goal

Make OpenBoard's Rust core a portable, git-native engine and ship a native GTK4 Linux app on it, while keeping the macOS SwiftUI app and the `openboard` CLI/MCP on the same engine. Replace SQLite as the runtime store with a human-readable git working tree. Then remove every macOS screenshot, rewrite the README and website around the portable engine, and produce a new Linux screenshot set.

## Context

OpenBoard today: a Rust core (`core/`, about 4.8k LOC) holding all models, rules, SQLite queries and migrations; a SwiftUI macOS app (`Sources/OpenBoard/`, about 11k LOC, macOS 15+, AppKit/Liquid Glass) generated UniFFI bindings under `Sources/OpenBoardCore*`; a CLI and MCP server (`core/src/cli.rs`, `core/src/agent.rs`, `core/src/bin/openboard.rs`); a static website in `site/`; screenshots and clips under `site/shared/`; CI that tests only the Rust core on Ubuntu and builds the app on macOS.

This machine is Linux (CachyOS, GNOME Wayland), with Rust 1.100, GTK 4.24.2, libadwaita 1.10, git 2.56.1, libgit2 1.9.7, and no macOS toolchain. The GTK app can be built, run and screenshotted here. The SwiftUI app cannot be built or run here; it may only be statically reviewed and verified through a new macOS CI build job. Do not claim macOS runtime verification.

The user answered a two-round design interview; these decisions are binding:

- **Q1 A** — git is the only runtime store for every consumer: macOS app, GTK app, CLI, MCP. SQLite is removed from the runtime and from the build. macOS stays in scope; a CI build is its only proof here.
- **Q2 B** — GTK app parity: core workflows plus native polish (libadwaita chrome, project icons/colors, board drag, keyboard shortcuts, settings, sync state). No per-project theme editor, Arc-style space pager, Liquid Glass equivalents, or live-preview Markdown editor.
- **Q3 A** — system `git` subprocess only; no libgit2/`git2` crate.
- **Q4** — repo layout as specified in REQ-2: project folders at the root, a `project.md` per project, lane subfolders, one `.md` per task, `_archive/`, front matter, `order` field, labels/modules by name, ids `KEY-N`, renumber on duplicate id after a pull.
- **Q5 C / Q8 C2** — last-writer-wins, resolved per field by a three-way merge: base = merge-base, local, remote; each side's changed fields win; a field both sides changed goes to the newer `updated_at`, ties to `updated_by`; notes body newer wins; delete-vs-edit resurrects the edited file; the discarded side is copied to the platform state directory and logged; no UI prompt for LWW resolution.
- **Q6 A** — History is derived on demand from `git log --follow -p -- <task file>`; no history sidecar.
- **Q7 A** — delete all old screenshots and clips; README and website share one new Linux screenshot set; website copy changes from Mac-only to macOS and Linux.
- **Q9 C** — no migration from SQLite; drop the dependency; document a fresh start; JSON import remains the seed path.
- **Q10 B** — notes editor: source `GtkTextView` plus a rendered preview toggle; no live formatting.
- **Q11 B** — Linux distribution: CI-built tarball (binary, `.desktop`, icon) against system GTK4/libadwaita; no AppImage/Flatpak.
- **Q12** — repo bootstrap modes create/clone/open; `.openboard.json` marker; user-chosen location with `~/OpenBoard` suggested; optional branch defaulting to current/remote HEAD and created if missing; repo-local identity fallback; machine config outside the repo.
- **Q13 B** — CLI commits but does not push; the app and a long-lived MCP server run the 10 s sync worker that pushes.
- Settled by the orchestrator without further questions: add a macOS CI `swift build` job; screenshots are board, task panel, search, settings, and one overview, light and dark; README size/CPU/RAM are re-measured on Linux.

## Inputs

- Repository root `/home/wasp/Projects/openboard`, including `core/`, `Sources/`, `samples/sample-data.json`, `site/`, `README.md`, `AGENTS.md`, `Package.swift`, `build.sh`, `tools/`, `.github/workflows/`.
- The binding decisions above; the current macOS app's behavior and `AGENTS.md` are the reference for feature parity, but not for pixel fidelity.
- Authorized edits: Rust core and new GTK crate, SwiftUI app adjustments needed for the new store, CLI/MCP, tests, CI, README, `site/`, and the named screenshot/clip directories.
- Authorized destructive effect, exactly bounded: every file under `site/shared/shots/` and `site/shared/clips/` may be deleted and replaced; do not delete `site/shared/icons/`. No other deletions without exact need.
- Protected boundaries: no changes to the user's real application data (`~/Library/Application Support/OpenBoard/`, real stores), no credentials in the repo, no force-push/reset/clean, no unrelated user changes, no rewriting this run's own generated workflow pair.

## Selected Task Profiles

1. `intent-feature-implementation` — primary intent
2. `intent-refactor` — secondary intent (storage engine replaced with the same public store semantics)
3. `artifact-code`
4. `artifact-web-ui` (native GTK4/libadwaita UI; DESIGNER spec must target GTK widgets, not a browser)
5. `artifact-document-generic` (README, website prose)
6. `artifact-generic-files` (screenshot and clip removal/replacement)
7. `evidence-build-test`
8. `evidence-visual-browser-pdf`
9. `evidence-source-reference` (current macOS behavior and `AGENTS.md` define parity)

## Requirements

1. **REQ-1 — Git-native store replaces SQLite.** The repo working tree is the single source of truth for all reads and writes in core, CLI, MCP, and both apps. Remove `rusqlite`, the SQLite schema/migrations (`core/src/db.rs` and its callers), SQLite linker and packaging references, and every runtime SQLite claim. JSON export/import stays. No migration from an existing SQLite file; document that a new git repo starts empty and JSON import seeds it. Tests that assumed SQLite move to the git store; the `samples/sample-data.json` import test still passes.
2. **REQ-2 — On-disk format.** Repo root has `.openboard.json` containing `{"version": 1}`. Each project is a root-level folder named from a stable slug, containing `project.md` with YAML front matter for the project's existing fields (`id`, `key`, `name`, `notes`, `icon`, `color`, theme fields) plus `lanes` (`slug`, `name`, `type`, `order`), `labels` (`id`, `name`, `color`, `order`), `modules` (`id`, `name`, `description`, `order`), and pins when present. Lane subfolders use the lane slugs (`backlog`, `to-do`, `in-progress`, `done`, custom lanes likewise). Each task is `<KEY>-<N>.md` in its lane folder; archived tasks live in `_archive/`. Task front matter: `id`, `number`, `priority`, `type`, `due`, `labels` (names), `module` (name), `order`, `created`, `completed`, `archived_at`, `updated_at`, `updated_by`; the Markdown body is the notes, unchanged. The folder is the lane/status authority; front matter must not duplicate lane or status. Order is the front-matter `order`. Ids stay `KEY-N`; if a pull yields two files with the same id, the file with the later `created` is renumbered, committed once, and the UI reflects it. Format must be human-editable and stable across renames.
3. **REQ-3 — Git transport.** All git work goes through the system `git` executable, not a linked library. Use the user's identity, credential helper, SSH agent, proxy, and hooks. Set a repo-local `OpenBoard <openboard@localhost>` identity only when none is configured. Never force-push, reset, clean, or drop user changes.
4. **REQ-4 — Sync engine.** A configurable 10 s timer. Startup: commit any local dirty state, fetch and pull, then reload everything. While online: fetch/pull every tick; push after commits on every tick; push again on app exit. Each logical edit commits after a short debounce (about 2 s) with a message naming the task/project and changed fields. Offline: commits accumulate locally and pushes retry without data loss or modal prompts. One file lock serializes app, CLI, and MCP git operations. The CLI commits but never pushes (Q13 B); the app and a long-lived MCP server run the worker that pushes. Pull uses rebase/autostash. Conflicts resolve by the Q8 C2 rule: per-field three-way LWW with `updated_at`/`updated_by`, newer notes body wins, delete-vs-edit resurrects, discarded content goes to the platform state directory and a log line, and LWW resolution is silent in the UI. Only unresolvable git failures pause auto-sync and show a non-modal error banner with the repo path and retry. Both UIs reload when an external write, pull, or commit changes the store; `data_version` semantics are preserved.
5. **REQ-5 — Repo bootstrap and configuration.** The UI offers create a new repo, clone from a URL, or open an existing folder; detection uses `.openboard.json`. Remote and branch are optional; the default branch is the current branch or remote HEAD and is created if missing. Machine-local config (repo path, remote, branch, poll interval) lives outside the repo; CLI accepts `--repo` and `OPENBOARD_REPO`. A fresh install suggests `~/OpenBoard`. Never store credentials in the repo.
6. **REQ-6 — Native GTK4 Linux app.** Add an in-repo Rust crate using gtk4-rs and libadwaita-rs that depends on `openboard-core` directly (not through UniFFI). It runs natively on Wayland and X11. Parity B surfaces: project sidebar with Overview/Board/Modules/Labels; Kanban board with Backlog first and a list view; drag-and-drop between lanes that persists order; task panel with Details, notes, and History; create/edit task and project; labels/modules management; archive/restore; cross-project search; settings for light/dark/system, card density, poll interval, and repo; keyboard shortcuts for search, new task, new project, settings, quit; visible sync state and error banner; proper empty states; project icons and colors. Notes use a source editor plus a rendered preview toggle covering headings, lists, checklists, quotes, and code, without a web view. Do not build the space pager, per-project theme editor, glass effects, or live Markdown formatting.
7. **REQ-7 — History from git.** Load a task's History on demand from `git log --follow -p -- <task file>` and map front-matter and notes diffs to human entries (field, old value, new value, timestamp). No generated history file.
8. **REQ-8 — macOS app stays in scope and buildable.** Same generated `ProjectStore` surface and model shapes. Update only what the new store requires: opening/selecting/cloning a repo, first-run or Settings repo bootstrap, sync status/error display, removal of SQLite linker/libs and stale SQLite text. Preserve the existing SwiftUI design; no redesign. The macOS app cannot be run here; its acceptance is a static review against the generated bindings plus a new macOS CI build job, and the final report must say runtime was not verified.
9. **REQ-9 — CLI and MCP.** Both operate on the git repo; tool names and user-visible semantics stay the same. `openboard` accepts the repo path and commits each write; it does not push. MCP is long-lived and uses the same worker as the app. Error messages name what to fix. Update the built-in guide at the top of `AGENTS.md` (above its marker) to describe the git repo, commits, sync, and repo configuration, removing the single-file/SQLite claims. Keep it in step with the tools.
10. **REQ-10 — CI and Linux artifact.** Ubuntu CI builds and tests the core and the GTK crate (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, GTK build/tests). Add a macOS job that builds the SwiftUI app against the Rust core as the only macOS proof. Produce a Linux release artifact: tarball with the GTK binary, `.desktop` file, and icon; document the GTK4/libadwaita system dependencies. Keep existing website/release workflows working.
11. **REQ-11 — Screenshot and clip replacement.** Delete every file under `site/shared/shots/` and `site/shared/clips/`, and remove or replace every reference to them in `README.md` and `site/`. Keep `site/shared/icons/`. Capture a new set from the running GTK app on this GNOME Wayland session in light and dark: board, task panel, search, settings, and one project overview. Images must be readable, show real sample content, and contain no cursor or notification overlays. README and website use the new set.
12. **REQ-12 — README and website rewritten around the portable engine.** The README is rewritten, not patched: portable Rust core, git-native human-readable storage, two native UIs (macOS and Linux), CLI/MCP, repo layout and sync/LWW behavior, Linux install/build/download, screenshot tour, feature list, and measured Linux numbers (binary size, idle CPU, idle RAM) replacing Mac-only figures. Website copy and facts are updated wherever they claim Mac-only, SQLite, or one-file storage; the site keeps working.
13. **REQ-13 — Remove stale claims and code.** README, site, `AGENTS.md`, code comments, and help text must not claim SQLite, a single data file, or Mac-only support. Export/import documentation stays accurate. `samples/sample-data.json` remains importable.
14. **REQ-14 — Safety.** No destructive git commands, no touching real user stores or application-support data, no credentials committed, no unrelated deletion. Use temporary repos (including a bare `file://` remote) for sync tests.

## Facts for PLAN to Discover

- The complete core module map and every SQLite touchpoint: `db.rs`, `store.rs`, `transfer.rs`, `search.rs`, `agent.rs`, `cli.rs`, `lib.rs`, `error.rs`, `previous.rs`, `model.rs`, and which public methods persist which entities.
- The generated UniFFI surface and every call site in `Sources/OpenBoard/` that opens the store, polls `data_version`, handles errors, exports/imports, and reads settings.
- How `build.sh`, `Package.swift`, and `.github/workflows/*.yml` build the Rust staticlib, bindings, app, DMG, and site; what a macOS CI `swift build` job needs.
- How the current store allocates task numbers, sorts tasks/lanes, folds text changes, records `TaskChange`, handles archive, pins, labels, modules, cycles, and project themes, so the git format preserves behavior.
- Test layout, fixtures, and the `samples/sample-data.json` import test; which tests are SQLite-specific.
- Available GTK4/libadwaita crates and whether the network can fetch them; how to run the app in the current GNOME Wayland session and capture screenshots with `gnome-screenshot`; how to switch light/dark without changing the user's desktop permanently.
- Every screenshot/clip reference in `README.md`, `site/index.html`, `site/*.js`, `site/styles.css`, and `site/shared/facts.js`; which site text and numbers are Mac-only.
- Whether a file watcher (inotify) is appropriate for external-change reload, and the cost of `git status`/`fetch` on the 10 s cadence.
- The JSON export format version in `transfer.rs` and how import merges/replaces, so export/import survive the store swap.
- Existing `tools/` scripts and whether any are reusable for Linux screenshots or measurements.

## Validation

- `cd core && cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`; no SQLite dependency remains in `core/Cargo.toml` or the built artifacts.
- GTK crate builds; the app launches in the real GNOME Wayland session and these flows work: create/open repo, create project, create lanes/tasks, drag a card between lanes, reorder, edit title/notes, preview notes, search, archive/restore, view history, settings light/dark, restart and see persisted data.
- Two-client sync test against a local bare remote: edits on both clones, 10 s pull/push, external reload, offline commit then reconnect, exit push, and a same-field LWW conflict where the newer `updated_at` wins and the discarded content exists in the state directory.
- CLI test on a temp repo: add/edit/move/archive produce commits and no push; MCP server test exercises the same store and pushes on the worker. Errors are actionable.
- Format round-trip: git repo → JSON export → import into a fresh repo → same projects/tasks/labels/order; `samples/sample-data.json` import works.
- No stale references: repository-wide search finds no old screenshot/clip paths, no SQLite claims in README/site/AGENTS.md, and every README/site image and link resolves.
- Screenshots: five light and five dark images exist, are readable, and are inspected by PLAN and DESIGNER for visual quality.
- Linux measurements: release binary size, idle CPU, and idle RAM recorded and reflected in README (and site facts where applicable).
- macOS: CI workflow syntax is valid and the job is present; Swift changes are statically checked against the generated bindings. `./build.sh` cannot run here; the final report states this limitation.
- Requirements are end-to-end: no stubs, placeholders, mock sync, or "later" deferrals.

## Stopping Condition

Default: PLAN stops after the requested result is produced, every committed validation criterion is accounted for, authorized housekeeping is complete, and the final report is delivered. If continuation becomes genuinely impossible, PLAN sends a blocked notice under the canonical safety rules.