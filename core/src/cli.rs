//! The `openboard` command: read and change OpenBoard work items from a shell or an agent.
//! The app ships it as a link to its own executable, which calls [`run`] when started under that
//! name; `src/bin/openboard.rs` is the same command for `cargo run` and tests.
//!
//! It works on a git-backed repository (default `~/OpenBoard`). Every write commits locally before
//! the command exits and never pushes; the app and a long-lived MCP server run the worker that does.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::ProjectStore;
use crate::agent::{self, Command};

/// Runs one command line (the arguments after the program name) and returns its exit status.
pub fn run(mut args: Vec<String>) -> i32 {
    let repo = take_repo_option(&mut args)
        .or_else(|| std::env::var("OPENBOARD_REPO").ok().filter(|path| !path.is_empty()))
        .unwrap_or_else(default_repo);

    let command = match agent::parse_command(&args) {
        Ok(command) => command,
        Err(error) => return fail(&error.to_string()),
    };
    match command {
        Command::Help => {
            println!("{}", agent::guide());
            return 0;
        }
        Command::Refused(message) => return fail(&message),
        _ => {}
    }
    if !Path::new(&repo).join(crate::repository::MARKER).is_file() {
        return fail(&format!(
            "No OpenBoard repository at {repo}. Create or clone one in the app, or pass --repo <path> to an existing repository."
        ));
    }
    let store = match ProjectStore::open(repo.clone()) {
        Ok(store) => store,
        Err(error) => return fail(&error.to_string()),
    };
    match command {
        Command::Mcp => {
            store.start_sync();
            let status = serve_mcp(&store);
            let _ = store.shutdown();
            status
        }
        Command::Tool(tool, arguments) => {
            let result = agent::call(&store, tool, &arguments);
            if is_write(tool)
                && let Err(error) = store.commit_now()
            {
                return fail(&error.to_string());
            }
            match result {
                Ok(value) => {
                    println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
                    0
                }
                Err(error) => fail(&error.to_string()),
            }
        }
        Command::Help | Command::Refused(_) => 0,
    }
}

fn is_write(tool: &str) -> bool {
    !matches!(tool, "list_projects" | "list_tasks" | "get_task" | "search_tasks")
}

/// MCP over stdio: one JSON-RPC message per line in, one per line out.
fn serve_mcp(store: &std::sync::Arc<ProjectStore>) -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => agent::handle_mcp(store, &message),
            Err(error) => Some(serde_json::json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("Parse error: {error}") }
            })),
        };
        if let Some(answer) = answer
            && writeln!(stdout, "{answer}").and_then(|_| stdout.flush()).is_err()
        {
            break;
        }
    }
    0
}

fn take_repo_option(args: &mut Vec<String>) -> Option<String> {
    let index = args.iter().position(|arg| arg == "--repo")?;
    args.remove(index);
    (index < args.len()).then(|| args.remove(index))
}

fn default_repo() -> String {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("OpenBoard").to_string_lossy().into_owned()
}

fn fail(message: &str) -> i32 {
    eprintln!("openboard: {message}");
    1
}
