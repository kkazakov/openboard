//! The human-readable git working tree that is OpenBoard's only store.
//!
//! A repository is a folder with `.openboard.json` (`{"version": 1}`) and one folder per project.
//! Each project folder has a `project.md` whose YAML front matter carries the project, its lanes,
//! labels, modules, cycles, next task number, and pins. Tasks are Markdown files in a lane folder,
//! `<KEY>-<N>.md`, with YAML front matter and the notes as the untouched body. Archived tasks live
//! in `_archive/`. The folder a task is in is the authority for its lane (and so its status); the
//! front matter never repeats it.
//!
//! Everything is parsed into [`Workspace`], mutated by `store.rs`, validated, and written back with
//! only the files whose bytes changed. Reads and writes hold a lock on `.git/openboard.lock`, so the
//! app, the command, and an MCP server never see or write a half-applied change.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fs2::FileExt;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::model::{
    Cycle, Lane, Module, PROJECT_COLORS, Pin, PinKind, Priority, Project, TaskItem, TaskKind, TaskLabel, TaskStatus,
    ThemeMode, required_text,
};

pub const MARKER: &str = ".openboard.json";
pub const MARKER_VERSION: u32 = 1;
pub const LOCK: &str = ".git/openboard.lock";

/// `.openboard.json` as written and read.
#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    version: u32,
}

pub(crate) fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn read_marker(path: &Path) -> Result<(), CoreError> {
    let marker = path.join(MARKER);
    let text = fs::read_to_string(&marker).map_err(|error| {
        CoreError::Storage {
            message: format!(
                "{} is not an OpenBoard repository (no {}): {error}. Choose the folder created or cloned by OpenBoard, or create a new repository.",
                display(path),
                MARKER
            ),
        }
    })?;
    let parsed: Marker = serde_json::from_str(&text).map_err(|error| CoreError::Storage {
        message: format!("{} is not valid OpenBoard repository metadata: {error}", display(&marker)),
    })?;
    if parsed.version != MARKER_VERSION {
        return Err(CoreError::Storage {
            message: format!(
                "{} was written by a newer OpenBoard (repository version {}); this build reads version {}.",
                display(&marker),
                parsed.version,
                MARKER_VERSION
            ),
        });
    }
    Ok(())
}

pub fn write_marker(path: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(path).map_err(io_error(path))?;
    let marker = path.join(MARKER);
    let text = serde_json::to_string(&Marker { version: MARKER_VERSION }).expect("marker serializes");
    write_if_changed(&marker, format!("{text}\n").as_bytes())?;
    Ok(())
}

fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn io_error(path: &Path) -> impl Fn(std::io::Error) -> CoreError + '_ {
    move |error| CoreError::Storage { message: format!("Could not use {}: {error}", display(path)) }
}

fn yaml_error(path: &Path) -> impl Fn(serde_yaml::Error) -> CoreError + '_ {
    move |error| CoreError::Storage {
        message: format!(
            "{} is not valid OpenBoard front matter: {error}. Front matter is YAML between two --- lines.",
            display(path)
        ),
    }
}

/// A lowercase slug from a name: letters, digits, and single dashes.
pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !slug.is_empty() {
                slug.push('-');
            }
            dash = false;
            slug.push(ch.to_ascii_lowercase());
        } else {
            dash = true;
        }
    }
    if slug.is_empty() { "project".to_string() } else { slug }
}

fn unique_slug(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    for suffix in 2.. {
        let candidate = format!("{base}-{suffix}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!("an unused slug always exists")
}

/// The folder slug of a lane whose id is `<project id>/<slug>`.
pub(crate) fn lane_folder(id: &str) -> &str {
    id.rsplit_once('/').map(|(_, folder)| folder).unwrap_or(id)
}

pub(crate) fn lane_slug(name: &str, status: TaskStatus, taken: impl Fn(&str) -> bool) -> String {
    let base = match status {
        TaskStatus::Backlog => "backlog".to_string(),
        TaskStatus::Todo => {
            if name.eq_ignore_ascii_case("To Do") {
                "to-do".to_string()
            } else {
                slugify(name)
            }
        }
        TaskStatus::Doing => {
            if name.eq_ignore_ascii_case("In Progress") {
                "in-progress".to_string()
            } else {
                slugify(name)
            }
        }
        TaskStatus::Done => {
            if name.eq_ignore_ascii_case("Done") {
                "done".to_string()
            } else {
                slugify(name)
            }
        }
    };
    unique_slug(&base, taken)
}

// MARK: Documents

#[derive(Debug, Serialize, Deserialize)]
struct LaneDoc {
    slug: String,
    name: String,
    #[serde(rename = "type")]
    status: TaskStatus,
    order: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct LabelDoc {
    id: String,
    name: String,
    color: String,
    order: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ModuleDoc {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    order: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct CycleDoc {
    id: String,
    name: String,
    start: String,
    end: String,
    order: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PinDoc {
    kind: PinKind,
    item: String,
    order: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ProjectDoc {
    id: String,
    key: String,
    name: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    archived: bool,
    sort_order: i64,
    created_at: i64,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    theme_colors: Vec<String>,
    #[serde(default)]
    theme_mode: ThemeMode,
    #[serde(default = "default_theme_intensity")]
    theme_intensity: i64,
    #[serde(default)]
    theme_grain: i64,
    next_number: i64,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    updated_by: String,
    #[serde(default)]
    lanes: Vec<LaneDoc>,
    #[serde(default)]
    labels: Vec<LabelDoc>,
    #[serde(default)]
    modules: Vec<ModuleDoc>,
    #[serde(default)]
    cycles: Vec<CycleDoc>,
    #[serde(default)]
    pins: Vec<PinDoc>,
    #[serde(default)]
    archived_lanes: HashMap<String, String>,
}

fn default_theme_intensity() -> i64 {
    crate::model::DEFAULT_THEME_INTENSITY
}

#[derive(Debug, Serialize, Deserialize)]
struct TaskDoc {
    id: String,
    number: i64,
    title: String,
    #[serde(default)]
    priority: Priority,
    #[serde(default, rename = "type")]
    kind: TaskKind,
    /// These optional fields are written as `null` when unset. The format enumerates them, and a
    /// human editing a task should see the key rather than guess whether it exists.
    #[serde(default)]
    due: Option<String>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    module: Option<String>,
    #[serde(default)]
    cycle: Option<String>,
    order: i64,
    created: i64,
    #[serde(default)]
    completed: Option<i64>,
    #[serde(default)]
    archived_at: Option<i64>,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    updated_by: String,
}

pub(crate) fn split_document<'a>(text: &'a str, path: &Path) -> Result<(&'a str, &'a str), CoreError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest =
        text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")).ok_or_else(|| CoreError::Storage {
            message: format!(
                "{} has no OpenBoard front matter. A document starts with --- on the first line.",
                display(path)
            ),
        })?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Ok((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err(CoreError::Storage { message: format!("{} front matter is not closed with a --- line.", display(path)) })
}

fn document<T: Serialize>(front: &T, body: &str, path: &Path) -> Result<String, CoreError> {
    let yaml = serde_yaml::to_string(front).map_err(yaml_error(path))?;
    let yaml = yaml.strip_prefix("---\n").or_else(|| yaml.strip_prefix("---\r\n")).unwrap_or(&yaml);
    let mut out = String::with_capacity(yaml.len() + body.len() + 8);
    out.push_str("---\n");
    out.push_str(yaml);
    if !yaml.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(body);
    Ok(out)
}

// MARK: Workspace

#[derive(Debug, Clone, Default)]
pub(crate) struct TaskMeta {
    pub updated_at: i64,
    pub updated_by: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Workspace {
    pub projects: Vec<Project>,
    pub lanes: Vec<Lane>,
    pub labels: Vec<TaskLabel>,
    pub modules: Vec<Module>,
    pub cycles: Vec<Cycle>,
    pub tasks: Vec<TaskItem>,
    pub pins: Vec<Pin>,
    pub next_numbers: HashMap<String, i64>,
    pub folders: HashMap<String, String>,
    pub project_paths: HashMap<String, PathBuf>,
    /// The lane an archived task came from (`KEY-N` → lane slug), kept in `project.md` so the task
    /// front matter never repeats a lane.
    pub archived_lanes: HashMap<String, String>,
    pub project_meta: HashMap<String, TaskMeta>,
    pub task_meta: HashMap<String, TaskMeta>,
    /// Metadata by the file it came from, so duplicate visible ids never overwrite each other
    /// before correction.
    pub meta_by_path: HashMap<PathBuf, TaskMeta>,
    /// Where each task was read from, relative to the repository root.
    pub task_paths: HashMap<String, PathBuf>,
    /// Every task file that was read, including duplicate files that shared an id before correction.
    pub task_files: Vec<PathBuf>,
    /// Tasks whose visible id had to be renumbered after a duplicate, for one correction commit.
    pub renumbered: Vec<String>,
}

impl Workspace {
    pub(crate) fn project(&self, id: &str) -> Result<&Project, CoreError> {
        self.projects.iter().find(|project| project.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn project_mut(&mut self, id: &str) -> Result<&mut Project, CoreError> {
        self.projects.iter_mut().find(|project| project.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn lanes_of(&self, project_id: &str) -> Vec<Lane> {
        let mut lanes: Vec<Lane> = self.lanes.iter().filter(|lane| lane.project_id == project_id).cloned().collect();
        lanes.sort_by_key(|lane| lane.sort_order);
        lanes
    }

    pub(crate) fn lane(&self, id: &str) -> Result<&Lane, CoreError> {
        self.lanes.iter().find(|lane| lane.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn lane_mut(&mut self, id: &str) -> Result<&mut Lane, CoreError> {
        self.lanes.iter_mut().find(|lane| lane.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn task(&self, id: &str) -> Result<&TaskItem, CoreError> {
        self.tasks.iter().find(|task| task.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn task_mut(&mut self, id: &str) -> Result<&mut TaskItem, CoreError> {
        self.tasks.iter_mut().find(|task| task.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn label(&self, id: &str) -> Result<&TaskLabel, CoreError> {
        self.labels.iter().find(|label| label.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn module(&self, id: &str) -> Result<&Module, CoreError> {
        self.modules.iter().find(|module| module.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    pub(crate) fn cycle(&self, id: &str) -> Result<&Cycle, CoreError> {
        self.cycles.iter().find(|cycle| cycle.id == id).ok_or_else(|| CoreError::not_found(id))
    }

    /// A project's tasks in board order: lane by lane, then each lane's order.
    pub(crate) fn tasks_of(&self, project_id: &str) -> Vec<TaskItem> {
        let lanes = self.lanes_of(project_id);
        let lane_index = |lane_id: &str| lanes.iter().position(|lane| lane.id == lane_id).unwrap_or(usize::MAX);
        let mut tasks: Vec<TaskItem> =
            self.tasks.iter().filter(|task| task.project_id == project_id).cloned().collect();
        tasks.sort_by_key(|task| (lane_index(&task.lane_id), task.sort_order, task.number));
        tasks
    }

    pub(crate) fn active_tasks_of(&self, project_id: &str) -> Vec<TaskItem> {
        self.tasks_of(project_id).into_iter().filter(|task| task.archived_at.is_none()).collect()
    }

    pub(crate) fn task_ids_in_lane(&self, lane_id: &str) -> Vec<String> {
        let mut tasks: Vec<&TaskItem> =
            self.tasks.iter().filter(|task| task.lane_id == lane_id && task.archived_at.is_none()).collect();
        tasks.sort_by_key(|task| task.sort_order);
        tasks.into_iter().map(|task| task.id.clone()).collect()
    }

    pub(crate) fn first_lane_with_status(&self, project_id: &str, status: TaskStatus) -> Option<Lane> {
        self.lanes_of(project_id).into_iter().find(|lane| lane.status == status)
    }

    pub(crate) fn key_is_taken(&self, key: &str, except: &str) -> bool {
        self.projects.iter().any(|project| project.key == key && project.id != except)
    }

    pub(crate) fn unique_key(&self, base: &str, project_id: &str) -> String {
        if !self.key_is_taken(base, project_id) {
            return base.to_string();
        }
        for suffix in 2.. {
            let digits = suffix.to_string();
            let candidate = format!("{}{digits}", &base[..base.len().min(5 - digits.len())]);
            if !self.key_is_taken(&candidate, project_id) {
                return candidate;
            }
        }
        unreachable!("an unused key always exists")
    }

    pub(crate) fn next_project_order(&self) -> i64 {
        self.projects.iter().map(|project| project.sort_order + 1).max().unwrap_or(1)
    }

    pub(crate) fn set_project_order(&mut self, order: &[String]) {
        for (index, id) in order.iter().enumerate() {
            if let Ok(project) = self.project_mut(id) {
                project.sort_order = index as i64;
            }
        }
    }

    pub(crate) fn next_order(&self, project_id: &str, kind: &str) -> i64 {
        let values: Vec<i64> = match kind {
            "label" => self.labels.iter().filter(|l| l.project_id == project_id).map(|l| l.sort_order).collect(),
            "module" => self.modules.iter().filter(|m| m.project_id == project_id).map(|m| m.sort_order).collect(),
            "cycle" => self.cycles.iter().filter(|c| c.project_id == project_id).map(|c| c.sort_order).collect(),
            _ => Vec::new(),
        };
        values.into_iter().max().map(|order| order + 1).unwrap_or(1)
    }

    pub(crate) fn next_task_number(&mut self, project_id: &str) -> i64 {
        let number = self.next_numbers.entry(project_id.to_string()).or_insert(1);
        let taken = *number;
        *number += 1;
        taken
    }

    pub(crate) fn path_of(&self, task: &TaskItem) -> Option<PathBuf> {
        self.task_paths.get(&task.id).cloned()
    }

    pub(crate) fn validate(&self) -> Result<(), CoreError> {
        let mut project_ids = HashSet::new();
        let mut keys = HashSet::new();
        for project in &self.projects {
            if !project_ids.insert(project.id.as_str()) {
                return Err(CoreError::Storage {
                    message: format!("Project id {} appears in two places.", project.id),
                });
            }
            if !keys.insert(project.key.as_str()) {
                return Err(CoreError::Storage {
                    message: format!("Two projects use the key {}. Rename one in project.md.", project.key),
                });
            }
        }
        let mut lane_ids = HashSet::new();
        for lane in &self.lanes {
            if !lane_ids.insert(lane.id.as_str()) {
                return Err(CoreError::Storage { message: format!("Lane id {} appears twice.", lane.id) });
            }
            if !project_ids.contains(lane.project_id.as_str()) {
                return Err(CoreError::Storage {
                    message: format!("Lane {} belongs to a missing project.", lane.name),
                });
            }
        }
        for project in &self.projects {
            let lanes = self.lanes_of(&project.id);
            if lanes.is_empty() {
                return Err(CoreError::Storage { message: format!("Project {} has no lanes.", project.name) });
            }
            if lanes.iter().filter(|lane| lane.status == TaskStatus::Backlog).count() != 1 {
                return Err(CoreError::Storage {
                    message: format!("Project {} needs exactly one Backlog lane.", project.name),
                });
            }
            for lane in lanes {
                if lane.status == TaskStatus::Backlog && lane.name != "Backlog" {
                    return Err(CoreError::Storage {
                        message: format!("Project {}'s backlog lane must be named Backlog.", project.name),
                    });
                }
            }
        }
        let mut task_ids = HashSet::new();
        let mut numbers = HashSet::new();
        for task in &self.tasks {
            if !task_ids.insert(task.id.as_str()) {
                return Err(CoreError::Storage { message: format!("Task id {} appears twice.", task.id) });
            }
            let project = self.project(&task.project_id)?;
            if !numbers.insert((task.project_id.as_str(), task.number)) {
                return Err(CoreError::Storage {
                    message: format!("Task number {} appears twice in {}.", task.number, project.key),
                });
            }
            let lane = self.lane(&task.lane_id)?;
            if lane.project_id != task.project_id {
                return Err(CoreError::Storage {
                    message: format!("Task {} is in a lane of another project.", task.id),
                });
            }
            if task.status != lane.status {
                return Err(CoreError::Storage {
                    message: format!("Task {} status does not match its lane.", task.id),
                });
            }
            if task.id != format!("{}-{}", project.key, task.number) {
                return Err(CoreError::Storage { message: format!("Task {} has a mismatched id.", task.id) });
            }
            if task.number < 1 {
                return Err(CoreError::Storage { message: format!("Task {} needs a number of at least 1.", task.id) });
            }
            for label_id in &task.label_ids {
                if self.label(label_id).is_err() {
                    return Err(CoreError::Storage { message: format!("Task {} uses a missing label.", task.id) });
                }
                if self.label(label_id)?.project_id != task.project_id {
                    return Err(CoreError::Storage {
                        message: format!("Task {} uses a label from another project.", task.id),
                    });
                }
            }
            if let Some(module_id) = &task.module_id {
                match self.module(module_id) {
                    Ok(module) if module.project_id == task.project_id => {}
                    _ => {
                        return Err(CoreError::Storage { message: format!("Task {} uses a missing module.", task.id) });
                    }
                }
            }
            if let Some(cycle_id) = &task.cycle_id {
                match self.cycle(cycle_id) {
                    Ok(cycle) if cycle.project_id == task.project_id => {}
                    _ => {
                        return Err(CoreError::Storage { message: format!("Task {} uses a missing cycle.", task.id) });
                    }
                }
            }
        }
        for project in &self.projects {
            let max = self.tasks.iter().filter(|t| t.project_id == project.id).map(|t| t.number).max().unwrap_or(0);
            if self.next_numbers.get(&project.id).copied().unwrap_or(1) <= max {
                return Err(CoreError::Storage {
                    message: format!("Project {}'s next task number must be above {max}.", project.key),
                });
            }
        }
        let mut pin_ids = HashSet::new();
        for pin in &self.pins {
            if !pin_ids.insert(pin.id.as_str()) {
                return Err(CoreError::Storage { message: format!("Pin {} appears twice.", pin.id) });
            }
            let project_id = match pin.kind {
                PinKind::Task => self.task(&pin.item_id).map(|task| task.project_id.clone()),
                PinKind::Cycle => self.cycle(&pin.item_id).map(|cycle| cycle.project_id.clone()),
                PinKind::Module => self.module(&pin.item_id).map(|module| module.project_id.clone()),
            }
            .map_err(|_| CoreError::Storage { message: format!("Pin {} points at a missing item.", pin.id) })?;
            if project_id != pin.project_id {
                return Err(CoreError::Storage {
                    message: format!("Pin {} points at another project's item.", pin.id),
                });
            }
        }
        Ok(())
    }
}

// MARK: Repository

pub(crate) struct Repository {
    root: PathBuf,
}

impl Repository {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Takes the repository lock. Every read and write uses it, so changes from another process are
    /// never seen halfway. The file lives under `.git/`, which git ignores.
    pub(crate) fn lock(&self) -> Result<RepoLock, CoreError> {
        let path = self.root.join(LOCK);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error(parent))?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(io_error(&path))?;
        file.lock_exclusive().map_err(|error| CoreError::Storage {
            message: format!(
                "Could not lock {} ({error}). Another OpenBoard process may be stuck; close it and try again.",
                display(&path)
            ),
        })?;
        Ok(RepoLock { file })
    }

    pub(crate) fn load(&self) -> Result<Workspace, CoreError> {
        read_marker(&self.root)?;
        let mut workspace = Workspace::default();
        let entries = fs::read_dir(&self.root).map_err(io_error(&self.root))?;
        let mut folders: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_error(&self.root))?;
            if !entry.file_type().map_err(io_error(&entry.path()))?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "_site" {
                continue;
            }
            if entry.path().join("project.md").is_file() {
                folders.push(entry.path());
            }
        }
        folders.sort();
        for folder in &folders {
            load_project(&self.root, folder, &mut workspace)?;
        }
        workspace
            .projects
            .sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.created_at.cmp(&b.created_at)));
        fix_duplicate_ids(&mut workspace)?;
        order_workspace(&mut workspace);
        workspace.validate()?;
        Ok(workspace)
    }

    /// Writes the workspace, returning the repository-relative paths whose bytes changed (including
    /// moved task files). Files that did not change are left untouched.
    pub(crate) fn save(&self, workspace: &mut Workspace) -> Result<Vec<PathBuf>, CoreError> {
        let mut changed = Vec::new();
        let mut desired: HashSet<PathBuf> = HashSet::new();
        let mut taken: HashSet<String> = workspace.folders.values().cloned().collect();
        let mut folder_of: HashMap<String, String> = HashMap::new();
        for project in &workspace.projects {
            let folder = match workspace.folders.get(&project.id) {
                Some(folder) => folder.clone(),
                None => {
                    let folder = unique_slug(&slugify(&project.name), |slug| taken.contains(slug));
                    taken.insert(folder.clone());
                    folder
                }
            };
            folder_of.insert(project.id.clone(), folder.clone());
            let folder_path = self.root.join(&folder);
            fs::create_dir_all(&folder_path).map_err(io_error(&folder_path))?;
            let project_path = folder_path.join("project.md");
            let relative = PathBuf::from(&folder).join("project.md");
            desired.insert(relative.clone());
            let content = project_document(workspace, project, &project_path)?;
            if write_if_changed(&project_path, content.as_bytes())? {
                changed.push(relative);
            }
            let lanes = workspace.lanes_of(&project.id);
            for lane in &lanes {
                fs::create_dir_all(folder_path.join(lane_folder(&lane.id))).map_err(io_error(&folder_path))?;
            }
        }
        for task in &workspace.tasks {
            let project = workspace.project(&task.project_id)?;
            let folder = folder_of
                .get(&project.id)
                .cloned()
                .ok_or_else(|| CoreError::Storage { message: format!("Project {} has no folder.", project.name) })?;
            let lane_folder_name = if task.archived_at.is_some() {
                "_archive".to_string()
            } else {
                lane_folder(&task.lane_id).to_string()
            };
            let dir = self.root.join(&folder).join(&lane_folder_name);
            fs::create_dir_all(&dir).map_err(io_error(&dir))?;
            let relative = PathBuf::from(&folder).join(&lane_folder_name).join(format!("{}.md", task.id));
            desired.insert(relative.clone());
            let path = self.root.join(&relative);
            let content = task_document(workspace, task)?;
            if write_if_changed(&path, content.as_bytes())? {
                changed.push(relative.clone());
            }
            // Old paths are removed together below. Removing one here could delete a path another
            // renumbered task is about to write (two same-lane duplicates can swap file names).
            workspace.task_paths.insert(task.id.clone(), relative);
        }
        // Remove task files that are gone (deleted tasks, a deleted project, or a corrected duplicate).
        let managed: Vec<PathBuf> = std::mem::take(&mut workspace.task_files);
        for old in managed {
            if !desired.contains(&old) {
                let path = self.root.join(&old);
                if path.is_file() {
                    fs::remove_file(&path).map_err(io_error(&path))?;
                    changed.push(old);
                }
            }
        }
        // Remove project documents whose project was deleted.
        let project_paths: Vec<PathBuf> = workspace.project_paths.values().cloned().collect();
        for old in project_paths {
            if !desired.contains(&old) {
                let path = self.root.join(&old);
                if path.is_file() {
                    fs::remove_file(&path).map_err(io_error(&path))?;
                    changed.push(old);
                }
            }
        }
        workspace.task_files = workspace.task_paths.values().cloned().collect();
        workspace.folders = folder_of;
        workspace.project_paths = workspace
            .folders
            .iter()
            .map(|(id, folder)| (id.clone(), PathBuf::from(folder).join("project.md")))
            .collect();
        Ok(changed)
    }
}

pub(crate) struct RepoLock {
    file: fs::File,
}

impl Drop for RepoLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

fn order_workspace(workspace: &mut Workspace) {
    workspace.lanes.sort_by_key(|lane| lane.sort_order);
    workspace.labels.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    workspace.modules.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name)));
    workspace.cycles.sort_by(|a, b| a.start_date.cmp(&b.start_date).then_with(|| a.sort_order.cmp(&b.sort_order)));
    workspace.pins.sort_by_key(|pin| pin.sort_order);
    workspace.tasks.sort_by(|a, b| {
        a.project_id
            .cmp(&b.project_id)
            .then_with(|| a.lane_id.cmp(&b.lane_id))
            .then_with(|| a.sort_order.cmp(&b.sort_order))
            .then_with(|| a.number.cmp(&b.number))
    });
}

fn load_project(root: &Path, folder: &Path, workspace: &mut Workspace) -> Result<(), CoreError> {
    let project_path = folder.join("project.md");
    let text = fs::read_to_string(&project_path).map_err(io_error(&project_path))?;
    let (yaml, body) = split_document(&text, &project_path)?;
    let doc: ProjectDoc = serde_yaml::from_str(yaml).map_err(|error| CoreError::Storage {
        message: format!(
            "{} is not valid project front matter: {error}. Check its YAML between the --- lines.",
            display(&project_path)
        ),
    })?;
    required_text(&doc.name, "Project name")
        .map_err(|error| CoreError::Storage { message: format!("{}: {error}", display(&project_path)) })?;
    let folder_name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if workspace.folders.values().any(|existing| existing == &folder_name) {
        return Err(CoreError::Storage { message: format!("Two project folders are named {folder_name}.") });
    }
    let project = Project {
        id: doc.id.clone(),
        name: doc.name.trim().to_string(),
        notes: {
            let notes = doc.notes;
            if notes.is_empty() { body.to_string() } else { notes }
        },
        archived: doc.archived,
        sort_order: doc.sort_order,
        created_at: doc.created_at,
        key: doc.key.clone(),
        icon: doc.icon,
        color: doc.color,
        theme_colors: doc.theme_colors,
        theme_mode: doc.theme_mode,
        theme_intensity: doc.theme_intensity.clamp(0, 100),
        theme_grain: doc.theme_grain.clamp(0, 100),
    };
    if workspace.projects.iter().any(|other| other.id == project.id) {
        return Err(CoreError::Storage {
            message: format!("Project id {} appears in {} and another folder.", project.id, display(folder)),
        });
    }
    workspace.folders.insert(project.id.clone(), folder_name.clone());
    workspace.project_paths.insert(project.id.clone(), PathBuf::from(&folder_name).join("project.md"));
    workspace.next_numbers.insert(project.id.clone(), doc.next_number.max(1));
    workspace.archived_lanes.extend(doc.archived_lanes);
    workspace
        .project_meta
        .insert(project.id.clone(), TaskMeta { updated_at: doc.updated_at, updated_by: doc.updated_by });
    let mut lane_by_slug: HashMap<String, Lane> = HashMap::new();
    for lane_doc in doc.lanes {
        let lane = Lane {
            id: format!("{}/{}", project.id, lane_doc.slug),
            project_id: project.id.clone(),
            name: lane_doc.name,
            status: lane_doc.status,
            sort_order: lane_doc.order,
        };
        lane_by_slug.insert(lane.id.clone(), lane.clone());
        workspace.lanes.push(lane);
    }
    for label in doc.labels {
        workspace.labels.push(TaskLabel {
            id: label.id,
            project_id: project.id.clone(),
            name: label.name,
            color: label.color,
            sort_order: label.order,
        });
    }
    for module in doc.modules {
        workspace.modules.push(Module {
            id: module.id,
            project_id: project.id.clone(),
            name: module.name,
            description: module.description,
            sort_order: module.order,
        });
    }
    for cycle in doc.cycles {
        workspace.cycles.push(Cycle {
            id: cycle.id,
            project_id: project.id.clone(),
            name: cycle.name,
            start_date: cycle.start,
            end_date: cycle.end,
            sort_order: cycle.order,
        });
    }
    for pin in doc.pins {
        workspace.pins.push(Pin {
            id: new_id(),
            project_id: project.id.clone(),
            kind: pin.kind,
            item_id: pin.item,
            sort_order: pin.order,
        });
    }
    let labels_by_name: HashMap<String, TaskLabel> = workspace
        .labels
        .iter()
        .filter(|label| label.project_id == project.id)
        .map(|label| (label.name.to_lowercase(), label.clone()))
        .collect();
    let modules_by_name: HashMap<String, Module> = workspace
        .modules
        .iter()
        .filter(|module| module.project_id == project.id)
        .map(|module| (module.name.to_lowercase(), module.clone()))
        .collect();
    let cycles_by_name: HashMap<String, Cycle> = workspace
        .cycles
        .iter()
        .filter(|cycle| cycle.project_id == project.id)
        .map(|cycle| (cycle.name.to_lowercase(), cycle.clone()))
        .collect();

    // Tasks live in lane folders and _archive/.
    let mut lanes_in_project: Vec<Lane> = lane_by_slug.values().cloned().collect();
    lanes_in_project.sort_by_key(|lane| lane.sort_order);
    for lane in &lanes_in_project {
        load_lane(root, folder, lane, workspace, &project, &labels_by_name, &modules_by_name, &cycles_by_name)?;
    }
    let archive = folder.join("_archive");
    if archive.is_dir() {
        load_archive(root, &archive, workspace, &project, &labels_by_name, &modules_by_name, &cycles_by_name)?;
    }
    workspace.projects.push(project.clone());
    if let Some(meta) = workspace.project_meta.get(&project.id)
        && meta.updated_at == 0
    {
        workspace.project_meta.insert(
            project.id.clone(),
            TaskMeta { updated_at: project.created_at, updated_by: meta.updated_by.clone() },
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn load_lane(
    root: &Path,
    folder: &Path,
    lane: &Lane,
    workspace: &mut Workspace,
    project: &Project,
    labels: &HashMap<String, TaskLabel>,
    modules: &HashMap<String, Module>,
    cycles: &HashMap<String, Cycle>,
) -> Result<(), CoreError> {
    let dir = folder.join(lane_folder(&lane.id));
    if !dir.is_dir() {
        return Ok(());
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(&dir).map_err(io_error(&dir))? {
        let entry = entry.map_err(io_error(&dir))?;
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "md") {
            files.push(path);
        }
    }
    files.sort();
    for path in files {
        let archived = false;
        if let Some(task) = load_task(root, &path, project, lane, archived, labels, modules, cycles, workspace)? {
            workspace.tasks.push(task);
        }
    }
    Ok(())
}

fn load_archive(
    root: &Path,
    archive: &Path,
    workspace: &mut Workspace,
    project: &Project,
    labels: &HashMap<String, TaskLabel>,
    modules: &HashMap<String, Module>,
    cycles: &HashMap<String, Cycle>,
) -> Result<(), CoreError> {
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(archive).map_err(io_error(archive))? {
        let entry = entry.map_err(io_error(archive))?;
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "md") {
            files.push(path);
        }
    }
    files.sort();
    for path in files {
        // The lane an archived task came from is kept in project.md's `archived_lanes`, so the task
        // front matter never repeats a lane. A file added outside the app falls back to the backlog.
        let number = fs::read_to_string(&path)
            .ok()
            .and_then(|text| {
                let (yaml, _) = split_document(&text, &path).ok()?;
                serde_yaml::from_str::<TaskDoc>(yaml).ok()
            })
            .map(|doc| doc.number);
        let archived_id = number.map(|number| format!("{}-{number}", project.key));
        let lane = archived_id
            .as_ref()
            .and_then(|id| workspace.archived_lanes.get(id))
            .and_then(|slug| workspace.lanes.iter().find(|lane| lane.id == *slug && lane.project_id == project.id))
            .cloned()
            .or_else(|| project_default_lane(workspace, &project.id));
        let Some(lane) = lane else { continue };
        if let Some(task) = load_task(root, &path, project, &lane, true, labels, modules, cycles, workspace)? {
            workspace.tasks.push(task);
        }
    }
    Ok(())
}

fn project_default_lane(workspace: &Workspace, project_id: &str) -> Option<Lane> {
    workspace.lanes_of(project_id).into_iter().next()
}

#[allow(clippy::too_many_arguments)]
fn load_task(
    _root: &Path,
    path: &Path,
    project: &Project,
    lane: &Lane,
    archived: bool,
    labels: &HashMap<String, TaskLabel>,
    modules: &HashMap<String, Module>,
    cycles: &HashMap<String, Cycle>,
    workspace: &mut Workspace,
) -> Result<Option<TaskItem>, CoreError> {
    let text = fs::read_to_string(path).map_err(io_error(path))?;
    let (yaml, body) = split_document(&text, path)?;
    let doc: TaskDoc = serde_yaml::from_str(yaml).map_err(|error| CoreError::Storage {
        message: format!(
            "{} is not valid task front matter: {error}. Check its YAML between the --- lines.",
            display(path)
        ),
    })?;
    required_text(&doc.title, "Task title")
        .map_err(|error| CoreError::Storage { message: format!("{}: {error}", display(path)) })?;
    let number = doc.number.max(1);
    let id = format!("{}-{number}", project.key);
    let label_ids: Vec<String> = {
        let mut ids: Vec<String> = doc
            .labels
            .iter()
            .filter_map(|name| labels.get(&name.to_lowercase()).map(|label| label.id.clone()))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    };
    let module_id = doc.module.as_ref().and_then(|name| modules.get(&name.to_lowercase()).map(|m| m.id.clone()));
    let cycle_id = doc.cycle.as_ref().and_then(|name| cycles.get(&name.to_lowercase()).map(|c| c.id.clone()));
    let archived_at = if archived { Some(doc.archived_at.unwrap_or(doc.created)) } else { doc.archived_at };
    let task = TaskItem {
        id: id.clone(),
        project_id: project.id.clone(),
        lane_id: lane.id.clone(),
        number,
        title: doc.title.trim().to_string(),
        notes: body.to_string(),
        status: lane.status,
        priority: doc.priority,
        due_date: doc.due,
        sort_order: doc.order,
        created_at: doc.created,
        completed_at: doc.completed,
        label_ids,
        kind: doc.kind,
        cycle_id,
        module_id,
        archived_at,
    };
    let relative = path.strip_prefix(_root).unwrap_or(path).to_path_buf();
    workspace
        .meta_by_path
        .insert(relative.clone(), TaskMeta { updated_at: doc.updated_at, updated_by: doc.updated_by });
    workspace.task_files.push(relative);
    Ok(Some(task))
}

fn project_document(workspace: &Workspace, project: &Project, path: &Path) -> Result<String, CoreError> {
    let lanes = workspace.lanes_of(&project.id);
    let labels: Vec<&TaskLabel> = workspace.labels.iter().filter(|l| l.project_id == project.id).collect();
    let modules: Vec<&Module> = workspace.modules.iter().filter(|m| m.project_id == project.id).collect();
    let cycles: Vec<&Cycle> = workspace.cycles.iter().filter(|c| c.project_id == project.id).collect();
    let pins: Vec<&Pin> = workspace.pins.iter().filter(|p| p.project_id == project.id).collect();
    let meta = workspace.project_meta.get(&project.id).cloned().unwrap_or_default();
    let doc = ProjectDoc {
        id: project.id.clone(),
        key: project.key.clone(),
        name: project.name.clone(),
        notes: project.notes.clone(),
        archived: project.archived,
        sort_order: project.sort_order,
        created_at: project.created_at,
        icon: project.icon.clone(),
        color: project.color.clone(),
        theme_colors: project.theme_colors.clone(),
        theme_mode: project.theme_mode,
        theme_intensity: project.theme_intensity,
        theme_grain: project.theme_grain,
        next_number: workspace.next_numbers.get(&project.id).copied().unwrap_or(1),
        updated_at: meta.updated_at,
        updated_by: meta.updated_by,
        lanes: lanes
            .into_iter()
            .map(|lane| LaneDoc {
                slug: lane_folder(&lane.id).to_string(),
                name: lane.name,
                status: lane.status,
                order: lane.sort_order,
            })
            .collect(),
        labels: labels
            .into_iter()
            .map(|label| LabelDoc {
                id: label.id.clone(),
                name: label.name.clone(),
                color: label.color.clone(),
                order: label.sort_order,
            })
            .collect(),
        modules: modules
            .into_iter()
            .map(|module| ModuleDoc {
                id: module.id.clone(),
                name: module.name.clone(),
                description: module.description.clone(),
                order: module.sort_order,
            })
            .collect(),
        cycles: cycles
            .into_iter()
            .map(|cycle| CycleDoc {
                id: cycle.id.clone(),
                name: cycle.name.clone(),
                start: cycle.start_date.clone(),
                end: cycle.end_date.clone(),
                order: cycle.sort_order,
            })
            .collect(),
        pins: pins
            .into_iter()
            .map(|pin| PinDoc { kind: pin.kind, item: pin.item_id.clone(), order: pin.sort_order })
            .collect(),
        archived_lanes: workspace
            .archived_lanes
            .iter()
            .filter(|(id, _)| workspace.tasks.iter().any(|task| task.id == **id && task.project_id == project.id))
            .map(|(id, lane)| (id.clone(), lane.clone()))
            .collect(),
    };
    // Notes are front matter here (a project's notes are part of its record), so the body stays empty.
    document(&doc, "", path)
}

fn task_document(workspace: &Workspace, task: &TaskItem) -> Result<String, CoreError> {
    let labels: Vec<&TaskLabel> = task.label_ids.iter().filter_map(|id| workspace.label(id).ok()).collect();
    let module = task.module_id.as_deref().and_then(|id| workspace.module(id).ok()).map(|m| m.name.clone());
    let cycle = task.cycle_id.as_deref().and_then(|id| workspace.cycle(id).ok()).map(|c| c.name.clone());
    let meta = workspace.task_meta.get(&task.id).cloned().unwrap_or_default();
    let doc = TaskDoc {
        id: task.id.clone(),
        number: task.number,
        title: task.title.clone(),
        priority: task.priority,
        kind: task.kind,
        due: task.due_date.clone(),
        labels: labels.into_iter().map(|label| label.name.clone()).collect(),
        module,
        cycle,
        order: task.sort_order,
        created: task.created_at,
        completed: task.completed_at,
        archived_at: task.archived_at,
        updated_at: meta.updated_at,
        updated_by: meta.updated_by,
    };
    let path = Path::new(&task.id);
    document(&doc, &task.notes, path)
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, CoreError> {
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error(parent))?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&temp).map_err(io_error(&temp))?;
        file.write_all(bytes).map_err(io_error(&temp))?;
        file.sync_all().map_err(io_error(&temp))?;
    }
    fs::rename(&temp, path).map_err(io_error(path))?;
    Ok(true)
}

/// Keeps each project's next number above every number in use. Called after loading, so an external
/// edit or an import can never make a new task reuse an id.
fn normalize_next_numbers(workspace: &mut Workspace) {
    for project in &workspace.projects {
        let max = workspace.tasks.iter().filter(|t| t.project_id == project.id).map(|t| t.number).max().unwrap_or(0);
        let next = workspace.next_numbers.entry(project.id.clone()).or_insert(1);
        if *next <= max {
            *next = max + 1;
        }
    }
}

/// If two task files in a project carry the same number (after a pull, say), the later-created one
/// gets a fresh number from the project's counter. Detection and renumbering use the loaded file
/// identity, never the shared visible id: each task keeps its own path and `updated_at`/`updated_by`.
/// Pins keep pointing at the earlier (kept) task.
fn fix_duplicate_ids(workspace: &mut Workspace) -> Result<(), CoreError> {
    normalize_next_numbers(workspace);
    if workspace.tasks.len() != workspace.task_files.len() {
        return Err(CoreError::Storage {
            message: "Task documents and files did not load in step; refusing to renumber.".into(),
        });
    }
    let mut indices: Vec<usize> = (0..workspace.tasks.len()).collect();
    indices.sort_by(|&a, &b| {
        workspace.tasks[a]
            .created_at
            .cmp(&workspace.tasks[b].created_at)
            .then_with(|| workspace.task_files[a].cmp(&workspace.task_files[b]))
    });
    let mut seen: HashSet<(String, i64)> = HashSet::new();
    let mut renames: Vec<usize> = Vec::new();
    for index in indices {
        let task = &workspace.tasks[index];
        if !seen.insert((task.project_id.clone(), task.number)) {
            renames.push(index);
        }
    }
    for index in renames {
        let project_id = workspace.tasks[index].project_id.clone();
        let project = workspace.project(&project_id)?.clone();
        let old_id = workspace.tasks[index].id.clone();
        let path = workspace.task_files[index].clone();
        let number = workspace.next_task_number(&project_id);
        let new_id = format!("{}-{number}", project.key);
        workspace.tasks[index].number = number;
        workspace.tasks[index].id = new_id.clone();
        if path.components().any(|part| part.as_os_str() == "_archive")
            && let Some(lane) = workspace.archived_lanes.remove(&old_id)
        {
            workspace.archived_lanes.insert(new_id.clone(), lane);
        }
        workspace.renumbered.push(new_id);
    }
    // Rebuild the id-keyed indexes from each file's own identity. Duplicate ids have been split
    // by now; the maps no longer depend on load order.
    workspace.task_meta.clear();
    workspace.task_paths.clear();
    for (index, task) in workspace.tasks.iter().enumerate() {
        let path = workspace.task_files[index].clone();
        let meta = workspace
            .meta_by_path
            .get(&path)
            .cloned()
            .unwrap_or(TaskMeta { updated_at: task.created_at, updated_by: String::new() });
        workspace.task_meta.insert(task.id.clone(), meta);
        workspace.task_paths.insert(task.id.clone(), path);
    }
    Ok(())
}

/// A default workspace used by tests and a brand-new project.
pub(crate) fn default_lanes(project_id: &str) -> Vec<Lane> {
    crate::model::default_lane_specs()
        .into_iter()
        .enumerate()
        .map(|(order, (slug, name, status))| Lane {
            id: format!("{project_id}/{slug}"),
            project_id: project_id.to_string(),
            name: name.to_string(),
            status,
            sort_order: order as i64,
        })
        .collect()
}

pub(crate) fn project_color(index: usize) -> String {
    PROJECT_COLORS[index % PROJECT_COLORS.len()].to_string()
}

// MARK: History and conflict helpers

/// The fields a task's History compares, parsed from a task document without touching the disk.
#[derive(Debug, Clone, Default)]
pub(crate) struct TaskSnapshot {
    pub title: String,
    pub notes: String,
    pub priority: String,
    pub kind: String,
    pub due: String,
    pub labels: Vec<String>,
    pub module: String,
    pub cycle: String,
}

pub(crate) fn task_snapshot(text: &str, path: &Path) -> Result<TaskSnapshot, CoreError> {
    let (yaml, body) = split_document(text, path)?;
    let doc: TaskDoc = serde_yaml::from_str(yaml).map_err(yaml_error(path))?;
    Ok(TaskSnapshot {
        title: doc.title,
        notes: body.to_string(),
        priority: doc.priority.display().to_string(),
        kind: doc.kind.display().to_string(),
        due: doc.due.unwrap_or_default(),
        labels: doc.labels,
        module: doc.module.unwrap_or_default(),
        cycle: doc.cycle.unwrap_or_default(),
    })
}

/// Lane slug → name from a project document, for naming a status change at its commit.
pub(crate) fn lane_names(text: &str, path: &Path) -> Result<HashMap<String, String>, CoreError> {
    let (yaml, _) = split_document(text, path)?;
    let doc: ProjectDoc = serde_yaml::from_str(yaml).map_err(yaml_error(path))?;
    Ok(doc.lanes.into_iter().map(|lane| (lane.slug, lane.name)).collect())
}

/// Resolves a rebase conflict using the frozen rule: per-field, one-side-only changes win; a field
/// both sides changed goes to the newer `updated_at` (ties to `updated_by`); the notes body follows
/// the same rule; a delete against an edit resurrects the edited file.
///
/// Returns the merged text (or `None` for a deletion) and the losing side's original text, which the
/// caller copies to the state directory.
pub(crate) fn merge_document(
    path: &Path,
    base: Option<&str>,
    local: Option<&str>,
    remote: Option<&str>,
) -> Result<(Option<String>, Option<String>), CoreError> {
    match (local, remote) {
        (None, None) => Ok((None, None)),
        (None, Some(remote)) => {
            if base.is_some_and(|base| base == remote) {
                Ok((None, None))
            } else {
                Ok((Some(remote.to_string()), None))
            }
        }
        (Some(local), None) => {
            if base.is_some_and(|base| base == local) {
                Ok((None, Some(local.to_string())))
            } else {
                Ok((Some(local.to_string()), None))
            }
        }
        (Some(local), Some(remote)) => {
            if path.file_name().is_some_and(|name| name == "project.md") {
                merge_project_document(path, base, local, remote)
            } else {
                merge_task_document(path, base, local, remote)
            }
        }
    }
}

fn yaml_mapping(text: &str, path: &Path) -> Result<(serde_yaml::Mapping, String), CoreError> {
    let (yaml, body) = split_document(text, path)?;
    let mapping: serde_yaml::Mapping = serde_yaml::from_str(yaml).map_err(yaml_error(path))?;
    Ok((mapping, body.to_string()))
}

fn mapping_value<'a>(mapping: &'a serde_yaml::Mapping, key: &str) -> Option<&'a serde_yaml::Value> {
    mapping.get(serde_yaml::Value::String(key.to_string()))
}

fn updated_at(mapping: &serde_yaml::Mapping) -> i64 {
    mapping_value(mapping, "updated_at").and_then(|value| value.as_i64()).unwrap_or_default()
}

fn updated_by(mapping: &serde_yaml::Mapping) -> String {
    mapping_value(mapping, "updated_by").and_then(|value| value.as_str()).unwrap_or("").to_string()
}

fn local_wins(local: &serde_yaml::Mapping, remote: &serde_yaml::Mapping) -> bool {
    let (local_at, remote_at) = (updated_at(local), updated_at(remote));
    local_at > remote_at || (local_at == remote_at && updated_by(local) >= updated_by(remote))
}

fn merge_mappings(
    base: Option<&serde_yaml::Mapping>,
    local: &serde_yaml::Mapping,
    remote: &serde_yaml::Mapping,
    local_wins: bool,
) -> serde_yaml::Mapping {
    let mut keys: Vec<serde_yaml::Value> = Vec::new();
    for mapping in [Some(local), Some(remote), base].into_iter().flatten() {
        for key in mapping.keys() {
            if !keys.contains(key) {
                keys.push(key.clone());
            }
        }
    }
    let mut merged = serde_yaml::Mapping::new();
    for key in keys {
        let l = local.get(&key);
        let r = remote.get(&key);
        let b = base.and_then(|base| base.get(&key));
        let local_changed = l != b;
        let remote_changed = r != b;
        let value = match (local_changed, remote_changed) {
            (true, false) => l.cloned(),
            (false, true) => r.cloned(),
            (true, true) => {
                if local_wins {
                    l.cloned()
                } else {
                    r.cloned()
                }
            }
            (false, false) => b.cloned(),
        };
        if let Some(value) = value {
            merged.insert(key, value);
        }
    }
    merged
}

fn merge_task_document(
    path: &Path,
    base: Option<&str>,
    local: &str,
    remote: &str,
) -> Result<(Option<String>, Option<String>), CoreError> {
    let (local_map, local_body) = yaml_mapping(local, path)?;
    let (remote_map, remote_body) = yaml_mapping(remote, path)?;
    let base = match base {
        Some(base) => Some(yaml_mapping(base, path)?),
        None => None,
    };
    let local_wins = local_wins(&local_map, &remote_map);
    let merged = merge_mappings(base.as_ref().map(|(map, _)| map), &local_map, &remote_map, local_wins);
    let body = {
        let base_body = base.as_ref().map(|(_, body)| body.as_str());
        match base_body {
            Some(base_body) if local_body == base_body => remote_body,
            Some(base_body) if remote_body == base_body => local_body,
            _ => {
                if local_wins {
                    local_body
                } else {
                    remote_body
                }
            }
        }
    };
    let text = document(&merged, &body, path)?;
    let discarded = if local_wins { remote.to_string() } else { local.to_string() };
    Ok((Some(text), Some(discarded)))
}

fn merge_project_document(
    path: &Path,
    base: Option<&str>,
    local: &str,
    remote: &str,
) -> Result<(Option<String>, Option<String>), CoreError> {
    let (local_map, _) = yaml_mapping(local, path)?;
    let (remote_map, _) = yaml_mapping(remote, path)?;
    let base = match base {
        Some(base) => Some(yaml_mapping(base, path)?),
        None => None,
    };
    let local_wins = local_wins(&local_map, &remote_map);
    let merged = merge_mappings(base.as_ref().map(|(map, _)| map), &local_map, &remote_map, local_wins);
    let text = document(&merged, "", path)?;
    let discarded = if local_wins { remote.to_string() } else { local.to_string() };
    Ok((Some(text), Some(discarded)))
}
