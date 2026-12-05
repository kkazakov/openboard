//! JSON export and import. The file format stays `openboard` version 8 and still reads older files
//! and files written under the app's previous name. Export walks the loaded workspace; import builds
//! a whole new workspace, validates it, and only then swaps it in, so a bad file changes nothing.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::model::{
    Cycle, DEFAULT_PROJECT_ICON, Lane, Module, PROJECT_COLORS, Pin, PinKind, Priority, Project, TaskChange, TaskItem,
    TaskKind, TaskLabel, TaskStatus, normalized_key, normalized_theme_colors, required_text, suggested_key,
    validate_cycle_dates, validate_date,
};
use crate::repository::{Workspace, default_lanes, lane_folder, now_millis, slugify};

const FORMAT: &str = "openboard";
/// Version 2 added lanes, version 3 project keys, task numbers, labels, and five priorities,
/// version 4 task types, cycles, and modules, version 5 project themes, version 6 sidebar pins, version 7 task history, version 8 archived tasks.
/// Older files still import: tasks land in lanes by status and get keys and numbers on the way in,
/// and projects get the default theme.
const VERSION: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ImportMode {
    /// Deletes everything in the store, then loads the file.
    Replace,
    /// Adds items from the file and overwrites items that have the same id.
    Merge,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ImportSummary {
    pub projects: u32,
    pub tasks: u32,
}

#[derive(Serialize, Deserialize)]
struct ExportFile {
    format: String,
    version: u32,
    exported_at: i64,
    projects: Vec<Project>,
    #[serde(default)]
    lanes: Vec<Lane>,
    #[serde(default)]
    labels: Vec<TaskLabel>,
    #[serde(default)]
    cycles: Vec<Cycle>,
    #[serde(default)]
    modules: Vec<Module>,
    tasks: Vec<TaskItem>,
    #[serde(default)]
    pins: Vec<Pin>,
    #[serde(default)]
    history: Vec<TaskChange>,
}

pub(crate) fn export(
    workspace: &Workspace,
    history: impl Fn(&TaskItem) -> Vec<TaskChange>,
) -> Result<String, CoreError> {
    export_projects(workspace, None, history)
}

/// Writes the same file shape with only `project_id` in it, so it imports like any other export.
pub(crate) fn export_project(
    workspace: &Workspace,
    project_id: &str,
    history: impl Fn(&TaskItem) -> Vec<TaskChange>,
) -> Result<String, CoreError> {
    workspace.project(project_id)?;
    export_projects(workspace, Some(project_id), history)
}

fn export_projects(
    workspace: &Workspace,
    only: Option<&str>,
    history: impl Fn(&TaskItem) -> Vec<TaskChange>,
) -> Result<String, CoreError> {
    let keep = |id: &str| only.is_none_or(|only| only == id);
    let tasks: Vec<TaskItem> = workspace.tasks.iter().filter(|task| keep(&task.project_id)).cloned().collect();
    let file = ExportFile {
        format: FORMAT.into(),
        version: VERSION,
        exported_at: now_millis(),
        projects: workspace.projects.iter().filter(|project| keep(&project.id)).cloned().collect(),
        lanes: workspace.lanes.iter().filter(|lane| keep(&lane.project_id)).cloned().collect(),
        labels: workspace.labels.iter().filter(|label| keep(&label.project_id)).cloned().collect(),
        cycles: workspace.cycles.iter().filter(|cycle| keep(&cycle.project_id)).cloned().collect(),
        modules: workspace.modules.iter().filter(|module| keep(&module.project_id)).cloned().collect(),
        history: tasks.iter().flat_map(history).collect(),
        tasks,
        pins: workspace.pins.iter().filter(|pin| keep(&pin.project_id)).cloned().collect(),
    };
    serde_json::to_string_pretty(&file).map_err(|error| CoreError::Storage { message: error.to_string() })
}

pub(crate) fn import(workspace: &mut Workspace, json: &str, mode: ImportMode) -> Result<ImportSummary, CoreError> {
    let file: ExportFile = serde_json::from_str(json)
        .map_err(|error| CoreError::import(format!("This is not an OpenBoard export file ({error}).")))?;
    validate(&file)?;

    // Build into a copy. Replace keeps the old file locations so `save` can remove their files.
    let mut target = if mode == ImportMode::Replace {
        Workspace {
            folders: workspace.folders.clone(),
            project_paths: workspace.project_paths.clone(),
            task_paths: workspace.task_paths.clone(),
            task_files: workspace.task_files.clone(),
            ..Workspace::default()
        }
    } else {
        workspace.clone()
    };

    let mut lane_map: HashMap<(String, String), String> = HashMap::new();
    let mut project_keys: HashMap<String, String> = HashMap::new();
    for (index, project) in file.projects.iter().enumerate() {
        let wanted = normalized_key(&project.key).unwrap_or_else(|_| suggested_key(&project.name));
        let key = if mode == ImportMode::Replace { wanted } else { target.unique_key(&wanted, &project.id) };
        let placed = Project {
            key: key.clone(),
            icon: if file.version >= 8 {
                project.icon.trim().to_string()
            } else {
                non_empty_or(&project.icon, DEFAULT_PROJECT_ICON)
            },
            color: non_empty_or(&project.color, PROJECT_COLORS[index % PROJECT_COLORS.len()]),
            theme_colors: normalized_theme_colors(&project.theme_colors)
                .map_err(|_| CoreError::import(format!("Project '{}' has an invalid theme.", project.name)))?,
            theme_intensity: project.theme_intensity.clamp(0, 100),
            theme_grain: project.theme_grain.clamp(0, 100),
            ..project.clone()
        };
        project_keys.insert(project.id.clone(), key);
        target.project_meta.insert(
            project.id.clone(),
            crate::repository::TaskMeta { updated_at: placed.created_at, updated_by: String::new() },
        );
        if let Some(existing) = target.projects.iter_mut().find(|other| other.id == placed.id) {
            *existing = placed;
        } else {
            target.projects.push(placed);
        }
    }
    target.projects.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then_with(|| a.created_at.cmp(&b.created_at)));

    // Lanes: every project gets its imported lanes, or the four defaults. The folder is the lane
    // authority, so ids become stable slugs even when the file carries UUIDs.
    for project in &file.projects {
        let existing: Vec<Lane> = target.lanes.iter().filter(|lane| lane.project_id == project.id).cloned().collect();
        let imported: Vec<&Lane> = file.lanes.iter().filter(|lane| lane.project_id == project.id).collect();
        if imported.is_empty() {
            target.lanes.retain(|lane| lane.project_id != project.id);
            target.lanes.extend(default_lanes(&project.id));
            let defaults = default_lanes(&project.id);
            for lane in defaults {
                lane_map.insert((project.id.clone(), lane.id.clone()), lane.id);
            }
            continue;
        }
        let mut taken: HashSet<String> = existing.iter().map(|lane| lane_folder(&lane.id).to_string()).collect();
        for lane in imported {
            let name =
                if lane.status == TaskStatus::Backlog { "Backlog".to_string() } else { lane.name.trim().to_string() };
            let mut slug = slugify(&name);
            if lane.status == TaskStatus::Todo && name.eq_ignore_ascii_case("To Do") {
                slug = "to-do".into();
            } else if lane.status == TaskStatus::Doing && name.eq_ignore_ascii_case("In Progress") {
                slug = "in-progress".into();
            } else if lane.status == TaskStatus::Done && name.eq_ignore_ascii_case("Done") {
                slug = "done".into();
            }
            if lane.status == TaskStatus::Backlog {
                slug = "backlog".into();
            }
            // Match an existing lane by its id, by the same name and status, or (for the backlog) the
            // project's backlog, so a merge never creates a second lane of the same kind.
            let matched = existing
                .iter()
                .find(|other| other.id == lane.id)
                .or_else(|| {
                    existing.iter().find(|other| other.status == lane.status && other.name.eq_ignore_ascii_case(&name))
                })
                .or_else(|| {
                    if lane.status == TaskStatus::Backlog {
                        existing.iter().find(|other| other.status == TaskStatus::Backlog)
                    } else {
                        None
                    }
                })
                .map(|other| other.id.clone());
            let id = match matched {
                Some(id) => id,
                None => {
                    let mut candidate = slug.clone();
                    for suffix in 2.. {
                        if !taken.contains(&candidate) {
                            break;
                        }
                        candidate = format!("{slug}-{suffix}");
                    }
                    taken.insert(candidate.clone());
                    format!("{}/{}", project.id, candidate)
                }
            };
            lane_map.insert((project.id.clone(), lane.id.clone()), id.clone());
            let placed =
                Lane { id, project_id: project.id.clone(), name, status: lane.status, sort_order: lane.sort_order };
            if let Some(existing) =
                target.lanes.iter_mut().find(|other| other.id == placed.id && other.project_id == project.id)
            {
                *existing = placed;
            } else {
                target.lanes.push(placed);
            }
        }
        // Ensure a backlog exists even if the file forgot it.
        if !target.lanes.iter().any(|lane| lane.project_id == project.id && lane.status == TaskStatus::Backlog) {
            let mut lane = default_lanes(&project.id).remove(0);
            lane.sort_order = -1;
            target.lanes.push(lane);
        }
    }

    for label in &file.labels {
        if !project_keys.contains_key(&label.project_id) {
            return Err(CoreError::import(format!(
                "Label '{}' belongs to a project that is not in the file.",
                label.name
            )));
        }
        let placed = TaskLabel { project_id: label.project_id.clone(), ..label.clone() };
        if let Some(existing) = target.labels.iter_mut().find(|other| other.id == placed.id) {
            *existing = placed;
        } else {
            target.labels.push(placed);
        }
    }
    for cycle in &file.cycles {
        if !project_keys.contains_key(&cycle.project_id) {
            return Err(CoreError::import(format!(
                "Cycle '{}' belongs to a project that is not in the file.",
                cycle.name
            )));
        }
        if let Some(existing) = target.cycles.iter_mut().find(|other| other.id == cycle.id) {
            *existing = cycle.clone();
        } else {
            target.cycles.push(cycle.clone());
        }
    }
    for module in &file.modules {
        if !project_keys.contains_key(&module.project_id) {
            return Err(CoreError::import(format!(
                "Module '{}' belongs to a project that is not in the file.",
                module.name
            )));
        }
        if let Some(existing) = target.modules.iter_mut().find(|other| other.id == module.id) {
            *existing = module.clone();
        } else {
            target.modules.push(module.clone());
        }
    }

    // Tasks: assign visible ids from the (possibly new) key and a free number; map legacy ids for pins.
    let mut task_id_map: HashMap<String, String> = HashMap::new();
    let mut used_numbers: HashSet<(String, i64)> =
        target.tasks.iter().map(|task| (task.project_id.clone(), task.number)).collect();
    let mut sorted_tasks: Vec<&TaskItem> = file.tasks.iter().collect();
    sorted_tasks.sort_by_key(|task| (task.project_id.clone(), task.number, task.created_at));
    for task in sorted_tasks {
        let Some(key) = project_keys.get(&task.project_id) else {
            return Err(CoreError::import(format!(
                "Task '{}' belongs to a project that is not in the file or the store.",
                task.title
            )));
        };
        let lane_id = lane_map
            .get(&(task.project_id.clone(), task.lane_id.clone()))
            .cloned()
            .or_else(|| {
                let lanes: Vec<Lane> =
                    target.lanes.iter().filter(|lane| lane.project_id == task.project_id).cloned().collect();
                lanes
                    .iter()
                    .find(|lane| lane.status == task.status)
                    .or_else(|| lanes.first())
                    .map(|lane| lane.id.clone())
            })
            .ok_or_else(|| CoreError::import(format!("Task '{}' has no lane.", task.title)))?;
        let lane = target.lane(&lane_id)?.clone();
        let mut number = if task.number > 0 { task.number } else { 1 };
        while used_numbers.contains(&(task.project_id.clone(), number)) {
            number += 1;
        }
        used_numbers.insert((task.project_id.clone(), number));
        let id = format!("{key}-{number}");
        task_id_map.insert(task.id.clone(), id.clone());
        let label_ids: Vec<String> = task
            .label_ids
            .iter()
            .filter(|label_id| {
                target.labels.iter().any(|label| label.id == **label_id && label.project_id == task.project_id)
            })
            .cloned()
            .collect();
        let cycle_id = task
            .cycle_id
            .clone()
            .filter(|id| target.cycles.iter().any(|cycle| cycle.id == *id && cycle.project_id == task.project_id));
        let module_id = task
            .module_id
            .clone()
            .filter(|id| target.modules.iter().any(|module| module.id == *id && module.project_id == task.project_id));
        let placed = TaskItem {
            id: id.clone(),
            project_id: task.project_id.clone(),
            lane_id: lane.id.clone(),
            number,
            title: task.title.trim().to_string(),
            notes: task.notes.clone(),
            status: lane.status,
            priority: task.priority,
            due_date: task.due_date.clone(),
            sort_order: task.sort_order,
            created_at: task.created_at,
            completed_at: if lane.status == TaskStatus::Done { task.completed_at } else { None },
            label_ids,
            kind: task.kind,
            cycle_id,
            module_id,
            archived_at: task.archived_at,
        };
        if placed.archived_at.is_some() {
            target.archived_lanes.insert(id.clone(), lane.id.clone());
        }
        if let Some(existing) = target.tasks.iter_mut().find(|other| other.id == placed.id) {
            *existing = placed;
        } else {
            target.tasks.push(placed);
        }
        target
            .task_meta
            .insert(id, crate::repository::TaskMeta { updated_at: task.created_at, updated_by: "import".into() });
    }

    for project in &file.projects {
        let max =
            target.tasks.iter().filter(|task| task.project_id == project.id).map(|task| task.number).max().unwrap_or(0);
        let next = target.next_numbers.entry(project.id.clone()).or_insert(1);
        if *next <= max {
            *next = max + 1;
        }
    }

    // A pin whose item is missing or in another project is dropped, not an error.
    for pin in &file.pins {
        let item_id = if pin.kind == PinKind::Task {
            match task_id_map.get(&pin.item_id) {
                Some(id) => id.clone(),
                None => continue,
            }
        } else {
            pin.item_id.clone()
        };
        let project_id = match pin.kind {
            PinKind::Task => target.task(&item_id).map(|task| task.project_id.clone()),
            PinKind::Cycle => target.cycle(&item_id).map(|cycle| cycle.project_id.clone()),
            PinKind::Module => target.module(&item_id).map(|module| module.project_id.clone()),
        };
        let Ok(project_id) = project_id else { continue };
        if project_id != pin.project_id {
            continue;
        }
        if let Some(existing) =
            target.pins.iter().find(|other| other.kind == pin.kind && other.item_id == item_id && other.id != pin.id)
        {
            let existing_id = existing.id.clone();
            target.pins.retain(|other| other.id != existing_id);
        }
        let placed = Pin { item_id, ..pin.clone() };
        if let Some(existing) = target.pins.iter_mut().find(|other| other.id == placed.id) {
            *existing = placed;
        } else {
            target.pins.push(placed);
        }
    }

    target.validate()?;
    *workspace = target;
    Ok(ImportSummary { projects: file.projects.len() as u32, tasks: file.tasks.len() as u32 })
}

fn non_empty_or(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() { fallback.to_string() } else { value.to_string() }
}

fn validate(file: &ExportFile) -> Result<(), CoreError> {
    // Files exported under the app's previous name still import.
    if file.format != FORMAT && file.format != "openagile" {
        return Err(CoreError::import(format!("Unknown file format '{}'.", file.format)));
    }
    if file.version > VERSION {
        return Err(CoreError::import(format!(
            "This file was exported by a newer OpenBoard (format version {}).",
            file.version
        )));
    }
    let mut project_ids = HashSet::new();
    for project in &file.projects {
        required_text(&project.name, "Project name").map_err(as_import_error)?;
        if !project_ids.insert(project.id.as_str()) {
            return Err(CoreError::import(format!("Project id {} appears twice.", project.id)));
        }
    }
    let mut lane_ids = HashSet::new();
    for lane in &file.lanes {
        required_text(&lane.name, "Lane name").map_err(as_import_error)?;
        if !lane_ids.insert(lane.id.as_str()) {
            return Err(CoreError::import(format!("Lane id {} appears twice.", lane.id)));
        }
    }
    let mut label_ids = HashSet::new();
    for label in &file.labels {
        required_text(&label.name, "Label name").map_err(as_import_error)?;
        if !label_ids.insert(label.id.as_str()) {
            return Err(CoreError::import(format!("Label id {} appears twice.", label.id)));
        }
    }
    for cycle in &file.cycles {
        required_text(&cycle.name, "Cycle name").map_err(as_import_error)?;
        validate_cycle_dates(&cycle.start_date, &cycle.end_date).map_err(as_import_error)?;
    }
    for module in &file.modules {
        required_text(&module.name, "Module name").map_err(as_import_error)?;
    }
    let mut task_ids = HashSet::new();
    for task in &file.tasks {
        required_text(&task.title, "Task title").map_err(as_import_error)?;
        if let Some(due_date) = &task.due_date {
            validate_date(due_date).map_err(as_import_error)?;
        }
        if !task_ids.insert(task.id.as_str()) {
            return Err(CoreError::import(format!("Task id {} appears twice.", task.id)));
        }
    }
    let _ = Priority::NoPriority;
    let _ = TaskKind::Task;
    let _ = PathBuf::new();
    Ok(())
}

fn as_import_error(error: CoreError) -> CoreError {
    CoreError::import(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::model::{Priority, TaskStatus};
    use crate::store::ProjectStore;

    use super::*;

    fn store() -> Arc<ProjectStore> {
        let path = std::env::temp_dir().join(format!("openboard-transfer-{}", uuid::Uuid::new_v4())).join("repo");
        ProjectStore::create(path.to_string_lossy().into_owned(), None, None).unwrap()
    }

    fn lane(store: &ProjectStore, project_id: &str, status: TaskStatus) -> Lane {
        store.lanes(project_id.into()).unwrap().into_iter().find(|lane| lane.status == status).unwrap()
    }

    fn seeded_store() -> Arc<ProjectStore> {
        let store = store();
        let website = store.create_project("Website".into()).unwrap();
        let book = store.create_project("Book".into()).unwrap();
        let review = store.create_lane(website.id.clone(), "Review".into(), TaskStatus::Doing).unwrap();
        let task = store.create_task(review.id, "Draft homepage".into(), true).unwrap();
        let label = store.create_label(website.id.clone(), "Design".into(), "pink".into()).unwrap();
        let task = store.set_task_labels(task.id, vec![label.id]).unwrap();
        store
            .update_task(TaskItem {
                notes: "Hero and pricing".into(),
                priority: Priority::High,
                due_date: Some("2026-11-20".into()),
                ..task
            })
            .unwrap();
        let cycle = store
            .create_cycle(website.id.clone(), "Sprint 1".into(), "2026-11-16".into(), "2026-11-29".into())
            .unwrap();
        let module = store.create_module(website.id.clone(), "Launch".into(), "First release".into()).unwrap();
        let homepage = store.tasks(website.id.clone()).unwrap().remove(0);
        store.update_task(TaskItem { cycle_id: Some(cycle.id), module_id: Some(module.id), ..homepage }).unwrap();
        store.create_task(lane(&store, &book.id, TaskStatus::Done).id, "Outline".into(), true).unwrap();
        store.set_project_archived(book.id, true).unwrap();
        store
    }

    type Snapshot = (Vec<Project>, Vec<Lane>, Vec<TaskLabel>, Vec<Cycle>, Vec<Module>, Vec<TaskItem>);

    fn snapshot(store: &ProjectStore) -> Snapshot {
        let projects = store.projects(true).unwrap();
        let ids: Vec<String> = projects.iter().map(|project| project.id.clone()).collect();
        let lanes = ids.iter().flat_map(|id| store.lanes(id.clone()).unwrap()).collect();
        let labels = ids.iter().flat_map(|id| store.labels(id.clone()).unwrap()).collect();
        let cycles = ids.iter().flat_map(|id| store.cycles(id.clone()).unwrap()).collect();
        let modules = ids.iter().flat_map(|id| store.modules(id.clone()).unwrap()).collect();
        let tasks = ids.iter().flat_map(|id| store.tasks(id.clone()).unwrap()).collect();
        (projects, lanes, labels, cycles, modules, tasks)
    }

    #[test]
    fn export_then_replace_import_round_trips_everything() {
        let source = seeded_store();
        let target = store();
        target.create_project("Will be replaced".into()).unwrap();

        let summary = target.import_json(source.export_json().unwrap(), ImportMode::Replace).unwrap();

        assert_eq!(summary, ImportSummary { projects: 2, tasks: 2 });
        assert_eq!(snapshot(&target), snapshot(&source));
    }

    #[test]
    fn merge_overwrites_same_ids_and_keeps_the_rest() {
        let source = seeded_store();
        let target = store();
        let local = target.create_project("Local only".into()).unwrap();
        target.import_json(source.export_json().unwrap(), ImportMode::Merge).unwrap();

        let website = source.projects(false).unwrap().remove(0);
        source.rename_project(website.id.clone(), "Website v2".into()).unwrap();
        target.import_json(source.export_json().unwrap(), ImportMode::Merge).unwrap();

        let names: Vec<_> = target.projects(true).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names.len(), 3);
        assert!(names.contains(&local.name));
        assert!(names.contains(&"Website v2".to_string()));
        assert!(!names.contains(&"Website".to_string()));
    }

    #[test]
    fn bundled_sample_data_imports() {
        let store = store();
        let json = include_str!("../../samples/sample-data.json");
        let summary = store.import_json(json.into(), ImportMode::Replace).unwrap();
        assert_eq!(summary, ImportSummary { projects: 5, tasks: 56 });
        let keys: Vec<_> = store.projects(false).unwrap().into_iter().map(|p| p.key).collect();
        assert_eq!(keys, ["OB", "WEB", "HOME", "JP"]);
        let app = store.projects(false).unwrap().remove(0);
        let lane_names: Vec<_> = store.lanes(app.id.clone()).unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(lane_names, ["Backlog", "To Do", "In Progress", "Review", "Done"]);
        assert_eq!(store.labels(app.id.clone()).unwrap().len(), 5);
        assert_eq!(store.cycles(app.id.clone()).unwrap().len(), 3);
        assert_eq!(store.modules(app.id.clone()).unwrap().len(), 3);
        let tasks = store.tasks(app.id.clone()).unwrap();
        assert!(tasks.iter().any(|t| t.kind == crate::model::TaskKind::Bug));
        assert!(tasks.iter().filter(|t| t.cycle_id.is_some()).count() >= 5);
        let next = store.create_task(store.lanes(app.id).unwrap()[1].id.clone(), "New".into(), true).unwrap();
        assert_eq!(next.number, 23);
    }

    #[test]
    fn files_exported_under_the_previous_name_import() {
        let source = store();
        source.import_json(include_str!("../../samples/sample-data.json").into(), ImportMode::Replace).unwrap();
        let json = source.export_json().unwrap().replacen("\"openboard\"", "\"openagile\"", 1);
        assert!(json.contains("\"format\": \"openagile\""));
        let target = store();
        assert_eq!(target.import_json(json, ImportMode::Replace).unwrap().projects, 5);

        let other = source.export_json().unwrap().replacen("\"openboard\"", "\"somethingelse\"", 1);
        assert!(target.import_json(other, ImportMode::Replace).is_err());
    }

    #[test]
    fn version_one_files_import_into_lanes_by_status() {
        let json = r#"{
            "format": "openboard", "version": 1, "exported_at": 1,
            "projects": [{"id": "p1", "name": "Old", "sort_order": 1, "created_at": 1}],
            "tasks": [
                {"id": "t1", "project_id": "p1", "title": "Build", "status": "doing", "priority": "high",
                 "sort_order": 1, "created_at": 1},
                {"id": "t2", "project_id": "p1", "title": "Ship", "status": "done", "priority": "normal",
                 "sort_order": 2, "created_at": 1, "completed_at": 7}
            ]
        }"#;
        let store = store();
        store.import_json(json.into(), ImportMode::Replace).unwrap();

        let tasks = store.tasks("p1".into()).unwrap();
        let build = tasks.iter().find(|t| t.title == "Build").unwrap();
        let ship = tasks.iter().find(|t| t.title == "Ship").unwrap();
        assert_eq!(build.lane_id, lane(&store, "p1", TaskStatus::Doing).id);
        assert_eq!((ship.status, ship.completed_at), (TaskStatus::Done, Some(7)));
        assert_eq!(store.lanes("p1".into()).unwrap().len(), 4);
        assert_eq!((build.number, ship.number), (1, 2));
        assert_eq!(ship.priority, Priority::NoPriority);
        assert_eq!(store.projects(false).unwrap()[0].key, "OLD");
        let project = store.projects(false).unwrap().remove(0);
        assert!(project.theme_colors.is_empty());
        assert_eq!(
            (project.theme_mode, project.theme_intensity, project.theme_grain),
            (crate::model::ThemeMode::Auto, 50, 0)
        );
    }

    #[test]
    fn rejected_files_change_nothing() {
        let store = seeded_store();
        let before = snapshot(&store);
        let exported = store.export_json().unwrap();
        let bad_files = [
            "not json".to_string(),
            exported.replace("\"openboard\"", "\"other\""),
            exported.replace(&format!("\"version\": {VERSION}"), "\"version\": 99"),
            exported.replace("2026-11-20", "2026-11-31"),
            exported.replace("\"Review\"", "\"  \""),
        ];
        for bad in bad_files {
            let result = store.import_json(bad, ImportMode::Replace);
            assert!(matches!(result, Err(CoreError::Import { .. })), "{result:?}");
            assert_eq!(snapshot(&store), before);
        }
    }

    #[test]
    fn task_with_unknown_project_rolls_back_the_whole_import() {
        let store = seeded_store();
        let before = snapshot(&store);
        let website_id = store.projects(true).unwrap()[0].id.clone();
        let orphaned = store.export_json().unwrap().replacen(&website_id, "missing-project", 1);
        let result = store.import_json(orphaned, ImportMode::Replace);
        assert!(matches!(result, Err(CoreError::Import { .. })), "{result:?}");
        assert_eq!(snapshot(&store), before);
    }

    #[test]
    fn one_project_exports_alone_and_imports_back() {
        let source = store();
        source.import_json(include_str!("../../samples/sample-data.json").into(), ImportMode::Replace).unwrap();
        let projects = source.projects(true).unwrap();
        let chosen = &projects[1];
        let json = source.export_project_json(chosen.id.clone()).unwrap();

        let target = store();
        let summary = target.import_json(json, ImportMode::Merge).unwrap();
        let imported = target.projects(true).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!((imported[0].id.as_str(), imported[0].name.as_str()), (chosen.id.as_str(), chosen.name.as_str()));
        assert_eq!(target.tasks(chosen.id.clone()).unwrap().len(), source.tasks(chosen.id.clone()).unwrap().len());
        assert_eq!(target.lanes(chosen.id.clone()).unwrap().len(), source.lanes(chosen.id.clone()).unwrap().len());
        assert_eq!(summary.projects, 1);
        assert!(source.export_project_json("missing".into()).is_err());
    }
}
