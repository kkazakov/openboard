//! Debounced commits, the 10-second sync worker, conflict resolution, and history read from git.
//!
//! Every edit is written to the working tree immediately by `store.rs` and queued here. Repeated
//! edits to the same entity and fields coalesce; an independent edit starts a new queue entry, so
//! each logical change gets its own commit after a two-second settle. The worker commits due entries,
//! fetches, pulls with rebase and autostash, resolves conflicts by the per-field last-writer-wins
//! rule, and pushes. Offline failures leave commits safe locally and are retried; only a failure that
//! needs a person becomes an error status.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::CoreError;
use crate::model::{SyncState, SyncStatus, TaskChange, TaskItem};
use crate::repository::now_millis;
use crate::repository::{self, Workspace};
use crate::store::{DEBOUNCE, Inner, Pending, is_managed};

const TICK: Duration = Duration::from_millis(250);

pub(crate) struct SyncConfig {
    pub(crate) remote: String,
    pub(crate) branch: String,
    pub(crate) current_branch: String,
    pub(crate) poll: u64,
}

pub(crate) struct SyncRuntime {
    config: Mutex<SyncConfig>,
    status: Mutex<SyncStatus>,
    pending: AtomicBool,
    stop: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl SyncRuntime {
    pub(crate) fn new(remote: String, current_branch: String, poll: u64) -> Self {
        let status = SyncStatus {
            state: if remote.is_empty() { SyncState::Local } else { SyncState::Synced },
            message: String::new(),
            remote: remote.clone(),
            branch: current_branch.clone(),
            pending: false,
            last_sync: 0,
        };
        Self {
            config: Mutex::new(SyncConfig {
                remote,
                branch: current_branch.clone(),
                current_branch,
                poll: poll.max(1),
            }),
            status: Mutex::new(status),
            pending: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            thread: Mutex::new(None),
        }
    }

    pub(crate) fn config(&self) -> SyncConfig {
        let config = self.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        SyncConfig {
            remote: config.remote.clone(),
            branch: config.branch.clone(),
            current_branch: config.current_branch.clone(),
            poll: config.poll,
        }
    }

    pub(crate) fn configure(&self, remote: Option<&str>, branch: Option<&str>, poll: u64) {
        let mut config = self.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        config.remote = remote.unwrap_or_default().to_string();
        if let Some(branch) = branch.filter(|branch| !branch.trim().is_empty()) {
            config.branch = branch.trim().to_string();
            config.current_branch = branch.trim().to_string();
        }
        config.poll = poll.max(1);
        let mut status = self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        status.remote = config.remote.clone();
        status.branch = config.branch.clone();
        if config.remote.is_empty() {
            status.state = SyncState::Local;
            status.message = String::new();
        }
    }

    pub(crate) fn status(&self) -> SyncStatus {
        let mut status = self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        status.pending = self.pending.load(Ordering::Relaxed);
        status
    }

    pub(crate) fn set_status(&self, state: SyncState, message: impl Into<String>, last_sync: i64) {
        let mut status = self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let config = self.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        status.state = state;
        status.message = message.into();
        status.remote = config.remote.clone();
        status.branch = config.branch.clone();
        if last_sync > 0 {
            status.last_sync = last_sync;
        }
    }

    fn set_pending(&self, pending: bool) {
        self.pending.store(pending, Ordering::Relaxed);
    }
}

/// Queues a debounced commit. Edits to the same entity and fields within the window become one
/// commit; an independent edit is a separate queue entry.
pub(crate) fn queue(inner: &Inner, entity: &str, fields: &[&str], message: &str, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let mut pending = inner.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(last) = pending.last_mut()
        && last.entity == entity
        && last.fields == fields
    {
        last.paths.extend(paths);
        last.deadline = Instant::now() + DEBOUNCE;
        inner.runtime.set_pending(true);
        return;
    }
    pending.push(Pending {
        entity: entity.to_string(),
        fields: fields.iter().map(|field| field.to_string()).collect(),
        message: message.to_string(),
        paths: paths.into_iter().collect(),
        deadline: Instant::now() + DEBOUNCE,
    });
    inner.runtime.set_pending(true);
}

/// Flushes earlier work before an independent edit, so each logical change gets its own commit.
/// Assumes the caller holds the operation and repository locks.
pub(crate) fn flush_before_locked(inner: &Inner, entity: &str, fields: &[&str]) -> Result<(), CoreError> {
    let same = {
        let pending = inner.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        pending.last().is_some_and(|last| last.entity == entity && last.fields == fields)
    };
    if !same {
        commit_due_locked(inner, true)?;
    }
    Ok(())
}

/// Commits queue entries whose debounce has passed (or every entry when `all`). Returns whether any
/// commit was made.
pub(crate) fn commit_due(inner: &Inner, all: bool) -> Result<bool, CoreError> {
    let _op = inner.lock_op();
    let _lock = inner.repo.lock()?;
    commit_due_locked(inner, all)
}

/// Assumes the caller holds the operation and repository locks.
pub(crate) fn commit_due_locked(inner: &Inner, all: bool) -> Result<bool, CoreError> {
    let mut committed = false;
    loop {
        let item = {
            let mut pending = inner.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match pending.first() {
                Some(first) if all || first.deadline <= Instant::now() => Some(pending.remove(0)),
                _ => None,
            }
        };
        let Some(item) = item else { break };
        let paths: Vec<PathBuf> = item.paths.iter().cloned().collect();
        match inner.git.commit_paths(&paths, &item.message) {
            Ok(made) => committed |= made,
            Err(error) => {
                // Put the work back so a later retry does not drop it.
                let mut pending = inner.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                pending.insert(0, item);
                inner.runtime.set_pending(true);
                inner.set_status(SyncState::Error, error.to_string());
                return Err(error);
            }
        }
    }
    let remaining = !inner.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_empty();
    inner.runtime.set_pending(remaining);
    if committed {
        inner.observe();
        let config = inner.config();
        let state = if config.remote.is_empty() { SyncState::Local } else { SyncState::Synced };
        inner.set_status(state, if config.remote.is_empty() { "No remote: commits stay on this machine." } else { "" });
    }
    Ok(committed)
}

/// Commits everything pending and any stray managed change. Used by the CLI before it exits.
pub(crate) fn commit_now(inner: &Inner) -> Result<(), CoreError> {
    commit_due(inner, true)?;
    let _op = inner.lock_op();
    let _lock = inner.repo.lock()?;
    let paths: Vec<PathBuf> = inner.git.dirty_paths()?.into_iter().filter(|path| is_managed(path)).collect();
    if !paths.is_empty() {
        inner.git.commit_paths(&paths, "Save changes")?;
        inner.observe();
    }
    Ok(())
}

/// Pushes now, never forcibly. A missing remote is a no-op.
pub(crate) fn push_now(inner: &Inner) -> Result<(), CoreError> {
    let _op = inner.lock_op();
    let config = inner.config();
    if config.remote.is_empty() {
        inner.set_status(SyncState::Local, "No remote: commits stay on this machine.");
        return Ok(());
    }
    inner.set_status(SyncState::Syncing, "Pushing");
    match inner.git.push(&config.current_branch) {
        Ok(()) => {
            inner.mark_synced();
            inner.observe();
            Ok(())
        }
        Err(error) => {
            inner.set_status(SyncState::Offline, format!("{error} Changes are safe on this machine."));
            Err(error)
        }
    }
}

/// One full cycle: commit pending work, fetch, pull with rebase/autostash, resolve, reload, push.
pub(crate) fn sync_now(inner: &Inner) -> Result<(), CoreError> {
    commit_due(inner, true)?;
    let _op = inner.lock_op();
    let _lock = inner.repo.lock()?;
    let config = inner.config();
    if config.remote.is_empty() {
        inner.set_status(SyncState::Local, "No remote: commits stay on this machine.");
        return Ok(());
    }
    inner.set_status(SyncState::Syncing, "Syncing");
    if let Err(error) = inner.git.fetch() {
        inner.set_status(SyncState::Offline, format!("{error} Changes are safe on this machine."));
        return Err(error);
    }
    let before_pull = inner.git.fingerprint();
    if let Err(error) = pull_and_resolve(inner, &config.current_branch) {
        inner.set_status(SyncState::Error, error.to_string());
        return Err(error);
    }
    if inner.git.fingerprint() != before_pull {
        inner.note_external_change();
    }
    // A pull can bring another writer's duplicate numbers; correct them in one commit.
    let mut workspace = inner.repo.load()?;
    if !workspace.renumbered.is_empty() {
        let changed = inner.repo.save(&mut workspace)?;
        let _ = inner.git.commit_paths(&changed, "Fix duplicate task ids");
        inner.observe();
    }
    if let Err(error) = inner.git.push(&config.current_branch) {
        inner.set_status(SyncState::Offline, format!("{error} Changes are safe on this machine."));
        return Err(error);
    }
    inner.mark_synced();
    inner.observe();
    Ok(())
}

fn pull_and_resolve(inner: &Inner, branch: &str) -> Result<(), CoreError> {
    let result = inner.git.pull(branch);
    if result.is_ok() {
        return Ok(());
    }
    if !inner.git.rebase_in_progress() && inner.git.unmerged_paths()?.is_empty() {
        return result;
    }
    for _ in 0..32 {
        resolve_conflicts(inner)?;
        if inner.git.unmerged_paths()?.is_empty() {
            match inner.git.rebase_continue() {
                Ok(()) => {
                    if !inner.git.rebase_in_progress() {
                        return Ok(());
                    }
                }
                Err(error) => {
                    if !inner.git.rebase_in_progress() {
                        return Err(error);
                    }
                }
            }
        }
    }
    let error = CoreError::Storage {
        message: format!(
            "Could not finish the rebase in {}. The repository is left as it was; pull by hand and press Retry.",
            inner.root.display()
        ),
    };
    let _ = inner.git.rebase_abort();
    Err(error)
}

fn resolve_conflicts(inner: &Inner) -> Result<(), CoreError> {
    let folder = inner.state_dir.join("conflicts");
    std::fs::create_dir_all(&folder)
        .map_err(|error| CoreError::Storage { message: format!("Could not create {}: {error}", folder.display()) })?;
    for path in inner.git.unmerged_paths()? {
        let (base, local, remote) = inner.git.conflict_stages(&path);
        let (merged, discarded) =
            repository::merge_document(&path, base.as_deref(), local.as_deref(), remote.as_deref())?;
        let full = inner.root.join(&path);
        match merged {
            Some(text) => {
                if let Some(parent) = full.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::write(&full, text).map_err(|error| CoreError::Storage {
                    message: format!("Could not write the merged {}: {error}", full.display()),
                })?;
                inner.git.add(&path)?;
            }
            None => {
                if full.is_file() {
                    std::fs::remove_file(&full).map_err(|error| CoreError::Storage {
                        message: format!("Could not remove {}: {error}", full.display()),
                    })?;
                }
                inner.git.add(&path)?;
            }
        }
        if let Some(discarded) = discarded {
            let stamp = now_millis();
            let name =
                path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
            let copy = folder.join(format!("{stamp}-{name}"));
            let _ = std::fs::write(&copy, discarded);
            let line = format!(
                "{stamp} {} resolved by last-writer-wins; the discarded side is at {}\n",
                path.display(),
                copy.display()
            );
            let log = inner.state_dir.join("conflicts.log");
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
                let _ = file.write_all(line.as_bytes());
            }
        }
    }
    Ok(())
}

pub(crate) fn start(inner: &Arc<Inner>) {
    let mut slot = inner.runtime.thread.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
        return;
    }
    inner.runtime.stop.store(false, Ordering::Relaxed);
    let inner = inner.clone();
    let handle = std::thread::Builder::new().name("openboard-sync".into()).spawn(move || worker(inner)).ok();
    *slot = handle;
}

pub(crate) fn stop(inner: &Inner) {
    inner.runtime.stop.store(true, Ordering::Relaxed);
    let handle = inner.runtime.thread.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
    if let Some(handle) = handle {
        let _ = handle.join();
    }
}

fn worker(inner: Arc<Inner>) {
    // Startup: commit anything left from a previous run, then pull before the app shows data.
    let _ = commit_due(&inner, true);
    let _ = sync_now(&inner);
    let mut last_tick = Instant::now();
    while !inner.runtime.stop.load(Ordering::Relaxed) {
        std::thread::sleep(TICK);
        if inner.runtime.stop.load(Ordering::Relaxed) {
            break;
        }
        if let Err(error) = commit_due(&inner, false) {
            inner.set_status(SyncState::Error, error.to_string());
        }
        let poll = Duration::from_secs(inner.config().poll.max(1));
        if last_tick.elapsed() >= poll {
            last_tick = Instant::now();
            let _ = sync_now(&inner);
        }
    }
    let _ = commit_due(&inner, true);
    let _ = push_now(&inner);
}

// MARK: History

/// Derives a task's History from `git log --follow -p` for its file, newest first. No history file is
/// written. Values are the text people see (lane names, label names, "High"), and one debounced edit
/// is one commit, so one row.
pub(crate) fn history(inner: &Inner, workspace: &Workspace, task: &TaskItem, path: &Path) -> Vec<TaskChange> {
    if path.as_os_str().is_empty() {
        return Vec::new();
    }
    let text = match inner.git.log_since(&path.to_string_lossy()) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let folder =
        path.components().next().map(|part| part.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    let project_path = PathBuf::from(&folder).join("project.md");
    let current_lane_names = |commit: &str| -> HashMap<String, String> {
        inner
            .git
            .show_file(commit, &project_path)
            .and_then(|text| repository::lane_names(&text, &project_path).ok())
            .unwrap_or_default()
    };
    let mut changes: Vec<TaskChange> = Vec::new();
    for record in text.split('\u{1e}') {
        let record = record.trim_start_matches('\n');
        if record.is_empty() {
            continue;
        }
        let Some((sha, rest)) = record.split_once('\u{1f}') else { continue };
        let (seconds, patch) = rest.split_once('\n').unwrap_or((rest, ""));
        let at: i64 = seconds.trim().parse::<i64>().unwrap_or_default() * 1000;
        let sha = sha.trim();
        let (old_path, new_path) = paths_in_patch(patch);
        let new_path = new_path.unwrap_or_else(|| path.to_path_buf());
        let old_path = old_path.unwrap_or_else(|| new_path.clone());
        let after = inner.git.show_file(sha, &new_path);
        let before = inner.git.show_file(&format!("{sha}^"), &old_path);
        let Some(after_text) = after else { continue };
        let after_snapshot = repository::task_snapshot(&after_text, &new_path).ok();
        let before_snapshot = before.as_deref().and_then(|text| repository::task_snapshot(text, &old_path).ok());
        let mut rows: Vec<(String, String, String)> = Vec::new();
        let (old_lane, old_archived) = lane_part(&old_path);
        let (new_lane, new_archived) = lane_part(&new_path);
        let lane_name = |names: &HashMap<String, String>, slug: Option<String>| -> String {
            match slug {
                Some(slug) => names.get(&slug).cloned().unwrap_or_else(|| pretty_lane(&slug)),
                None => String::new(),
            }
        };
        match &before_snapshot {
            None => {
                let names = current_lane_names(sha);
                rows.push(("created".into(), String::new(), lane_name(&names, new_lane.clone())));
            }
            Some(before) => {
                let after = after_snapshot.clone().unwrap_or_default();
                let names_before = current_lane_names(&format!("{sha}^"));
                let names_after = current_lane_names(sha);
                if before.title != after.title {
                    rows.push(("title".into(), before.title.clone(), after.title.clone()));
                }
                if before.notes != after.notes {
                    rows.push(("notes".into(), summarize(&before.notes), summarize(&after.notes)));
                }
                if !old_archived && !new_archived && old_lane != new_lane {
                    rows.push((
                        "status".into(),
                        lane_name(&names_before, old_lane.clone()),
                        lane_name(&names_after, new_lane.clone()),
                    ));
                }
                if old_archived != new_archived {
                    if new_archived {
                        rows.push(("archived".into(), String::new(), String::new()));
                    } else {
                        rows.push(("restored".into(), String::new(), String::new()));
                    }
                }
                if before.kind != after.kind {
                    rows.push(("type".into(), before.kind.clone(), after.kind.clone()));
                }
                if before.priority != after.priority {
                    rows.push(("priority".into(), before.priority.clone(), after.priority.clone()));
                }
                if before.due != after.due {
                    rows.push(("due date".into(), before.due.clone(), after.due.clone()));
                }
                if before.module != after.module {
                    rows.push(("module".into(), before.module.clone(), after.module.clone()));
                }
                if before.cycle != after.cycle {
                    rows.push(("cycle".into(), before.cycle.clone(), after.cycle.clone()));
                }
                let labels = |labels: &[String]| {
                    let mut labels = labels.to_vec();
                    labels.sort();
                    labels.join(", ")
                };
                let (before_labels, after_labels) = (labels(&before.labels), labels(&after.labels));
                if before_labels != after_labels {
                    rows.push(("labels".into(), before_labels, after_labels));
                }
            }
        }
        for (field, old_value, new_value) in rows {
            changes.push(TaskChange { task_id: task.id.clone(), at, field, old_value, new_value });
        }
    }
    let _ = workspace;
    changes
}

fn paths_in_patch(patch: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut old = None;
    let mut new = None;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("rename from ") {
            old = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            new = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("--- a/") {
            old = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("+++ b/") {
            new = Some(PathBuf::from(rest));
        }
    }
    (old, new)
}

/// The lane folder and whether the file is under `_archive`.
fn lane_part(path: &Path) -> (Option<String>, bool) {
    let parts: Vec<String> = path.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
    match parts.get(1).map(String::as_str) {
        Some("_archive") => (None, true),
        Some(lane) => (Some(lane.to_string()), false),
        None => (None, false),
    }
}

fn pretty_lane(slug: &str) -> String {
    slug.split('-')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn summarize(notes: &str) -> String {
    if notes.chars().count() <= 200 {
        notes.to_string()
    } else {
        format!("{}…", notes.chars().take(200).collect::<String>())
    }
}
