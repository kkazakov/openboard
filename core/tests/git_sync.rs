//! Real git integration: temporary repositories, a bare `file://` remote, and system git only.
//! These tests never touch a real store or a real remote.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use openboard_core::{ProjectStore, TaskItem, TaskStatus};

struct Fixture {
    dir: tempfile::TempDir,
    remote: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let remote = dir.path().join("origin.git");
        run(dir.path(), &["init", "--bare", "-q", remote.to_str().unwrap()]);
        Self { dir, remote }
    }

    fn url(&self) -> String {
        format!("file://{}", self.remote.display())
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn create(&self, name: &str) -> Arc<ProjectStore> {
        ProjectStore::create(self.path(name).to_string_lossy().into_owned(), Some(self.url()), Some("main".into()))
            .unwrap()
    }

    fn clone(&self, name: &str) -> Arc<ProjectStore> {
        ProjectStore::clone(self.path(name).to_string_lossy().into_owned(), self.url(), Some("main".into())).unwrap()
    }
}

fn run(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git").current_dir(cwd).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn log(path: impl AsRef<Path>) -> String {
    run(path.as_ref(), &["log", "--all", "--format=%s"])
}

fn lane(store: &ProjectStore, project_id: &str, status: TaskStatus) -> String {
    store.lanes(project_id.into()).unwrap().into_iter().find(|lane| lane.status == status).unwrap().id
}

fn seed(store: &ProjectStore, title: &str) -> (String, TaskItem) {
    let project = store.create_project("Website".into()).unwrap();
    store.update_project(openboard_core::Project { key: "WEB".into(), ..project.clone() }).unwrap();
    let task = store.create_task(lane(store, &project.id, TaskStatus::Todo), title.into(), true).unwrap();
    store.commit_now().unwrap();
    (project.id, task)
}

#[test]
fn two_clients_merge_by_field_and_keep_the_discarded_side() {
    let fixture = Fixture::new();
    let state = fixture.dir.path().join("state");
    // SAFETY: this integration test runs in its own process; the variable only scopes conflict
    // copies for these temporary repositories.
    unsafe { std::env::set_var("OPENBOARD_STATE_DIR", &state) };

    let a = fixture.create("a");
    let (project_id, task) = seed(&a, "Original");
    a.push_now().unwrap();

    let b = fixture.clone("b");
    // Both sides change the same title; b's edit is newer, so it wins.
    a.update_task(TaskItem { title: "From A".into(), ..task.clone() }).unwrap();
    a.commit_now().unwrap();
    a.push_now().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    b.update_task(TaskItem { title: "From B".into(), ..task.clone() }).unwrap();
    b.commit_now().unwrap();
    b.sync_now().unwrap();

    let merged = b.tasks(project_id.clone()).unwrap().remove(0);
    assert_eq!(merged.title, "From B");
    let discarded = std::fs::read_dir(state.join("conflicts")).ok().map(|entries| entries.count()).unwrap_or(0);
    assert!(discarded > 0, "the losing document is copied to the state directory");
    assert!(state.join("conflicts.log").is_file());
    b.push_now().unwrap();
    assert!(log(&fixture.remote).contains("Edit"));
    a.sync_now().unwrap();

    // A field only A changed survives b's pull. Use A's fresh copy, not the stale one.
    let fresh = a.tasks(project_id.clone()).unwrap().remove(0);
    a.update_task(TaskItem { priority: openboard_core::Priority::High, ..fresh }).unwrap();
    a.commit_now().unwrap();
    a.push_now().unwrap();
    b.sync_now().unwrap();
    let merged = b.tasks(project_id).unwrap().remove(0);
    assert_eq!(merged.title, "From B");
    assert_eq!(merged.priority, openboard_core::Priority::High);
}

#[test]
fn a_delete_against_an_edit_resurrects_the_edited_file() {
    let fixture = Fixture::new();
    let a = fixture.create("a");
    let (project_id, task) = seed(&a, "Keep me");
    a.push_now().unwrap();
    let b = fixture.clone("b");

    a.delete_task(task.id.clone()).unwrap();
    a.commit_now().unwrap();
    a.push_now().unwrap();
    b.update_task(TaskItem { title: "Edited after delete".into(), ..task }).unwrap();
    b.commit_now().unwrap();
    b.sync_now().unwrap();

    let tasks = b.tasks(project_id).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Edited after delete");
}

#[test]
fn a_pull_that_leaves_two_task_files_with_one_id_renumbers_one_in_one_commit() {
    let fixture = Fixture::new();
    let a = fixture.create("a");
    let (project_id, _task) = seed(&a, "First");
    a.push_now().unwrap();
    let b = fixture.clone("b");

    // The same next number in different lanes: two files, same visible id after the pull.
    a.create_task(lane(&a, &project_id, TaskStatus::Todo), "From A".into(), false).unwrap();
    a.commit_now().unwrap();
    a.push_now().unwrap();
    b.create_task(lane(&b, &project_id, TaskStatus::Doing), "From B".into(), false).unwrap();
    b.commit_now().unwrap();
    b.sync_now().unwrap();

    let tasks = b.tasks(project_id).unwrap();
    let numbers: Vec<i64> = tasks.iter().map(|task| task.number).collect();
    assert_eq!(numbers.len(), 3, "{tasks:?}");
    let unique: std::collections::HashSet<i64> = numbers.iter().copied().collect();
    assert_eq!(unique.len(), 3, "duplicate ids were renumbered: {numbers:?}");
    assert!(
        log(&fixture.remote).contains("Fix duplicate task ids")
            || log(b.repo_path()).contains("Fix duplicate task ids")
    );
}

#[test]
fn offline_commits_survive_and_push_when_the_remote_returns() {
    let fixture = Fixture::new();
    let a = fixture.create("a");
    let (project_id, task) = seed(&a, "Offline work");
    a.push_now().unwrap();

    a.configure_sync(Some("file:///nonexistent/openboard.git".into()), Some("main".into()), 1);
    a.update_task(TaskItem { title: "Committed offline".into(), ..task }).unwrap();
    a.commit_now().unwrap();
    assert!(a.sync_now().is_err(), "offline fetch reports a failure");
    assert_eq!(a.sync_status().state, openboard_core::SyncState::Offline);
    assert_eq!(a.tasks(project_id.clone()).unwrap()[0].title, "Committed offline");
    assert!(log(a.repo_path()).contains("Edit"));

    a.configure_sync(Some(fixture.url()), Some("main".into()), 1);
    a.sync_now().unwrap();
    assert!(log(&fixture.remote).contains("Edit WEB-1"));
}

#[test]
fn the_worker_commits_within_the_debounce_and_pushes_on_shutdown() {
    let fixture = Fixture::new();
    let a = fixture.create("a");
    let (_project_id, task) = seed(&a, "Worker");
    a.push_now().unwrap();
    a.configure_sync(Some(fixture.url()), Some("main".into()), 1);
    a.start_sync();
    a.update_task(TaskItem { title: "Made by the worker".into(), ..task }).unwrap();
    std::thread::sleep(Duration::from_millis(3200));
    let local = log(a.repo_path());
    assert!(local.contains("Edit WEB-1"), "{local}");
    a.shutdown().unwrap();
    assert!(log(&fixture.remote).contains("Edit WEB-1"), "shutdown pushes");
}

#[test]
fn external_writes_bump_data_version_but_our_own_do_not() {
    let fixture = Fixture::new();
    let a = fixture.create("a");
    let (project_id, task) = seed(&a, "Version");
    a.push_now().unwrap();
    let before = a.data_version().unwrap();
    a.update_task(TaskItem { title: "Ours".into(), ..task }).unwrap();
    assert_eq!(a.data_version().unwrap(), before, "our own write is already observed");
    let b = fixture.clone("b");
    b.update_task(TaskItem { title: "Theirs".into(), ..b.tasks(project_id).unwrap().remove(0) }).unwrap();
    b.commit_now().unwrap();
    b.push_now().unwrap();
    a.sync_now().unwrap();
    assert!(a.data_version().unwrap() > before, "a pull is an external change to reload");
}
