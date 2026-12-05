//! Git through the system `git` executable. OpenBoard never links a git library, so it uses the
//! user's own credential helper, SSH agent, proxy, and hooks. Nothing here force-pushes, resets,
//! cleans, or rewrites history.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::error::CoreError;

pub(crate) const FALLBACK_NAME: &str = "OpenBoard";
pub(crate) const FALLBACK_EMAIL: &str = "openboard@localhost";

#[derive(Clone)]
pub(crate) struct Git {
    root: PathBuf,
}

impl Git {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command.current_dir(&self.root);
        // A GUI or an MCP server must not wait for a terminal prompt; a missing credential becomes an
        // actionable error instead.
        command.env("GIT_TERMINAL_PROMPT", "0");
        command.env("GIT_EDITOR", "true");
        command.env("GIT_SEQUENCE_EDITOR", "true");
        command
    }

    pub(crate) fn run(&self, args: &[&str]) -> Result<Output, CoreError> {
        let output = self.command().args(args).stdin(Stdio::null()).output().map_err(|error| {
            CoreError::Storage {
                message: format!(
                    "Could not run git in {}: {error}. Install git (it ships with macOS and most Linux systems) and try again.",
                    self.root.display()
                ),
            }
        })?;
        Ok(output)
    }

    fn check(&self, args: &[&str]) -> Result<String, CoreError> {
        let output = self.run(args)?;
        if !output.status.success() {
            return Err(self.failure(args, &output));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    fn failure(&self, args: &[&str], output: &Output) -> CoreError {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
        CoreError::Storage {
            message: format!(
                "git {} failed in {}: {detail}. Fix the issue named above, then press Retry.",
                args.join(" "),
                self.root.display()
            ),
        }
    }

    pub(crate) fn is_repo(&self) -> bool {
        self.root.join(".git").exists()
    }

    pub(crate) fn init(&self, branch: &str) -> Result<(), CoreError> {
        self.check(&["init", "-q", "-b", branch])?;
        self.ensure_identity()
    }

    pub(crate) fn clone(url: &str, path: &Path, branch: Option<&str>) -> Result<Git, CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| CoreError::Storage {
                message: format!("Could not create {}: {error}", parent.display()),
            })?;
        }
        let output = Command::new("git")
            .arg("clone")
            .arg("--")
            .arg(url)
            .arg(path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .map_err(|error| CoreError::Storage {
                message: format!("Could not run git clone: {error}. Install git and check the URL {url}.",),
            })?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(CoreError::Storage {
                message: format!(
                    "Could not clone {url} into {}: {}. Check the URL and that you can reach it with your git credentials.",
                    path.display(),
                    detail.trim()
                ),
            });
        }
        let git = Git::new(path);
        git.ensure_identity()?;
        if let Some(branch) = branch {
            git.ensure_branch(branch)?;
        }
        Ok(git)
    }

    /// Makes sure the repository has an identity to commit with, setting a repo-local one only when
    /// the user has none. The user's global identity, helper, and signing setup are never changed.
    pub(crate) fn ensure_identity(&self) -> Result<(), CoreError> {
        let output = self.run(&["var", "GIT_AUTHOR_IDENT"])?;
        if output.status.success() {
            return Ok(());
        }
        self.check(&["config", "user.name", FALLBACK_NAME])?;
        self.check(&["config", "user.email", FALLBACK_EMAIL])?;
        Ok(())
    }

    pub(crate) fn current_branch(&self) -> Result<String, CoreError> {
        let branch = self.check(&["rev-parse", "--abbrev-ref", "HEAD"])?;
        if branch == "HEAD" {
            // A repository with no commits yet: git reports the branch name from HEAD.
            let head = std::fs::read_to_string(self.root.join(".git/HEAD")).unwrap_or_default();
            return Ok(head.trim().strip_prefix("ref: refs/heads/").unwrap_or("main").to_string());
        }
        Ok(branch)
    }

    pub(crate) fn branch_exists(&self, branch: &str) -> bool {
        self.run(&["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    /// Creates `branch` from the current state if it does not exist, else checks it out.
    pub(crate) fn ensure_branch(&self, branch: &str) -> Result<(), CoreError> {
        if self.branch_exists(branch) {
            self.check(&["checkout", "-q", branch])?;
            return Ok(());
        }
        if self
            .run(&["rev-parse", "--verify", &format!("refs/remotes/origin/{branch}")])
            .map(|output| output.status.success())
            .unwrap_or(false)
        {
            self.check(&["checkout", "-q", "-b", branch, "--track", &format!("origin/{branch}")])?;
            return Ok(());
        }
        self.check(&["checkout", "-q", "-b", branch])?;
        Ok(())
    }

    pub(crate) fn has_remote(&self) -> bool {
        self.run(&["remote", "get-url", "origin"]).map(|output| output.status.success()).unwrap_or(false)
    }

    pub(crate) fn remote_url(&self) -> Option<String> {
        self.run(&["remote", "get-url", "origin"])
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|url| !url.is_empty())
    }

    pub(crate) fn set_remote(&self, url: &str) -> Result<(), CoreError> {
        if self.has_remote() {
            self.check(&["remote", "set-url", "origin", url])?;
        } else {
            self.check(&["remote", "add", "origin", url])?;
        }
        Ok(())
    }

    pub(crate) fn remove_remote(&self) -> Result<(), CoreError> {
        if self.has_remote() {
            self.check(&["remote", "remove", "origin"])?;
        }
        Ok(())
    }

    pub(crate) fn has_commits(&self) -> bool {
        self.run(&["rev-parse", "--verify", "HEAD"]).map(|output| output.status.success()).unwrap_or(false)
    }

    /// Adds the given repository-relative paths and commits them with `message`. Returns whether a
    /// commit was made; an empty change is not an error.
    pub(crate) fn commit_paths(&self, paths: &[PathBuf], message: &str) -> Result<bool, CoreError> {
        // A path that was written and then moved away before its commit is no longer on disk and was
        // never tracked; git would refuse it. Keep the ones git can accept.
        let mut kept: Vec<String> = Vec::new();
        for path in paths {
            let spec = path.to_string_lossy().into_owned();
            if self.root.join(path).exists()
                || self
                    .run(&["ls-files", "--error-unmatch", "--", &spec])
                    .map(|output| output.status.success())
                    .unwrap_or(false)
            {
                kept.push(spec);
            }
        }
        if kept.is_empty() {
            return Ok(false);
        }
        let mut add = vec!["add".to_string(), "-A".to_string(), "--".to_string()];
        add.extend(kept);
        let add_refs: Vec<&str> = add.iter().map(String::as_str).collect();
        let output = self.run(&add_refs)?;
        if !output.status.success() {
            return Err(self.failure(&["add", "-A"], &output));
        }
        let staged = self.check(&["diff", "--cached", "--name-only"])?;
        if staged.is_empty() {
            return Ok(false);
        }
        let output = self.run(&["commit", "-q", "-m", message])?;
        if !output.status.success() {
            return Err(self.failure(&["commit"], &output));
        }
        Ok(true)
    }

    /// Everything git sees as changed in the working tree, for a startup commit.
    pub(crate) fn dirty_paths(&self) -> Result<Vec<PathBuf>, CoreError> {
        let output = self.check(&["status", "--porcelain"])?;
        Ok(output
            .lines()
            .filter(|line| line.len() > 3)
            .map(|line| PathBuf::from(line[3..].trim_matches('"')))
            .collect())
    }

    pub(crate) fn fetch(&self) -> Result<(), CoreError> {
        if !self.has_remote() {
            return Ok(());
        }
        let output = self.run(&["fetch", "--prune", "origin"])?;
        if !output.status.success() {
            return Err(self.failure(&["fetch", "origin"], &output));
        }
        Ok(())
    }

    pub(crate) fn push(&self, branch: &str) -> Result<(), CoreError> {
        if !self.has_remote() || !self.has_commits() {
            return Ok(());
        }
        let upstream = self.run(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
        let has_upstream = upstream.map(|output| output.status.success()).unwrap_or(false);
        let output = if has_upstream { self.run(&["push"])? } else { self.run(&["push", "-u", "origin", branch])? };
        if !output.status.success() {
            return Err(self.failure(&["push"], &output));
        }
        Ok(())
    }

    pub(crate) fn pull(&self, branch: &str) -> Result<(), CoreError> {
        if !self.has_remote() || !self.has_commits() {
            return Ok(());
        }
        let upstream = self.run(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
        let has_upstream = upstream.map(|output| output.status.success()).unwrap_or(false);
        let output = if has_upstream {
            self.run(&["pull", "--rebase", "--autostash"])?
        } else {
            self.run(&["pull", "--rebase", "--autostash", "origin", branch])?
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // A brand-new remote branch can have nothing to pull yet.
            if stderr.contains("couldn't find remote ref") || stderr.contains("no such ref") {
                return Ok(());
            }
            return Err(self.failure(&["pull", "--rebase"], &output));
        }
        Ok(())
    }

    pub(crate) fn rebase_in_progress(&self) -> bool {
        self.root.join(".git/rebase-merge").exists() || self.root.join(".git/rebase-apply").exists()
    }

    pub(crate) fn unmerged_paths(&self) -> Result<Vec<PathBuf>, CoreError> {
        let output = self.check(&["diff", "--name-only", "--diff-filter=U"])?;
        Ok(output.lines().map(PathBuf::from).collect())
    }

    /// The three sides of a conflicted file: base, ours (local), theirs (remote). Any side missing is
    /// a deletion.
    pub(crate) fn conflict_stages(&self, path: &Path) -> (Option<String>, Option<String>, Option<String>) {
        let show = |stage: u8| -> Option<String> {
            let spec = format!(":{stage}:{}", path.to_string_lossy());
            self.run(&["show", &spec])
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        };
        (show(1), show(2), show(3))
    }

    pub(crate) fn add(&self, path: &Path) -> Result<(), CoreError> {
        let spec = path.to_string_lossy().into_owned();
        self.check(&["add", "--", &spec])?;
        Ok(())
    }

    pub(crate) fn rebase_continue(&self) -> Result<(), CoreError> {
        let output = self.run(&["rebase", "--continue"])?;
        if !output.status.success() {
            return Err(self.failure(&["rebase", "--continue"], &output));
        }
        Ok(())
    }

    pub(crate) fn rebase_abort(&self) -> Result<(), CoreError> {
        let _ = self.run(&["rebase", "--abort"]);
        Ok(())
    }

    pub(crate) fn log_since(&self, path: &str) -> Result<String, CoreError> {
        self.check(&["log", "--follow", "--format=%x1e%H%x1f%ct", "-p", "--", path])
    }

    pub(crate) fn show_file(&self, commit: &str, path: &Path) -> Option<String> {
        let spec = format!("{commit}:{}", path.to_string_lossy());
        self.run(&["show", &spec])
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub(crate) fn last_commit_time(&self) -> i64 {
        self.check(&["log", "-1", "--format=%ct"])
            .ok()
            .and_then(|text| text.trim().parse::<i64>().ok())
            .map(|seconds| seconds * 1000)
            .unwrap_or_default()
    }

    /// The fingerprint of what git knows: the checked-out commit and the working tree. Cheap enough
    /// to poll for external edits and pulls without running a full status.
    pub(crate) fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut push = |path: &Path| {
            if let Ok(metadata) = std::fs::metadata(path) {
                path.hash(&mut hasher);
                metadata.len().hash(&mut hasher);
                metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .hash(&mut hasher);
            }
        };
        push(&self.root.join(".git/HEAD"));
        if let Ok(head) = std::fs::read_to_string(self.root.join(".git/HEAD"))
            && let Some(reference) = head.trim().strip_prefix("ref: ")
        {
            push(&self.root.join(".git").join(reference));
        }
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir()
                    && let Ok(children) = std::fs::read_dir(&path)
                {
                    {
                        for child in children.flatten() {
                            let child_path = child.path();
                            if child_path.is_dir() {
                                if let Ok(files) = std::fs::read_dir(&child_path) {
                                    for file in files.flatten() {
                                        if file.path().extension().is_some_and(|extension| extension == "md") {
                                            push(&file.path());
                                        }
                                    }
                                }
                            } else if child_path.extension().is_some_and(|extension| extension == "md")
                                || child_path.file_name().is_some_and(|name| name == "project.md")
                            {
                                push(&child_path);
                            }
                        }
                    }
                }
            }
        }
        hasher.finish()
    }
}
