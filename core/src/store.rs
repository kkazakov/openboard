//! `ProjectStore` is the public surface every consumer uses: the two apps, the command, and an MCP
//! server. It is a thin, validating layer over [`crate::repository::Repository`]: every read reloads
//! the git working tree under a lock, every mutation validates the whole resulting workspace before
//! writing it, and each edit queues a debounced commit with a message naming the entity and fields.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::error::CoreError;
use crate::git::Git;
use crate::model::{
    Cycle, Lane, Module, NewProject, Pin, PinKind, Priority, Project, SyncState, SyncStatus, TaskChange, TaskItem,
    TaskKind, TaskLabel, TaskStatus, normalized_key, normalized_theme_colors, required_text, suggested_key,
    validate_cycle_dates, validate_date,
};
use crate::repository::{Repository, TaskMeta, Workspace, lane_folder, lane_slug, new_id, now_millis, project_color};
use crate::search::{self, SearchResults};
use crate::sync::{self, SyncRuntime};
use crate::transfer::{self, ImportMode, ImportSummary};

/// How long typing settles before an edit becomes a commit.
pub(crate) const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(uniffi::Object)]
pub struct ProjectStore {
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) root: PathBuf,
    pub(crate) repo: Repository,
    pub(crate) git: Git,
    pub(crate) op: Mutex<()>,
    pub(crate) seen: Mutex<Seen>,
    pub(crate) pending: Mutex<Vec<Pending>>,
    pub(crate) runtime: SyncRuntime,
    pub(crate) state_dir: PathBuf,
    pub(crate) user: String,
}

#[derive(Default)]
pub(crate) struct Seen {
    pub(crate) version: i64,
    pub(crate) fingerprint: u64,
}

pub(crate) struct Pending {
    pub(crate) entity: String,
    pub(crate) fields: Vec<String>,
    pub(crate) message: String,
    pub(crate) paths: BTreeSet<PathBuf>,
    pub(crate) deadline: Instant,
}

impl Inner {
    pub(crate) fn lock_op(&self) -> MutexGuard<'_, ()> {
        self.op.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn status(&self) -> SyncStatus {
        self.runtime.status()
    }

    pub(crate) fn set_status(&self, state: SyncState, message: impl Into<String>) {
        self.runtime.set_status(state, message, self.git.last_commit_time());
    }

    pub(crate) fn mark_synced(&self) {
        self.runtime.set_status(SyncState::Synced, "", now_millis());
    }

    /// Records a change that came from outside this process (a pull), so the app reloads.
    pub(crate) fn note_external_change(&self) {
        let fingerprint = self.git.fingerprint();
        let mut seen = self.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen.fingerprint != fingerprint {
            seen.fingerprint = fingerprint;
            seen.version += 1;
        }
    }

    /// Remembers the repository as this process last saw it, so our own writes and commits do not
    /// look like external changes to `data_version`.
    pub(crate) fn observe(&self) {
        let fingerprint = self.git.fingerprint();
        let mut seen = self.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        seen.fingerprint = fingerprint;
    }

    pub(crate) fn config(&self) -> sync::SyncConfig {
        self.runtime.config()
    }
}

impl ProjectStore {
    fn lock_op(&self) -> MutexGuard<'_, ()> {
        self.inner.lock_op()
    }

    fn read<T>(&self, f: impl FnOnce(&Workspace) -> Result<T, CoreError>) -> Result<T, CoreError> {
        let _op = self.lock_op();
        let _lock = self.inner.repo.lock()?;
        let mut workspace = self.inner.repo.load()?;
        if !workspace.renumbered.is_empty() {
            let changed = self.inner.repo.save(&mut workspace)?;
            self.queue("repository", &["ids"], "Fix duplicate task ids", changed);
        }
        f(&workspace)
    }

    fn write<T>(
        &self,
        entity: &str,
        fields: &[&str],
        message: &str,
        f: impl FnOnce(&mut Workspace) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let _op = self.lock_op();
        let _lock = self.inner.repo.lock()?;
        sync::flush_before_locked(&self.inner, entity, fields)?;
        let mut workspace = self.inner.repo.load()?;
        if !workspace.renumbered.is_empty() {
            let changed = self.inner.repo.save(&mut workspace)?;
            self.queue("repository", &["ids"], "Fix duplicate task ids", changed);
        }
        let value = f(&mut workspace)?;
        workspace.validate()?;
        let changed = self.inner.repo.save(&mut workspace)?;
        self.inner.observe();
        self.queue(entity, fields, message, changed);
        Ok(value)
    }

    fn queue(&self, entity: &str, fields: &[&str], message: &str, paths: Vec<PathBuf>) {
        sync::queue(&self.inner, entity, fields, message, paths);
    }
}

#[uniffi::export]
impl ProjectStore {
    /// Opens an existing OpenBoard repository. The folder must contain `.openboard.json`; a folder
    /// without it is never initialized implicitly, so a typo cannot turn into a new store.
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>, CoreError> {
        let path = PathBuf::from(path);
        crate::repository::read_marker(&path)?;
        let git = Git::new(&path);
        if !git.is_repo() {
            git.init("main")?;
        }
        git.ensure_identity()?;
        let store = Self::assemble(path, git)?;
        store.commit_dirty("Save changes from outside OpenBoard")?;
        store.inner.repo.lock()?;
        let mut workspace = store.inner.repo.load()?;
        store.inner.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).fingerprint =
            store.inner.git.fingerprint();
        if !workspace.renumbered.is_empty() {
            let changed = store.inner.repo.save(&mut workspace)?;
            store.queue("repository", &["ids"], "Fix duplicate task ids", changed);
        }
        Ok(store)
    }

    /// Creates a new repository in an empty folder (or an empty git folder), with an optional remote
    /// and branch. The default branch is `main` unless another is named.
    #[uniffi::constructor]
    pub fn create(path: String, remote: Option<String>, branch: Option<String>) -> Result<Arc<Self>, CoreError> {
        let path = PathBuf::from(path);
        if path.exists() {
            let mut entries = std::fs::read_dir(&path).map_err(|error| CoreError::Storage {
                message: format!("Could not read {}: {error}", path.display()),
            })?;
            let has_entries = entries.next().is_some();
            if path.join(crate::repository::MARKER).exists() {
                return Err(CoreError::invalid(format!(
                    "{} is already an OpenBoard repository. Open it instead.",
                    path.display()
                )));
            }
            if has_entries {
                return Err(CoreError::invalid(format!(
                    "{} is not empty. Choose an empty folder for a new repository, or open an existing one.",
                    path.display()
                )));
            }
        }
        std::fs::create_dir_all(&path)
            .map_err(|error| CoreError::Storage { message: format!("Could not create {}: {error}", path.display()) })?;
        let branch = branch.filter(|branch| !branch.trim().is_empty()).unwrap_or_else(|| "main".to_string());
        let git = Git::new(&path);
        git.init(&branch)?;
        crate::repository::write_marker(&path)?;
        let remote = remote.filter(|remote| !remote.trim().is_empty());
        if let Some(remote) = &remote {
            git.set_remote(remote)?;
        }
        git.commit_paths(&[PathBuf::from(crate::repository::MARKER)], "Start OpenBoard repository")?;
        let store = Self::assemble(path, git)?;
        store.inner.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).fingerprint =
            store.inner.git.fingerprint();
        store.inner.runtime.configure(remote.as_deref(), Some(branch.as_str()), 10);
        Ok(store)
    }

    /// Clones a repository and validates its marker. A named branch is created locally if the remote
    /// does not have it yet.
    #[uniffi::constructor]
    pub fn clone(path: String, url: String, branch: Option<String>) -> Result<Arc<Self>, CoreError> {
        if url.trim().is_empty() {
            return Err(CoreError::invalid("A clone needs a repository URL."));
        }
        let path = PathBuf::from(path);
        if path.exists() {
            let mut entries = std::fs::read_dir(&path).map_err(|error| CoreError::Storage {
                message: format!("Could not read {}: {error}", path.display()),
            })?;
            if entries.next().is_some() {
                return Err(CoreError::invalid(format!(
                    "{} is not empty. Choose an empty folder for the clone.",
                    path.display()
                )));
            }
        }
        let branch = branch.filter(|branch| !branch.trim().is_empty());
        let git = Git::clone(url.trim(), &path, branch.as_deref())?;
        crate::repository::read_marker(&path)?;
        let store = Self::assemble(path, git)?;
        store.inner.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).fingerprint =
            store.inner.git.fingerprint();
        let current = store.inner.config().current_branch;
        store.inner.runtime.configure(Some(url.trim()), Some(current.as_str()), 10);
        Ok(store)
    }

    pub fn repo_path(&self) -> String {
        self.inner.root.to_string_lossy().into_owned()
    }

    pub fn projects(&self, include_archived: bool) -> Result<Vec<Project>, CoreError> {
        self.read(|workspace| {
            Ok(workspace.projects.iter().filter(|project| include_archived || !project.archived).cloned().collect())
        })
    }

    /// Creates the project with a unique key, a color, and the lanes Backlog, To Do, In Progress, and Done.
    pub fn create_project(&self, name: String) -> Result<Project, CoreError> {
        self.create_project_from(NewProject::named(name))
    }

    /// Creates a project with its name, key, icon, color, and theme in one step, so a form that fails
    /// validation leaves nothing behind. An empty key picks a free one from the name.
    pub fn create_project_from(&self, draft: NewProject) -> Result<Project, CoreError> {
        let name = required_text(&draft.name, "Project name")?;
        let theme_colors = normalized_theme_colors(&draft.theme_colors)?;
        self.write("project", &["new"], &format!("Add project {name}"), |workspace| {
            let id = new_id();
            let key = if draft.key.trim().is_empty() {
                workspace.unique_key(&suggested_key(&name), &id)
            } else {
                let key = normalized_key(&draft.key)?;
                if workspace.key_is_taken(&key, &id) {
                    return Err(CoreError::invalid(format!("Another project already uses the key {key}.")));
                }
                key
            };
            let icon = draft.icon.trim();
            let color = draft.color.trim();
            let project = Project {
                key,
                icon: icon.to_string(),
                color: if color.is_empty() { project_color(workspace.projects.len()) } else { color.to_string() },
                id: id.clone(),
                name,
                notes: String::new(),
                archived: false,
                sort_order: workspace.next_project_order(),
                created_at: now_millis(),
                theme_colors,
                theme_mode: draft.theme_mode,
                theme_intensity: draft.theme_intensity.clamp(0, 100),
                theme_grain: draft.theme_grain.clamp(0, 100),
            };
            workspace.projects.push(project.clone());
            workspace.lanes.extend(crate::repository::default_lanes(&id));
            workspace.next_numbers.insert(id.clone(), 1);
            workspace
                .project_meta
                .insert(id.clone(), TaskMeta { updated_at: now_millis(), updated_by: self.inner.user.clone() });
            Ok(project)
        })
    }

    /// The key a new project with this name would get, for the New Project form's preview.
    pub fn suggest_project_key(&self, name: String) -> Result<String, CoreError> {
        self.read(|workspace| Ok(workspace.unique_key(&suggested_key(&name), "")))
    }

    pub fn rename_project(&self, id: String, name: String) -> Result<Project, CoreError> {
        let name = required_text(&name, "Project name")?;
        self.write("project", &["name"], &format!("Rename project to {name}"), |workspace| {
            workspace.project_mut(&id)?.name = name.clone();
            touch_project(workspace, &id, &self.inner.user);
            Ok(workspace.project(&id)?.clone())
        })
    }

    /// Saves name, notes, key, icon, color, and theme. The key must be unique; existing task ids
    /// follow it. Theme intensity and grain are clamped to 0...100.
    pub fn update_project(&self, project: Project) -> Result<Project, CoreError> {
        let name = required_text(&project.name, "Project name")?;
        let key = normalized_key(&project.key)?;
        let theme_colors = normalized_theme_colors(&project.theme_colors)?;
        self.write("project", &["details"], &format!("Edit project {key}"), |workspace| {
            let saved = workspace.project(&project.id)?.clone();
            if workspace.key_is_taken(&key, &project.id) {
                return Err(CoreError::invalid(format!("Another project already uses the key {key}.")));
            }
            let updated = Project {
                name: name.clone(),
                key: key.clone(),
                notes: project.notes.clone(),
                icon: project.icon.trim().to_string(),
                color: if project.color.trim().is_empty() { saved.color.clone() } else { project.color.clone() },
                theme_colors,
                theme_mode: project.theme_mode,
                theme_intensity: project.theme_intensity.clamp(0, 100),
                theme_grain: project.theme_grain.clamp(0, 100),
                ..saved.clone()
            };
            if saved.key != key {
                // Visible ids and file names follow the key.
                let tasks: Vec<(String, i64)> = workspace
                    .tasks
                    .iter()
                    .filter(|task| task.project_id == project.id)
                    .map(|task| (task.id.clone(), task.number))
                    .collect();
                for (old_id, number) in tasks {
                    let new_id = format!("{key}-{number}");
                    if let Some(task) = workspace.tasks.iter_mut().find(|task| task.id == old_id) {
                        task.id = new_id.clone();
                    }
                    if let Some(meta) = workspace.task_meta.remove(&old_id) {
                        workspace.task_meta.insert(new_id.clone(), meta);
                    }
                    if let Some(path) = workspace.task_paths.remove(&old_id) {
                        workspace.task_paths.insert(new_id.clone(), path);
                    }
                    if let Some(lane) = workspace.archived_lanes.remove(&old_id) {
                        workspace.archived_lanes.insert(new_id.clone(), lane);
                    }
                    for pin in
                        workspace.pins.iter_mut().filter(|pin| pin.kind == PinKind::Task && pin.item_id == old_id)
                    {
                        pin.item_id = new_id.clone();
                    }
                }
            }
            *workspace.project_mut(&project.id)? = updated.clone();
            touch_project(workspace, &project.id, &self.inner.user);
            Ok(updated)
        })
    }

    /// Moves an active project to `index` among the active projects. Archived projects keep
    /// their place after them.
    pub fn move_project(&self, id: String, index: u32) -> Result<Vec<Project>, CoreError> {
        self.write("project", &["order"], "Reorder projects", |workspace| {
            let project = workspace.project(&id)?.clone();
            if project.archived {
                return Err(CoreError::invalid("Archived projects are not in the sidebar."));
            }
            let (archived, mut active): (Vec<Project>, Vec<Project>) =
                workspace.projects.clone().into_iter().partition(|project| project.archived);
            active.retain(|other| other.id != id);
            active.insert((index as usize).min(active.len()), project);
            let order: Vec<String> = active.into_iter().chain(archived).map(|project| project.id).collect();
            workspace.set_project_order(&order);
            workspace.projects.sort_by_key(|project| project.sort_order);
            Ok(workspace.projects.iter().filter(|project| !project.archived).cloned().collect())
        })
    }

    pub fn labels(&self, project_id: String) -> Result<Vec<TaskLabel>, CoreError> {
        self.read(|workspace| {
            Ok(workspace.labels.iter().filter(|label| label.project_id == project_id).cloned().collect())
        })
    }

    pub fn create_label(&self, project_id: String, name: String, color: String) -> Result<TaskLabel, CoreError> {
        let name = required_text(&name, "Label name")?;
        self.write("label", &["new"], &format!("Add label {name}"), |workspace| {
            workspace.project(&project_id)?;
            let label = TaskLabel {
                id: new_id(),
                sort_order: workspace.next_order(&project_id, "label"),
                project_id: project_id.clone(),
                name: name.clone(),
                color,
            };
            workspace.labels.push(label.clone());
            Ok(label)
        })
    }

    /// Saves a label's name and color.
    pub fn update_label(&self, label: TaskLabel) -> Result<TaskLabel, CoreError> {
        let name = required_text(&label.name, "Label name")?;
        self.write("label", &["name"], &format!("Rename label to {name}"), |workspace| {
            let saved = workspace.label(&label.id)?.clone();
            let updated = TaskLabel { name, color: label.color, ..saved };
            if let Some(existing) = workspace.labels.iter_mut().find(|other| other.id == label.id) {
                *existing = updated.clone();
            }
            Ok(updated)
        })
    }

    pub fn delete_label(&self, id: String) -> Result<(), CoreError> {
        self.write("label", &["delete"], "Delete label", |workspace| {
            let index =
                workspace.labels.iter().position(|label| label.id == id).ok_or_else(|| CoreError::not_found(&id))?;
            workspace.labels.remove(index);
            for task in &mut workspace.tasks {
                task.label_ids.retain(|label| *label != id);
            }
            Ok(())
        })
    }

    /// Replaces the task's labels. Every label must belong to the task's project.
    pub fn set_task_labels(&self, task_id: String, label_ids: Vec<String>) -> Result<TaskItem, CoreError> {
        self.write("task", &["labels"], &format!("Edit {task_id}: labels"), |workspace| {
            let task = workspace.task(&task_id)?.clone();
            for label_id in &label_ids {
                let label = workspace.label(label_id)?;
                if label.project_id != task.project_id {
                    return Err(CoreError::invalid("A task can only use labels from its own project."));
                }
            }
            let mut label_ids = label_ids;
            label_ids.sort();
            label_ids.dedup();
            let updated = TaskItem { label_ids, ..task };
            if let Ok(existing) = workspace.task_mut(&updated.id) {
                *existing = updated.clone();
            }
            touch_task(workspace, &updated.id, &self.inner.user);
            Ok(updated)
        })
    }

    pub fn set_project_archived(&self, id: String, archived: bool) -> Result<Project, CoreError> {
        self.write("project", &["archive"], if archived { "Archive project" } else { "Restore project" }, |workspace| {
            let project = workspace.project_mut(&id)?;
            project.archived = archived;
            let project = project.clone();
            touch_project(workspace, &id, &self.inner.user);
            Ok(project)
        })
    }

    pub fn delete_project(&self, id: String) -> Result<(), CoreError> {
        self.write("project", &["delete"], "Delete project", |workspace| {
            workspace.project(&id)?;
            workspace.projects.retain(|project| project.id != id);
            workspace.lanes.retain(|lane| lane.project_id != id);
            workspace.labels.retain(|label| label.project_id != id);
            workspace.modules.retain(|module| module.project_id != id);
            workspace.cycles.retain(|cycle| cycle.project_id != id);
            workspace.pins.retain(|pin| pin.project_id != id);
            let tasks: Vec<String> =
                workspace.tasks.iter().filter(|task| task.project_id == id).map(|task| task.id.clone()).collect();
            workspace.tasks.retain(|task| task.project_id != id);
            for task in tasks {
                workspace.task_meta.remove(&task);
                workspace.archived_lanes.remove(&task);
            }
            workspace.next_numbers.remove(&id);
            workspace.project_meta.remove(&id);
            Ok(())
        })
    }

    /// The project's lanes in board order; the backlog comes first.
    pub fn lanes(&self, project_id: String) -> Result<Vec<Lane>, CoreError> {
        self.read(|workspace| Ok(workspace.lanes_of(&project_id)))
    }

    /// Adds a board lane. Lanes that are not Done go in front of the first Done lane.
    pub fn create_lane(&self, project_id: String, name: String, status: TaskStatus) -> Result<Lane, CoreError> {
        let name = required_text(&name, "Lane name")?;
        if status == TaskStatus::Backlog {
            return Err(CoreError::invalid("A project has a single backlog."));
        }
        self.write("lane", &["new"], &format!("Add lane {name}"), |workspace| {
            workspace.project(&project_id)?;
            let lanes = workspace.lanes_of(&project_id);
            let position = match status {
                TaskStatus::Done => lanes.len(),
                _ => lanes.iter().position(|lane| lane.status == TaskStatus::Done).unwrap_or(lanes.len()),
            };
            let taken: HashSet<String> = lanes.iter().map(|lane| lane_folder(&lane.id).to_string()).collect();
            let slug = lane_slug(&name, status, |candidate| taken.contains(candidate));
            let mut lane = Lane {
                id: format!("{project_id}/{slug}"),
                project_id: project_id.clone(),
                name,
                status,
                sort_order: position as i64,
            };
            let mut order: Vec<String> = lanes.iter().map(|lane| lane.id.clone()).collect();
            order.insert(position, lane.id.clone());
            for (index, id) in order.iter().enumerate() {
                if let Ok(existing) = workspace.lane_mut(id) {
                    existing.sort_order = index as i64;
                }
            }
            lane.sort_order = position as i64;
            workspace.lanes.push(lane.clone());
            Ok(lane)
        })
    }

    pub fn rename_lane(&self, id: String, name: String) -> Result<Lane, CoreError> {
        let name = required_text(&name, "Lane name")?;
        self.write("lane", &["name"], &format!("Rename lane to {name}"), |workspace| {
            let lane = workspace.lane_mut(&id)?;
            lane.name = name;
            Ok(lane.clone())
        })
    }

    /// Changes what a lane means (To Do, In Progress, Done) and updates every task in it.
    pub fn set_lane_status(&self, id: String, status: TaskStatus) -> Result<Lane, CoreError> {
        self.write("lane", &["status"], "Change lane status", |workspace| {
            let lane = workspace.lane(&id)?.clone();
            if lane.status == TaskStatus::Backlog || status == TaskStatus::Backlog {
                return Err(CoreError::invalid(
                    "The backlog stays the backlog. Other lanes can be To Do, In Progress, or Done.",
                ));
            }
            let ids: Vec<String> = workspace
                .tasks
                .iter()
                .filter(|task| task.lane_id == id && task.archived_at.is_none())
                .map(|task| task.id.clone())
                .collect();
            for task_id in ids {
                if let Ok(task) = workspace.task_mut(&task_id) {
                    *task = task.clone().with_status(status);
                    touch_task(workspace, &task_id, &self.inner.user);
                }
            }
            let lane = workspace.lane_mut(&id)?;
            lane.status = status;
            Ok(lane.clone())
        })
    }

    /// Moves a board lane to `index` among the board lanes (the backlog is not counted).
    pub fn move_lane(&self, id: String, index: u32) -> Result<Vec<Lane>, CoreError> {
        self.write("lane", &["order"], "Reorder lanes", |workspace| {
            let lane = workspace.lane(&id)?.clone();
            if lane.status == TaskStatus::Backlog {
                return Err(CoreError::invalid("The backlog is not on the board."));
            }
            let lanes = workspace.lanes_of(&lane.project_id);
            let (backlog, board): (Vec<Lane>, Vec<Lane>) =
                lanes.into_iter().partition(|lane| lane.status == TaskStatus::Backlog);
            let mut board: Vec<String> = board.into_iter().map(|lane| lane.id).filter(|other| *other != id).collect();
            board.insert((index as usize).min(board.len()), id);
            let order: Vec<String> = backlog.into_iter().map(|lane| lane.id).chain(board).collect();
            for (index, lane_id) in order.iter().enumerate() {
                if let Ok(lane) = workspace.lane_mut(lane_id) {
                    lane.sort_order = index as i64;
                }
            }
            Ok(workspace.lanes_of(&lane.project_id))
        })
    }

    /// Deletes a board lane after moving its tasks to the end of `move_tasks_to`.
    pub fn delete_lane(&self, id: String, move_tasks_to: String) -> Result<(), CoreError> {
        self.write("lane", &["delete"], "Delete lane", |workspace| {
            let lane = workspace.lane(&id)?.clone();
            if lane.status == TaskStatus::Backlog {
                return Err(CoreError::invalid("The backlog can't be deleted."));
            }
            let target = workspace.lane(&move_tasks_to)?.clone();
            if target.id == lane.id || target.project_id != lane.project_id {
                return Err(CoreError::invalid("Choose another lane in the same project for its tasks."));
            }
            let moving: Vec<String> = workspace
                .tasks
                .iter()
                .filter(|task| task.lane_id == lane.id && task.archived_at.is_none())
                .map(|task| task.id.clone())
                .collect();
            let mut order = workspace.task_ids_in_lane(&target.id);
            order.extend(moving.iter().cloned());
            for (index, task_id) in order.iter().enumerate() {
                if let Ok(task) = workspace.task_mut(task_id) {
                    task.lane_id = target.id.clone();
                    task.sort_order = index as i64 + 1;
                    *task = task.clone().with_status(target.status);
                    touch_task(workspace, task_id, &self.inner.user);
                }
            }
            workspace.lanes.retain(|lane| lane.id != id);
            Ok(())
        })
    }

    /// Every active task in the project, ordered within its lane.
    pub fn tasks(&self, project_id: String) -> Result<Vec<TaskItem>, CoreError> {
        self.read(|workspace| Ok(workspace.active_tasks_of(&project_id)))
    }

    /// Adds a task to the top or the bottom of `lane_id` and gives it the project's next number.
    pub fn create_task(&self, lane_id: String, title: String, at_top: bool) -> Result<TaskItem, CoreError> {
        let title = required_text(&title, "Task title")?;
        self.write("task", &["new"], &format!("Add task {title}"), |workspace| {
            let lane = workspace.lane(&lane_id)?.clone();
            let project = workspace.project(&lane.project_id)?.clone();
            let number = workspace.next_task_number(&project.id);
            let mut order = workspace.task_ids_in_lane(&lane.id);
            if at_top {
                order.insert(0, String::new()); // placeholder, replaced with the id below
            }
            let task = TaskItem {
                id: format!("{}-{number}", project.key),
                number,
                project_id: project.id.clone(),
                lane_id: lane.id.clone(),
                title: title.clone(),
                notes: String::new(),
                status: TaskStatus::Todo,
                priority: Priority::NoPriority,
                due_date: None,
                sort_order: 0,
                created_at: now_millis(),
                completed_at: None,
                label_ids: Vec::new(),
                kind: TaskKind::Task,
                cycle_id: None,
                module_id: None,
                archived_at: None,
            }
            .with_status(lane.status);
            if at_top {
                order[0] = task.id.clone();
            } else {
                order.push(task.id.clone());
            }
            for (index, id) in order.iter().enumerate() {
                if id.is_empty() {
                    continue;
                }
                if let Ok(existing) = workspace.task_mut(id) {
                    existing.sort_order = index as i64 + 1;
                }
            }
            let mut task = task;
            task.sort_order = order.iter().position(|id| *id == task.id).unwrap_or(0) as i64 + 1;
            workspace.tasks.push(task.clone());
            touch_task(workspace, &task.id, &self.inner.user);
            Ok(task)
        })
    }

    /// Saves title, notes, type, priority, due date, cycle, and module. Lanes change through `move_task`,
    /// labels through `set_task_labels`.
    pub fn update_task(&self, task: TaskItem) -> Result<TaskItem, CoreError> {
        let title = required_text(&task.title, "Task title")?;
        if let Some(due_date) = &task.due_date {
            validate_date(due_date)?;
        }
        self.write("task", &["details"], &format!("Edit {}: details", task.id), |workspace| {
            let saved = workspace.task(&task.id)?.clone();
            if let Some(cycle_id) = &task.cycle_id {
                let cycle = workspace.cycle(cycle_id)?;
                if cycle.project_id != saved.project_id {
                    return Err(CoreError::invalid("A task can only join a cycle of its own project."));
                }
            }
            if let Some(module_id) = &task.module_id {
                let module = workspace.module(module_id)?;
                if module.project_id != saved.project_id {
                    return Err(CoreError::invalid("A task can only join a module of its own project."));
                }
            }
            let edited = TaskItem {
                title,
                notes: task.notes,
                kind: task.kind,
                priority: task.priority,
                due_date: task.due_date,
                cycle_id: task.cycle_id,
                module_id: task.module_id,
                ..saved
            };
            if let Ok(existing) = workspace.task_mut(&edited.id) {
                *existing = edited.clone();
            }
            touch_task(workspace, &edited.id, &self.inner.user);
            Ok(edited)
        })
    }

    /// Searches every active project: projects, tasks (up to `limit`), and modules.
    /// See `search.rs` for how words match and rank.
    pub fn search(&self, query: String, limit: u32) -> Result<SearchResults, CoreError> {
        self.read(|workspace| Ok(search::search(workspace, &query, limit)))
    }

    /// The tasks of `search`, best match first.
    pub fn search_tasks(&self, query: String, limit: u32) -> Result<Vec<TaskItem>, CoreError> {
        Ok(self.search(query, limit)?.tasks)
    }

    pub fn cycles(&self, project_id: String) -> Result<Vec<Cycle>, CoreError> {
        self.read(|workspace| {
            Ok(workspace.cycles.iter().filter(|cycle| cycle.project_id == project_id).cloned().collect())
        })
    }

    pub fn create_cycle(
        &self,
        project_id: String,
        name: String,
        start_date: String,
        end_date: String,
    ) -> Result<Cycle, CoreError> {
        let name = required_text(&name, "Cycle name")?;
        validate_cycle_dates(&start_date, &end_date)?;
        self.write("cycle", &["new"], &format!("Add cycle {name}"), |workspace| {
            workspace.project(&project_id)?;
            let cycle = Cycle {
                id: new_id(),
                sort_order: workspace.next_order(&project_id, "cycle"),
                project_id: project_id.clone(),
                name: name.clone(),
                start_date: start_date.clone(),
                end_date: end_date.clone(),
            };
            workspace.cycles.push(cycle.clone());
            Ok(cycle)
        })
    }

    /// Saves a cycle's name and dates.
    pub fn update_cycle(&self, cycle: Cycle) -> Result<Cycle, CoreError> {
        let name = required_text(&cycle.name, "Cycle name")?;
        validate_cycle_dates(&cycle.start_date, &cycle.end_date)?;
        self.write("cycle", &["details"], &format!("Edit cycle {name}"), |workspace| {
            workspace.cycle(&cycle.id)?;
            let updated = Cycle { name, ..cycle };
            if let Some(existing) = workspace.cycles.iter_mut().find(|other| other.id == updated.id) {
                *existing = updated.clone();
            }
            Ok(updated)
        })
    }

    /// Deletes the cycle; its tasks stay and leave the cycle.
    pub fn delete_cycle(&self, id: String) -> Result<(), CoreError> {
        self.write("cycle", &["delete"], "Delete cycle", |workspace| {
            let index =
                workspace.cycles.iter().position(|cycle| cycle.id == id).ok_or_else(|| CoreError::not_found(&id))?;
            workspace.cycles.remove(index);
            for task in &mut workspace.tasks {
                if task.cycle_id.as_deref() == Some(id.as_str()) {
                    task.cycle_id = None;
                }
            }
            Ok(())
        })
    }

    pub fn modules(&self, project_id: String) -> Result<Vec<Module>, CoreError> {
        self.read(|workspace| {
            Ok(workspace.modules.iter().filter(|module| module.project_id == project_id).cloned().collect())
        })
    }

    pub fn create_module(&self, project_id: String, name: String, description: String) -> Result<Module, CoreError> {
        let name = required_text(&name, "Module name")?;
        self.write("module", &["new"], &format!("Add module {name}"), |workspace| {
            workspace.project(&project_id)?;
            let module = Module {
                id: new_id(),
                sort_order: workspace.next_order(&project_id, "module"),
                project_id: project_id.clone(),
                name: name.clone(),
                description: description.trim().to_string(),
            };
            workspace.modules.push(module.clone());
            Ok(module)
        })
    }

    /// Saves a module's name and description.
    pub fn update_module(&self, module: Module) -> Result<Module, CoreError> {
        let name = required_text(&module.name, "Module name")?;
        self.write("module", &["details"], &format!("Edit module {name}"), |workspace| {
            workspace.module(&module.id)?;
            let updated = Module { name, description: module.description.trim().to_string(), ..module };
            if let Some(existing) = workspace.modules.iter_mut().find(|other| other.id == updated.id) {
                *existing = updated.clone();
            }
            Ok(updated)
        })
    }

    /// Deletes the module; its tasks stay and leave the module.
    pub fn delete_module(&self, id: String) -> Result<(), CoreError> {
        self.write("module", &["delete"], "Delete module", |workspace| {
            let index =
                workspace.modules.iter().position(|module| module.id == id).ok_or_else(|| CoreError::not_found(&id))?;
            workspace.modules.remove(index);
            for task in &mut workspace.tasks {
                if task.module_id.as_deref() == Some(id.as_str()) {
                    task.module_id = None;
                }
            }
            Ok(())
        })
    }

    /// Puts the task at `index` in `lane_id` (counted without the task itself); its status follows the lane.
    pub fn move_task(&self, id: String, lane_id: String, index: u32) -> Result<TaskItem, CoreError> {
        self.write("task", &["status"], &format!("Move {id}"), |workspace| {
            move_task(workspace, &id, &lane_id, index, &self.inner.user)
        })
    }

    /// Moves the task to the top of the first lane with `status` in its project.
    pub fn set_task_status(&self, id: String, status: TaskStatus) -> Result<TaskItem, CoreError> {
        self.write("task", &["status"], &format!("Move {id}"), |workspace| {
            let task = workspace.task(&id)?.clone();
            if task.status == status {
                return Ok(task);
            }
            let lane = workspace
                .first_lane_with_status(&task.project_id, status)
                .ok_or_else(|| CoreError::invalid(format!("This project has no {} lane.", status.label())))?;
            move_task(workspace, &id, &lane.id, 0, &self.inner.user)
        })
    }

    pub fn delete_task(&self, id: String) -> Result<(), CoreError> {
        self.write("task", &["delete"], &format!("Delete {id}"), |workspace| {
            let index =
                workspace.tasks.iter().position(|task| task.id == id).ok_or_else(|| CoreError::not_found(&id))?;
            workspace.tasks.remove(index);
            workspace.task_meta.remove(&id);
            workspace.archived_lanes.remove(&id);
            workspace.pins.retain(|pin| !(pin.kind == PinKind::Task && pin.item_id == id));
            Ok(())
        })
    }

    /// The project's pins, in sidebar order.
    pub fn pins(&self, project_id: String) -> Result<Vec<Pin>, CoreError> {
        self.read(|workspace| {
            let mut pins: Vec<Pin> =
                workspace.pins.iter().filter(|pin| pin.project_id == project_id).cloned().collect();
            pins.sort_by_key(|pin| pin.sort_order);
            Ok(pins)
        })
    }

    /// Pins a task, cycle, or module to the end of its project's pins. Pinning twice keeps one pin.
    pub fn pin_item(&self, kind: PinKind, item_id: String) -> Result<Pin, CoreError> {
        self.write("pin", &["new"], "Pin item", |workspace| {
            if let Some(pin) = workspace.pins.iter().find(|pin| pin.kind == kind && pin.item_id == item_id) {
                return Ok(pin.clone());
            }
            let project_id = project_of_item(workspace, kind, &item_id)?;
            let sort_order = workspace
                .pins
                .iter()
                .filter(|pin| pin.project_id == project_id)
                .map(|pin| pin.sort_order + 1)
                .max()
                .unwrap_or(0);
            let pin = Pin { id: new_id(), project_id, kind, item_id, sort_order };
            workspace.pins.push(pin.clone());
            Ok(pin)
        })
    }

    pub fn unpin_item(&self, kind: PinKind, item_id: String) -> Result<(), CoreError> {
        self.write("pin", &["delete"], "Unpin item", |workspace| {
            workspace.pins.retain(|pin| !(pin.kind == kind && pin.item_id == item_id));
            Ok(())
        })
    }

    /// Moves a pin to `index` among its project's pins and returns them in the new order.
    pub fn move_pin(&self, id: String, index: u32) -> Result<Vec<Pin>, CoreError> {
        self.write("pin", &["order"], "Reorder pins", |workspace| {
            let pin =
                workspace.pins.iter().find(|pin| pin.id == id).cloned().ok_or_else(|| CoreError::not_found(&id))?;
            let mut order: Vec<String> = workspace
                .pins
                .iter()
                .filter(|other| other.project_id == pin.project_id && other.id != id)
                .map(|other| other.id.clone())
                .collect();
            order.insert((index as usize).min(order.len()), id.clone());
            for (index, pin_id) in order.iter().enumerate() {
                if let Some(existing) = workspace.pins.iter_mut().find(|pin| pin.id == *pin_id) {
                    existing.sort_order = index as i64;
                }
            }
            let project_id = pin.project_id.clone();
            let mut pins: Vec<Pin> =
                workspace.pins.iter().filter(|pin| pin.project_id == project_id).cloned().collect();
            pins.sort_by_key(|pin| pin.sort_order);
            Ok(pins)
        })
    }

    /// Hides a task from the board, lists, and search without deleting it. Its pins go; its history
    /// stays and notes the archive.
    pub fn archive_task(&self, id: String) -> Result<TaskItem, CoreError> {
        self.write("task", &["archive"], &format!("Archive {id}"), |workspace| {
            let task = workspace.task(&id)?.clone();
            if task.archived_at.is_some() {
                return Ok(task);
            }
            workspace.archived_lanes.insert(id.clone(), task.lane_id.clone());
            let archived = TaskItem { archived_at: Some(now_millis()), ..task };
            if let Ok(existing) = workspace.task_mut(&id) {
                *existing = archived.clone();
            }
            workspace.pins.retain(|pin| !(pin.kind == PinKind::Task && pin.item_id == id));
            touch_task(workspace, &id, &self.inner.user);
            Ok(archived)
        })
    }

    /// Puts an archived task back on the board, in the lane it left.
    pub fn restore_task(&self, id: String) -> Result<TaskItem, CoreError> {
        self.write("task", &["archive"], &format!("Restore {id}"), |workspace| {
            let task = workspace.task(&id)?.clone();
            if task.archived_at.is_none() {
                return Ok(task);
            }
            let lane_id =
                workspace.archived_lanes.get(&id).cloned().filter(|lane| workspace.lane(lane).is_ok()).unwrap_or_else(
                    || {
                        workspace
                            .lanes_of(&task.project_id)
                            .first()
                            .map(|lane| lane.id.clone())
                            .unwrap_or(task.lane_id.clone())
                    },
                );
            let lane = workspace.lane(&lane_id)?.clone();
            let restored = TaskItem { lane_id: lane.id.clone(), status: lane.status, archived_at: None, ..task };
            if let Ok(existing) = workspace.task_mut(&id) {
                *existing = restored.clone();
            }
            workspace.archived_lanes.remove(&id);
            touch_task(workspace, &id, &self.inner.user);
            Ok(restored)
        })
    }

    /// The project's archived tasks, most recently archived first.
    pub fn archived_tasks(&self, project_id: String) -> Result<Vec<TaskItem>, CoreError> {
        self.read(|workspace| {
            let mut tasks: Vec<TaskItem> = workspace
                .tasks
                .iter()
                .filter(|task| task.project_id == project_id && task.archived_at.is_some())
                .cloned()
                .collect();
            tasks.sort_by_key(|task| std::cmp::Reverse(task.archived_at));
            Ok(tasks)
        })
    }

    /// The task's changes, newest first, derived from `git log --follow -p` for its file.
    pub fn task_history(&self, task_id: String) -> Result<Vec<TaskChange>, CoreError> {
        self.read(|workspace| {
            let task = workspace.task(&task_id)?;
            let path = workspace.path_of(task).ok_or_else(|| CoreError::not_found(&task_id))?;
            Ok(crate::sync::history(&self.inner, workspace, task, &path))
        })
    }

    /// Changes whenever another process (the command, an agent, a pull) writes the repository.
    /// OpenBoard's own already-observed writes do not bump it.
    pub fn data_version(&self) -> Result<i64, CoreError> {
        let fingerprint = self.inner.git.fingerprint();
        let mut seen = self.inner.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen.fingerprint != fingerprint {
            seen.fingerprint = fingerprint;
            seen.version += 1;
        }
        Ok(seen.version)
    }

    pub fn export_json(&self) -> Result<String, CoreError> {
        self.read(|workspace| {
            transfer::export(workspace, |task| {
                let path = workspace.path_of(task).unwrap_or_default();
                crate::sync::history(&self.inner, workspace, task, &path)
            })
        })
    }

    /// One project with its lanes, labels, cycles, modules, and tasks, in the export file format.
    pub fn export_project_json(&self, project_id: String) -> Result<String, CoreError> {
        self.read(|workspace| {
            workspace.project(&project_id)?;
            transfer::export_project(workspace, &project_id, |task| {
                let path = workspace.path_of(task).unwrap_or_default();
                crate::sync::history(&self.inner, workspace, task, &path)
            })
        })
    }

    pub fn import_json(&self, json: String, mode: ImportMode) -> Result<ImportSummary, CoreError> {
        self.write("repository", &["import"], "Import JSON", |workspace| transfer::import(workspace, &json, mode))
    }

    // MARK: Sync

    /// Sets where and how often to sync. An empty remote syncs only on this machine; an empty branch
    /// keeps the current branch. The poll interval is in seconds, at least one.
    pub fn configure_sync(&self, remote: Option<String>, branch: Option<String>, poll_interval_seconds: u32) {
        let remote = remote.unwrap_or_default();
        let branch = branch.unwrap_or_default();
        if remote.trim().is_empty() {
            let _ = self.inner.git.remove_remote();
        } else if let Err(error) = self.inner.git.set_remote(remote.trim()) {
            self.inner.set_status(SyncState::Error, error.to_string());
            return;
        }
        if !branch.trim().is_empty()
            && let Err(error) = self.inner.git.ensure_branch(branch.trim())
        {
            self.inner.set_status(SyncState::Error, error.to_string());
            return;
        }
        let current = self.inner.config().current_branch;
        self.inner.runtime.configure(
            Some(remote.trim()),
            Some(if branch.trim().is_empty() { current.as_str() } else { branch.trim() }),
            poll_interval_seconds.max(1) as u64,
        );
        self.inner.observe();
    }

    /// Starts the 10-second sync worker (the app and a long-lived MCP server use it; the CLI does not).
    pub fn start_sync(&self) {
        sync::start(&self.inner);
    }

    /// Commits everything pending and runs one fetch/pull/push cycle now.
    pub fn sync_now(&self) -> Result<(), CoreError> {
        sync::sync_now(&self.inner)
    }

    /// Commits every pending edit now, synchronously. The CLI calls this before it exits; it never pushes.
    pub fn commit_now(&self) -> Result<(), CoreError> {
        sync::commit_now(&self.inner)
    }

    /// Pushes local commits now. Never forces.
    pub fn push_now(&self) -> Result<(), CoreError> {
        sync::push_now(&self.inner)
    }

    /// Stops the worker, commits what is pending, and pushes. Called when the app or MCP server exits.
    pub fn shutdown(&self) -> Result<(), CoreError> {
        sync::stop(&self.inner);
        sync::commit_now(&self.inner)?;
        sync::push_now(&self.inner)
    }

    pub fn sync_status(&self) -> SyncStatus {
        self.inner.status()
    }
}

impl ProjectStore {
    fn assemble(path: PathBuf, git: Git) -> Result<Arc<Self>, CoreError> {
        let repo = Repository::new(path.clone());
        let current_branch = git.current_branch().unwrap_or_else(|_| "main".to_string());
        let remote = git.remote_url().unwrap_or_default();
        let runtime = SyncRuntime::new(remote.clone(), current_branch, 10);
        let user = who();
        let state_dir = state_dir();
        let inner = Arc::new(Inner {
            root: path,
            repo,
            git,
            op: Mutex::new(()),
            seen: Mutex::new(Seen::default()),
            pending: Mutex::new(Vec::new()),
            runtime,
            state_dir,
            user,
        });
        {
            let _op = inner.lock_op();
            let _lock = inner.repo.lock()?;
            let workspace = inner.repo.load()?;
            workspace.validate()?;
        }
        inner.set_status(if remote.is_empty() { SyncState::Local } else { SyncState::Synced }, "");
        Ok(Arc::new(ProjectStore { inner }))
    }

    pub(crate) fn commit_dirty(&self, message: &str) -> Result<(), CoreError> {
        let _op = self.lock_op();
        let paths: Vec<PathBuf> = self.inner.git.dirty_paths()?.into_iter().filter(|path| is_managed(path)).collect();
        if !paths.is_empty() {
            self.inner.git.commit_paths(&paths, message)?;
            self.inner.observe();
        }
        Ok(())
    }
}

pub(crate) fn is_managed(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == crate::repository::MARKER)
        || path.extension().is_some_and(|extension| extension == "md")
}

pub(crate) fn who() -> String {
    std::env::var("OPENBOARD_USER")
        .ok()
        .filter(|user| !user.trim().is_empty())
        .or_else(|| std::env::var("USER").ok().filter(|user| !user.trim().is_empty()))
        .or_else(|| std::env::var("USERNAME").ok().filter(|user| !user.trim().is_empty()))
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("OPENBOARD_STATE_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    if cfg!(target_os = "macos")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join("Library/Application Support/OpenBoard/state");
    }
    if let Ok(state) = std::env::var("XDG_STATE_HOME")
        && !state.trim().is_empty()
    {
        return PathBuf::from(state).join("openboard");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/state/openboard");
    }
    PathBuf::from(".openboard-state")
}

fn touch_task(workspace: &mut Workspace, id: &str, user: &str) {
    workspace.task_meta.insert(id.to_string(), TaskMeta { updated_at: now_millis(), updated_by: user.to_string() });
}

fn touch_project(workspace: &mut Workspace, id: &str, user: &str) {
    workspace.project_meta.insert(id.to_string(), TaskMeta { updated_at: now_millis(), updated_by: user.to_string() });
}

fn project_of_item(workspace: &Workspace, kind: PinKind, item_id: &str) -> Result<String, CoreError> {
    Ok(match kind {
        PinKind::Task => workspace.task(item_id)?.project_id.clone(),
        PinKind::Cycle => workspace.cycle(item_id)?.project_id.clone(),
        PinKind::Module => workspace.module(item_id)?.project_id.clone(),
    })
}

fn move_task(
    workspace: &mut Workspace,
    id: &str,
    lane_id: &str,
    index: u32,
    user: &str,
) -> Result<TaskItem, CoreError> {
    let task = workspace.task(id)?.clone();
    let lane = workspace.lane(lane_id)?.clone();
    if lane.project_id != task.project_id {
        return Err(CoreError::invalid("A task can only move to a lane in its own project."));
    }
    let mut order: Vec<String> = workspace.task_ids_in_lane(&lane.id).into_iter().filter(|other| other != id).collect();
    order.insert((index as usize).min(order.len()), id.to_string());
    for (index, task_id) in order.iter().enumerate() {
        if let Ok(existing) = workspace.task_mut(task_id) {
            existing.lane_id = lane.id.clone();
            existing.sort_order = index as i64 + 1;
            *existing = existing.clone().with_status(lane.status);
        }
    }
    touch_task(workspace, id, user);
    Ok(workspace.task(id)?.clone())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;
    use crate::model::ThemeMode;

    fn store() -> (Arc<ProjectStore>, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProjectStore::create(dir.path().join("repo").to_string_lossy().into_owned(), None, None).unwrap();
        (store, dir)
    }

    fn lane(store: &ProjectStore, project: &Project, status: TaskStatus) -> Lane {
        store.lanes(project.id.clone()).unwrap().into_iter().find(|lane| lane.status == status).unwrap()
    }

    fn titles_in(store: &ProjectStore, lane: &Lane) -> Vec<String> {
        store
            .tasks(lane.project_id.clone())
            .unwrap()
            .into_iter()
            .filter(|task| task.lane_id == lane.id)
            .map(|task| task.title)
            .collect()
    }

    #[test]
    fn creates_and_lists_projects_in_order() {
        let (store, _dir) = store();
        store.create_project("  Website ".into()).unwrap();
        store.create_project("Book".into()).unwrap();
        let names: Vec<_> = store.projects(false).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Website", "Book"]);
    }

    #[test]
    fn new_project_gets_default_lanes_and_a_human_layout() {
        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let lanes = store.lanes(project.id.clone()).unwrap();
        let shape: Vec<_> = lanes.iter().map(|lane| (lane.name.as_str(), lane.status)).collect();
        assert_eq!(
            shape,
            [
                ("Backlog", TaskStatus::Backlog),
                ("To Do", TaskStatus::Todo),
                ("In Progress", TaskStatus::Doing),
                ("Done", TaskStatus::Done)
            ]
        );
        let todo = lanes[1].clone();
        for title in ["First", "Second"] {
            store.create_task(todo.id.clone(), title.into(), true).unwrap();
        }
        let root = dir.path().join("repo");
        assert!(root.join(".openboard.json").is_file());
        let project_md = root.join("website/project.md");
        assert!(project_md.is_file(), "{}", project_md.display());
        assert!(root.join("website/to-do/WEB-1.md").is_file());
        assert!(root.join("website/to-do/WEB-2.md").is_file());
        let task = std::fs::read_to_string(root.join("website/to-do/WEB-1.md")).unwrap();
        assert!(task.contains("id: WEB-1"));
        assert!(task.contains("number: 1"));
        assert!(!task.contains("lane:"));
        assert!(!task.contains("status:"));
        // The format enumerates the optional task keys; unset ones are written as null, not omitted.
        for key in ["due", "module", "cycle", "completed", "archived_at"] {
            assert!(task.contains(&format!("{key}: null")), "missing {key}: null in\n{task}");
        }
        assert_eq!(titles_in(&store, &todo), ["Second", "First"]);
    }

    #[test]
    fn notes_round_trip_byte_for_byte() {
        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let task = store.create_task(lane(&store, &project, TaskStatus::Todo).id, "Draft".into(), true).unwrap();
        let notes = "# Heading\n\n- [ ] one\n- [x] two\n\n```rust\nfn main() {}\n```\n";
        store.update_task(TaskItem { notes: notes.into(), ..task }).unwrap();
        let path = dir.path().join("repo/website/to-do/WEB-1.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, body) = crate::repository::split_document(&text, &path).unwrap();
        assert_eq!(body, notes);
        let reopened = ProjectStore::open(dir.path().join("repo").to_string_lossy().into_owned()).unwrap();
        let saved = reopened.tasks(project.id).unwrap().remove(0);
        assert_eq!(saved.notes, notes);
    }

    #[test]
    fn moving_reordering_archiving_and_restoring_persist() {
        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let todo = lane(&store, &project, TaskStatus::Todo);
        let doing = lane(&store, &project, TaskStatus::Doing);
        let a = store.create_task(todo.id.clone(), "A".into(), false).unwrap();
        store.create_task(todo.id.clone(), "B".into(), false).unwrap();
        let moved = store.move_task(a.id.clone(), doing.id.clone(), 0).unwrap();
        assert_eq!((moved.status, moved.lane_id.as_str()), (TaskStatus::Doing, doing.id.as_str()));
        assert_eq!(titles_in(&store, &doing), ["A"]);
        store.move_task(a.id.clone(), todo.id.clone(), 1).unwrap();
        assert_eq!(titles_in(&store, &todo), ["B", "A"]);

        let archived = store.archive_task(a.id.clone()).unwrap();
        assert!(archived.archived_at.is_some());
        assert_eq!(titles_in(&store, &todo), ["B"]);
        assert!(dir.path().join("repo/website/_archive/WEB-1.md").is_file());
        let reopened = ProjectStore::open(dir.path().join("repo").to_string_lossy().into_owned()).unwrap();
        assert_eq!(reopened.archived_tasks(project.id.clone()).unwrap().len(), 1);
        let restored = reopened.restore_task(a.id.clone()).unwrap();
        assert_eq!((restored.archived_at, restored.lane_id.clone()), (None, todo.id.clone()));
        assert_eq!(titles_in(&reopened, &todo), ["B", "A"]);
    }

    #[test]
    fn project_key_change_renames_files_and_ids() {
        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let task = store.create_task(lane(&store, &project, TaskStatus::Todo).id, "Draft".into(), true).unwrap();
        assert_eq!(task.id, "WEB-1");
        let renamed = store.update_project(Project { key: "SITE".into(), ..project.clone() }).unwrap();
        assert_eq!(renamed.key, "SITE");
        let tasks = store.tasks(project.id.clone()).unwrap();
        assert_eq!(tasks[0].id, "SITE-1");
        assert!(dir.path().join("repo/website/to-do/SITE-1.md").is_file());
        assert!(!dir.path().join("repo/website/to-do/WEB-1.md").exists());
        assert_eq!(store.search_tasks("site-1".into(), 5).unwrap()[0].id, "SITE-1");
    }

    #[test]
    fn task_numbers_are_never_reused() {
        let (store, _dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let todo = lane(&store, &project, TaskStatus::Todo);
        let one = store.create_task(todo.id.clone(), "One".into(), false).unwrap();
        let two = store.create_task(todo.id.clone(), "Two".into(), false).unwrap();
        assert_eq!((one.number, two.number), (1, 2));
        store.delete_task(two.id).unwrap();
        assert_eq!(store.create_task(todo.id, "Three".into(), true).unwrap().number, 3);
    }

    #[test]
    fn duplicate_ids_are_renumbered_once_and_committed() {
        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let todo = lane(&store, &project, TaskStatus::Todo);
        let first = store.create_task(todo.id.clone(), "First".into(), false).unwrap();
        store.commit_now().unwrap();
        let root = dir.path().join("repo");
        let copy = std::fs::read_to_string(root.join("website/to-do/WEB-1.md")).unwrap();
        let mut duplicate = copy.replace("title: First", "title: Duplicate");
        duplicate = duplicate.replace(&format!("created: {}", first.created_at), "created: 9999999999999");
        std::fs::write(root.join("website/to-do/WEB-1-copy.md"), duplicate).unwrap();
        // Same number in the same lane: the later-created file gets a fresh number and both files stay.
        let reopened = ProjectStore::open(root.to_string_lossy().into_owned()).unwrap();
        reopened.commit_now().unwrap();
        let tasks = reopened.tasks(project.id.clone()).unwrap();
        let numbers: Vec<i64> = tasks.iter().map(|task| task.number).collect();
        assert_eq!(numbers.len(), 2);
        assert!(numbers.contains(&1));
        assert!(numbers.contains(&2), "{numbers:?}");
        let kept = tasks.iter().find(|task| task.number == 1).unwrap();
        let renumbered = tasks.iter().find(|task| task.number == 2).unwrap();
        assert_eq!((kept.id.as_str(), kept.title.as_str()), (first.id.as_str(), "First"));
        assert_eq!(renumbered.title, "Duplicate");
        let log = reopened.inner.git.run(&["log", "--format=%s"]).unwrap();
        assert!(String::from_utf8_lossy(&log.stdout).contains("Fix duplicate task ids"));
    }

    #[test]
    fn duplicate_ids_keep_each_files_metadata_in_different_lanes() {
        fn set(text: String, key: &str, value: &str) -> String {
            let prefix = format!("{key}:");
            let mut text = text
                .lines()
                .map(|line| if line.starts_with(&prefix) { format!("{key}: {value}") } else { line.to_string() })
                .collect::<Vec<_>>()
                .join("\n");
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text
        }

        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let backlog = lane(&store, &project, TaskStatus::Backlog);
        let todo = lane(&store, &project, TaskStatus::Todo);
        store.create_task(backlog.id.clone(), "Unrelated".into(), false).unwrap();
        let later = store.create_task(todo.id.clone(), "Later".into(), false).unwrap();
        assert_eq!(later.id, "WEB-2");
        store.pin_item(PinKind::Task, later.id.clone()).unwrap();
        store.commit_now().unwrap();

        let root = dir.path().join("repo");
        let later_path = root.join("website/to-do/WEB-2.md");
        let later_text = std::fs::read_to_string(&later_path).unwrap();
        let mut earlier_text = set(later_text.clone(), "title", "Earlier");
        earlier_text = set(earlier_text, "created", "1000");
        earlier_text = set(earlier_text, "updated_at", "2000");
        earlier_text = set(earlier_text, "updated_by", "earlier-user");
        std::fs::write(root.join("website/backlog/WEB-2.md"), earlier_text).unwrap();
        let mut later_text = set(later_text, "created", "3000");
        later_text = set(later_text, "updated_at", "4000");
        later_text = set(later_text, "updated_by", "later-user");
        std::fs::write(&later_path, later_text).unwrap();

        // Reopen with two WEB-2 files in different lanes. The earlier file keeps WEB-2; the later
        // file becomes WEB-3 with its own metadata, and the pin stays on the kept task.
        let reopened = ProjectStore::open(root.to_string_lossy().into_owned()).unwrap();
        reopened.commit_now().unwrap();
        let tasks = reopened.tasks(project.id.clone()).unwrap();
        let earlier = tasks.iter().find(|task| task.title == "Earlier").unwrap();
        let later = tasks.iter().find(|task| task.title == "Later").unwrap();
        assert_eq!((earlier.id.as_str(), earlier.number), ("WEB-2", 2));
        assert_eq!((later.id.as_str(), later.number), ("WEB-3", 3));
        assert_eq!(earlier.lane_id, backlog.id);
        assert_eq!(later.lane_id, todo.id);

        let earlier_file = std::fs::read_to_string(root.join("website/backlog/WEB-2.md")).unwrap();
        let later_file = std::fs::read_to_string(root.join("website/to-do/WEB-3.md")).unwrap();
        assert!(earlier_file.contains("updated_at: 2000"));
        assert!(earlier_file.contains("updated_by: earlier-user"));
        assert!(later_file.contains("updated_at: 4000"));
        assert!(later_file.contains("updated_by: later-user"));
        assert!(!root.join("website/to-do/WEB-2.md").exists(), "the later file moved to WEB-3");

        let pins = reopened.pins(project.id.clone()).unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].item_id, "WEB-2");

        let output = reopened.inner.git.run(&["log", "--format=%s"]).unwrap();
        let subjects = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            subjects.lines().filter(|line| *line == "Fix duplicate task ids").count(),
            1,
            "exactly one correction commit:\n{subjects}"
        );
    }

    #[test]
    fn data_version_changes_only_for_external_writes() {
        let (store, dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let before = store.data_version().unwrap();
        store.create_task(lane(&store, &project, TaskStatus::Todo).id, "A".into(), true).unwrap();
        assert_eq!(store.data_version().unwrap(), before);
        std::fs::write(dir.path().join("repo/website/to-do/WEB-1.md"), "---\nid: WEB-1\nnumber: 1\ntitle: Edited outside\npriority: none\ntype: task\norder: 1\ncreated: 1\n---\nExternal notes\n").unwrap();
        assert!(store.data_version().unwrap() > before);
    }

    #[test]
    fn history_comes_from_git_and_names_the_fields() {
        let (store, _dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let todo = lane(&store, &project, TaskStatus::Todo);
        let doing = lane(&store, &project, TaskStatus::Doing);
        let task = store.create_task(todo.id.clone(), "Fix header".into(), false).unwrap();
        store.commit_now().unwrap();
        store
            .update_task(TaskItem { title: "Fix the header".into(), priority: Priority::High, ..task.clone() })
            .unwrap();
        store.commit_now().unwrap();
        store.move_task(task.id.clone(), doing.id.clone(), 0).unwrap();
        store.commit_now().unwrap();
        let history = store.task_history(task.id.clone()).unwrap();
        let fields: Vec<&str> = history.iter().map(|change| change.field.as_str()).collect();
        assert!(fields.contains(&"created"), "{fields:?}");
        assert!(fields.contains(&"title"), "{fields:?}");
        assert!(fields.contains(&"priority"), "{fields:?}");
        assert!(fields.contains(&"status"), "{fields:?}");
        let status = history.iter().find(|change| change.field == "status").unwrap();
        assert_eq!((status.old_value.as_str(), status.new_value.as_str()), ("To Do", "In Progress"));
    }

    #[test]
    fn theme_round_trips_through_project_md() {
        let (store, _dir) = store();
        let project = store.create_project("Website".into()).unwrap();
        let updated = store
            .update_project(Project {
                theme_colors: vec!["#a1b2c3".into(), "#000000".into()],
                theme_mode: ThemeMode::Dark,
                theme_intensity: 140,
                theme_grain: -3,
                ..project.clone()
            })
            .unwrap();
        let reopened = store.projects(false).unwrap().remove(0);
        assert_eq!(reopened, updated);
        assert_eq!((reopened.theme_mode, reopened.theme_intensity, reopened.theme_grain), (ThemeMode::Dark, 100, 0));
    }
}
