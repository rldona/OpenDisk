//! Rebuildable folders inside projects: `node_modules`, `target`, `build`...
//!
//! Unlike the other rules these have no fixed path, and a folder called `build`
//! can just as well be somebody's work. So a name is only a candidate: the
//! folder must also carry proof that a tool wrote it and can write it again
//! (see [`matches`]), and git must not track anything inside.
//!
//! [`last_used`] tells when a project was last worked on, to separate the
//! dependencies nobody uses any more from the ones needed tomorrow.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use globset::GlobBuilder;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::paths;
use crate::rules::RuleSet;
use crate::scan;
use crate::size;

/// How to recognise a rebuildable folder. All the given conditions must hold.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSpec {
    /// Exact folder names.
    pub dirs: Vec<String>,
    /// One of these must exist next to the folder.
    #[serde(default)]
    pub markers: Vec<String>,
    /// One of these must exist next to the folder or in a folder above it
    /// (inside the same repository), e.g. the lockfile of a monorepo.
    #[serde(default)]
    pub ancestor_markers: Vec<String>,
    /// One of these must exist inside the folder.
    #[serde(default)]
    pub signature: Vec<String>,
    /// None of these may exist inside the folder.
    #[serde(default)]
    pub keep_if_contains: Vec<String>,
    /// For ambiguous names: inside a git repository, git must ignore it.
    #[serde(default)]
    pub needs_ignored: bool,
}

impl ArtifactSpec {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.dirs.is_empty() {
            return Err("artifact.dirs is empty".into());
        }
        if self.dirs.iter().any(|d| d.contains(['/', '\\', '*', '?', '[', '{'])) {
            return Err("artifact.dirs must be plain folder names".into());
        }
        if self.markers.is_empty() && self.ancestor_markers.is_empty() {
            return Err("an artifact needs markers: a name alone proves nothing".into());
        }
        if self.needs_ignored && self.signature.is_empty() {
            return Err("needs_ignored requires a signature for folders outside git".into());
        }
        let patterns = [
            &self.markers,
            &self.ancestor_markers,
            &self.signature,
            &self.keep_if_contains,
        ];
        for p in patterns.into_iter().flatten() {
            if p.contains('/') || GlobBuilder::new(p).build().is_err() {
                return Err(format!("bad artifact pattern {p}"));
            }
        }
        Ok(())
    }
}

/// Folders directly in the home folder where nobody keeps projects.
const NOT_PROJECTS: &[&str] = &[
    "Library",
    "Applications",
    "AppData",
    "Movies",
    "Videos",
    "Music",
    "Pictures",
    "Public",
    "go",
    "snap",
];

/// Deepest folder level below the home folder that is searched.
const MAX_DEPTH: usize = 14;
/// Files looked at per project to find out when it was last used.
const MAX_ACTIVITY_FILES: usize = 50_000;

fn is_bundle(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".app", ".photoslibrary", ".framework", ".xcarchive"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Whether the folders in `rel` (below home) may contain projects. Top-level
/// hidden folders hold installed tools (`~/.vscode/extensions/*/node_modules`),
/// and what is inside `node_modules` belongs to a package, not to a project.
fn searchable(rel: &[String]) -> bool {
    let Some(first) = rel.first() else { return true };
    !first.starts_with('.')
        && !NOT_PROJECTS.contains(&first.as_str())
        && !rel
            .iter()
            .any(|c| c == "node_modules" || c == ".git" || c == "site-packages" || is_bundle(c))
}

fn components_below(path: &Path, home: &Path) -> Option<Vec<String>> {
    let rel = path.strip_prefix(home).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect(),
    )
}

/// Whether `dir` directly contains something matching one of `patterns`.
fn contains_any(dir: &Path, patterns: &[String]) -> bool {
    let (globs, plain): (Vec<&String>, Vec<&String>) = patterns.iter().partition(|p| p.contains(['*', '?', '[', '{']));
    if plain.iter().any(|p| dir.join(p).symlink_metadata().is_ok()) {
        return true;
    }
    if globs.is_empty() {
        return false;
    }
    let matchers: Vec<_> = globs
        .iter()
        .filter_map(|p| GlobBuilder::new(p).case_insensitive(true).build().ok())
        .map(|g| g.compile_matcher())
        .collect();
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| matchers.iter().any(|m| m.is_match(Path::new(&e.file_name()))))
}

/// The closest folder at or above `dir`, and below `home`, that holds `.git`.
fn repo_root(dir: &Path, home: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .take_while(|a| *a != home && a.starts_with(home))
        .find(|a| a.join(".git").symlink_metadata().is_ok())
        .map(Path::to_path_buf)
}

/// Whether git says `path` can go. Fails closed: if there is a repository but
/// git cannot answer, the folder is kept.
fn git_allows(path: &Path, home: &Path, needs_ignored: bool) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    // A repository of its own is somebody's work, whatever it is called.
    if path.join(".git").symlink_metadata().is_ok() {
        return false;
    }
    // Includes the home folder, which can itself be a (dotfiles) repository.
    if !parent
        .ancestors()
        .any(|a| a.starts_with(home) && a.join(".git").symlink_metadata().is_ok())
    {
        return true;
    }
    let git = |args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(parent)
            // Never run a program configured by the repository.
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .arg("--")
            .arg(name)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
            cmd.env_remove(var);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd.output()
    };
    match git(&["ls-files", "--cached", "-z"]) {
        Ok(out) if out.status.success() && out.stdout.is_empty() => {}
        _ => return false,
    }
    !needs_ignored || git(&["check-ignore", "-q"]).is_ok_and(|out| out.status.success())
}

/// Whether `path` is a rebuildable folder as described by `spec`. Reads the
/// filesystem and asks git; the cleaner calls it again right before acting.
pub fn matches(spec: &ArtifactSpec, path: &Path, home: &Path) -> bool {
    let Some(rel) = components_below(path, home) else {
        return false;
    };
    let Some((name, above)) = rel.split_last() else {
        return false;
    };
    // `above` empty: directly in the home folder, not a project.
    if above.is_empty() || !searchable(above) || !spec.dirs.contains(name) {
        return false;
    }
    let Some(parent) = path.parent() else { return false };
    if !path.symlink_metadata().is_ok_and(|md| md.is_dir()) {
        return false;
    }
    if !spec.markers.is_empty() && !contains_any(parent, &spec.markers) {
        return false;
    }
    if !spec.ancestor_markers.is_empty() {
        let top = repo_root(parent, home);
        let mut found = false;
        for dir in parent.ancestors().take_while(|a| *a != home && a.starts_with(home)) {
            if contains_any(dir, &spec.ancestor_markers) {
                found = true;
                break;
            }
            // A lockfile outside the repository says nothing about it.
            if top.as_deref() == Some(dir) {
                break;
            }
        }
        if !found {
            return false;
        }
    }
    if !spec.signature.is_empty() && !contains_any(path, &spec.signature) {
        return false;
    }
    if contains_any(path, &spec.keep_if_contains) {
        return false;
    }
    git_allows(path, home, spec.needs_ignored)
}

/// Finds the rebuildable folders under `home`: `(rule index, path)`. The first
/// rule that matches a folder claims it, and nothing inside it is offered.
pub fn discover(rules: &RuleSet, home: &Path) -> Vec<(usize, PathBuf)> {
    let specs: Vec<(usize, &ArtifactSpec)> = rules
        .rules
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.artifact.as_ref().map(|a| (i, a)))
        .collect();
    if specs.is_empty() {
        return Vec::new();
    }
    let volume = fs::symlink_metadata(home)
        .ok()
        .and_then(|md| size::info(home, &md).id)
        .map(|id| id.volume);
    let mut found = scan::pool().install(|| walk(&specs, home, home, &[], volume));
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found
}

fn walk(
    specs: &[(usize, &ArtifactSpec)],
    home: &Path,
    dir: &Path,
    rel: &[String],
    volume: Option<u64>,
) -> Vec<(usize, PathBuf)> {
    if rel.len() > MAX_DEPTH {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    // `file_type` does not follow links, so linked folders are left out.
    let subdirs: Vec<(PathBuf, String)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.path(), e.file_name().to_string_lossy().into_owned()))
        .collect();
    subdirs
        .into_par_iter()
        .flat_map_iter(|(path, name)| {
            let hit = specs
                .iter()
                .find(|(_, s)| s.dirs.contains(&name) && matches(s, &path, home));
            if let Some((idx, _)) = hit {
                return if paths::deny_reason(&path, home).is_none() {
                    vec![(*idx, path)]
                } else {
                    Vec::new()
                };
            }
            let mut below = rel.to_vec();
            below.push(name);
            if !searchable(&below) {
                return Vec::new();
            }
            let same_volume = match (volume, fs::symlink_metadata(&path)) {
                (Some(v), Ok(md)) => size::info(&path, &md).id.is_none_or(|id| id.volume == v),
                (None, Ok(_)) => true,
                (_, Err(_)) => false,
            };
            if !same_volume {
                return Vec::new();
            }
            walk(specs, home, &path, &below, volume)
        })
        .collect()
}

/// The project a rebuildable folder belongs to: its repository, or the folder
/// that contains it.
pub fn project_of(artifact: &Path, home: &Path) -> PathBuf {
    let parent = artifact.parent().unwrap_or(artifact);
    repo_root(parent, home).unwrap_or_else(|| parent.to_path_buf())
}

fn mtime(md: &fs::Metadata) -> u64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// When each project was last worked on (seconds since the epoch): the newest
/// change in its own files, its git history (commits, checkouts, pulls) or its
/// rebuildable folders (installs, builds).
pub fn last_used(rules: &RuleSet, artifacts: &[PathBuf], home: &Path) -> HashMap<PathBuf, u64> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| d.as_secs());
    let skip: Vec<&str> = rules
        .rules
        .iter()
        .filter_map(|r| r.artifact.as_ref())
        .flat_map(|a| a.dirs.iter().map(String::as_str))
        .collect();
    let mut projects: HashMap<PathBuf, Vec<&PathBuf>> = HashMap::new();
    for a in artifacts {
        projects.entry(project_of(a, home)).or_default().push(a);
    }
    projects
        .into_par_iter()
        .map(|(root, artifacts)| {
            let newest = AtomicU64::new(git_activity(&root));
            for a in artifacts {
                newest.fetch_max(shallow_mtime(a), Ordering::Relaxed);
            }
            let seen = AtomicUsize::new(0);
            newest_source(&root, &skip, &newest, now, &seen);
            // A clock error must not make a project look used forever.
            (root, newest.into_inner().min(now))
        })
        .collect()
}

/// Newest modification of a folder and its direct children.
fn shallow_mtime(dir: &Path) -> u64 {
    let own = dir.symlink_metadata().map_or(0, |md| mtime(&md));
    let Ok(entries) = fs::read_dir(dir) else { return own };
    entries
        .flatten()
        .filter(|e| e.file_name() != ".DS_Store")
        .filter_map(|e| e.metadata().ok())
        .map(|md| mtime(&md))
        .fold(own, u64::max)
}

/// Last time HEAD moved. The index is not used: editors refresh it on their own.
fn git_activity(root: &Path) -> u64 {
    let dot_git = root.join(".git");
    let git_dir = match fs::read_to_string(&dot_git) {
        // Worktrees and submodules: `gitdir: <path>`.
        Ok(text) => match text.trim().strip_prefix("gitdir:") {
            Some(p) => root.join(p.trim()),
            None => return 0,
        },
        Err(_) => dot_git,
    };
    fs::symlink_metadata(git_dir.join("logs/HEAD")).map_or(0, |md| mtime(&md))
}

fn newest_source(dir: &Path, skip: &[&str], newest: &AtomicU64, now: u64, seen: &AtomicUsize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name == ".git" || name == ".DS_Store" {
            continue;
        }
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            // Other repositories inside (worktrees, clones) have their own age.
            if !skip.contains(&name.as_ref()) && e.path().join(".git").symlink_metadata().is_err() {
                subdirs.push(e.path());
            }
        } else if kind.is_file() {
            if seen.fetch_add(1, Ordering::Relaxed) >= MAX_ACTIVITY_FILES {
                // Too big to check completely: call it in use rather than idle.
                newest.fetch_max(now, Ordering::Relaxed);
                return;
            }
            if let Ok(md) = e.metadata() {
                let t = mtime(&md);
                if t <= now {
                    newest.fetch_max(t, Ordering::Relaxed);
                }
            }
        }
    }
    subdirs
        .par_iter()
        .for_each(|d| newest_source(d, skip, newest, now, seen));
}
