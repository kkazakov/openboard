//! The `openboard` command and MCP server against temporary repositories and a bare `file://` remote.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use openboard_core::ProjectStore;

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

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn seed(&self) -> std::sync::Arc<ProjectStore> {
        let store =
            ProjectStore::create(self.repo().to_string_lossy().into_owned(), Some(self.url()), Some("main".into()))
                .unwrap();
        let project = store.create_project("Website".into()).unwrap();
        store.update_project(openboard_core::Project { key: "WEB".into(), ..project }).unwrap();
        store.commit_now().unwrap();
        store.push_now().unwrap();
        store
    }
}

fn run(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git").current_dir(cwd).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn log(path: &Path) -> String {
    run(path, &["log", "--all", "--format=%s"])
}

fn openboard(fixture: &Fixture, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_openboard"))
        .arg("--repo")
        .arg(fixture.repo())
        .args(args)
        .env("OPENBOARD_STATE_DIR", fixture.dir.path().join("state"))
        .output()
        .unwrap()
}

#[test]
fn cli_writes_commit_but_never_push() {
    let fixture = Fixture::new();
    let _store = fixture.seed();
    let before_remote = log(&fixture.remote);

    let added = openboard(&fixture, &["add", "WEB", "From the command", "--priority", "high"]);
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    let id = serde_json::from_slice::<serde_json::Value>(&added.stdout).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(id, "WEB-1");
    assert!(log(&fixture.repo()).contains("Add task From the command"));
    assert_eq!(log(&fixture.remote), before_remote, "the CLI does not push");

    let edited = openboard(&fixture, &["edit", &id, "--title", "Renamed"]);
    assert!(edited.status.success(), "{}", String::from_utf8_lossy(&edited.stderr));
    assert!(log(&fixture.repo()).contains("Edit WEB-1"));
    assert_eq!(log(&fixture.remote), before_remote, "edit does not push");
    let shown = openboard(&fixture, &["show", &id]);
    assert!(shown.status.success());
    let value: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(value["title"].as_str(), Some("Renamed"));

    let moved = openboard(&fixture, &["move", &id, "In Progress"]);
    assert!(moved.status.success(), "{}", String::from_utf8_lossy(&moved.stderr));
    assert!(log(&fixture.repo()).contains("Move WEB-1"));
    assert_eq!(log(&fixture.remote), before_remote, "move does not push");
    let shown = openboard(&fixture, &["show", &id]);
    assert!(shown.status.success());
    let value: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(value["status"].as_str(), Some("doing"));

    let archived = openboard(&fixture, &["archive", &id]);
    assert!(archived.status.success());
    assert!(log(&fixture.repo()).contains("Archive WEB-1"));
    assert_eq!(log(&fixture.remote), before_remote, "archive does not push");
    let listed = openboard(&fixture, &["tasks", "WEB", "--archived"]);
    assert!(listed.status.success());
    let tasks: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(tasks.as_array().unwrap().len(), 1);
}

#[test]
fn cli_errors_name_the_fix() {
    let fixture = Fixture::new();
    let missing = Command::new(env!("CARGO_BIN_EXE_openboard"))
        .args(["--repo", fixture.dir.path().join("nope").to_str().unwrap(), "projects"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("No OpenBoard repository at"), "{stderr}");
    assert!(stderr.contains("--repo"), "{stderr}");

    let _store = fixture.seed();
    let unknown = openboard(&fixture, &["tasks", "NOPE"]);
    assert!(!unknown.status.success());
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("No project 'NOPE'"), "{stderr}");
    assert!(stderr.contains("WEB (Website)"), "{stderr}");
}

#[test]
fn mcp_worker_pushes_while_running_then_shuts_down() {
    let fixture = Fixture::new();
    let _store = fixture.seed();
    let before = log(&fixture.remote);

    let mut child = Command::new(env!("CARGO_BIN_EXE_openboard"))
        .arg("--repo")
        .arg(fixture.repo())
        .args(["mcp"])
        .env("OPENBOARD_STATE_DIR", fixture.dir.path().join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-06-18"}}}}"#)
        .unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"create_task","arguments":{{"project":"WEB","title":"From MCP"}}}}}}"#
    )
    .unwrap();
    stdin.flush().unwrap();

    // Keep stdin open: the long-lived server's 10-second worker must push the debounced edit while
    // the process is still running, not only during its exit flush.
    let started = std::time::Instant::now();
    let mut pushed = false;
    while started.elapsed() < Duration::from_secs(20) {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("MCP server exited before its worker pushed: {status}");
        }
        if log(&fixture.remote).contains("Add task From MCP") {
            pushed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(pushed, "worker did not push while stdin stayed open; remote log:\n{}", log(&fixture.remote));
    assert!(child.try_wait().unwrap().is_none(), "the server is still running after the worker push");
    assert_ne!(log(&fixture.remote), before);

    drop(stdin);
    let status = child.wait_timeout(Duration::from_secs(20));
    assert!(status.is_some(), "MCP server exits when stdin closes");
    assert!(status.unwrap().success(), "MCP server shuts down cleanly");
    assert!(log(&fixture.remote).contains("Add task From MCP"));
}

trait WaitTimeout {
    fn wait_timeout(&mut self, timeout: Duration) -> Option<std::process::ExitStatus>;
}

impl WaitTimeout for std::process::Child {
    fn wait_timeout(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            if let Some(status) = self.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.kill();
        None
    }
}
