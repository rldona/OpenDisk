//! Project rules: what is offered, and above all what never is. Uses real git
//! repositories in temporary folders.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use opendisk_core::clean::{self, CleanOptions, Selection};
use opendisk_core::findings::{self, MeasureSizer};
use opendisk_core::paths::canonicalize;
use opendisk_core::rules::RuleSet;
use opendisk_core::system::{System, TrashOutcome};

struct Home {
    _tmp: tempfile::TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let path = canonicalize(tmp.path()).unwrap().join("home");
        fs::create_dir_all(&path).unwrap();
        Self { _tmp: tmp, path }
    }

    fn file(&self, rel: &str) -> &Self {
        let p = self.path.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![b'x'; 5000]).unwrap();
        self
    }

    fn text(&self, rel: &str, text: &str) -> &Self {
        self.file(rel);
        fs::write(self.path.join(rel), text).unwrap();
        self
    }

    fn git(&self, rel: &str, args: &[&str]) -> &Self {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.path.join(rel))
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
            // No background process changing `.git` while a test runs.
            .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        self
    }

    /// `relative path -> rule id` of every project item found.
    fn found(&self) -> BTreeMap<String, String> {
        findings::find(RuleSet::macos(), &self.path, &MeasureSizer)
            .into_iter()
            .flat_map(|f| {
                f.items
                    .into_iter()
                    .filter(|i| i.project.is_some())
                    .map(move |i| (i.path, f.rule_id.clone()))
            })
            .map(|(p, id)| {
                let rel = p.strip_prefix(&self.path).unwrap().to_string_lossy().replace('\\', "/");
                (rel, id)
            })
            .collect()
    }

    /// Makes everything below `rel` look `days` old.
    fn age(&self, rel: &str, days: i64) -> &Self {
        fn set(path: &Path, t: filetime::FileTime) {
            // Read-only files, which Windows refuses to touch. Their dates are
            // never looked at.
            if path.ends_with(".git/objects") {
                return;
            }
            if path.is_dir() {
                for e in fs::read_dir(path).unwrap() {
                    set(&e.unwrap().path(), t);
                }
            }
            filetime::set_file_mtime(path, t).unwrap();
        }
        let now = filetime::FileTime::now().unix_seconds();
        set(
            &self.path.join(rel),
            filetime::FileTime::from_unix_time(now - days * 86_400, 0),
        );
        self
    }
}

#[test]
fn every_project_rule_finds_its_folder() {
    // rule, files that make up the project, folder it must find
    let cases: &[(&str, &[&str], &str)] = &[
        (
            "project-node-modules",
            &["package.json", "yarn.lock", "node_modules/a/i.js"],
            "node_modules",
        ),
        ("project-js-builds", &["package.json", ".next/cache/x"], ".next"),
        (
            "project-cargo-target",
            &["Cargo.toml", "target/CACHEDIR.TAG", "target/debug/x"],
            "target",
        ),
        (
            "project-gradle-build",
            &["build.gradle.kts", "build/intermediates/x"],
            "build",
        ),
        ("project-gradle-cache", &["settings.gradle", ".gradle/8.0/x"], ".gradle"),
        ("project-maven-target", &["pom.xml", "target/classes/A.class"], "target"),
        (
            "project-xcode-build",
            &["App.xcodeproj/project.pbxproj", "build/ModuleCache.noindex/x"],
            "build",
        ),
        ("project-swiftpm-build", &["Package.swift", ".build/debug/x"], ".build"),
        ("project-pods", &["Podfile.lock", "Pods/Manifest.lock"], "Pods"),
        (
            "project-venv-locked",
            &["uv.lock", "pyproject.toml", ".venv/pyvenv.cfg"],
            ".venv",
        ),
        ("project-venv", &["requirements-dev.txt", "venv/pyvenv.cfg"], "venv"),
        (
            "project-python-caches",
            &["pyproject.toml", ".mypy_cache/x"],
            ".mypy_cache",
        ),
        ("project-dotnet", &["App.csproj", "obj/project.assets.json"], "obj"),
        (
            "project-flutter",
            &["pubspec.yaml", ".dart_tool/package_config.json"],
            ".dart_tool",
        ),
        (
            "project-unity-library",
            &["ProjectSettings/x", "Library/ArtifactDB"],
            "Library",
        ),
    ];
    let home = Home::new();
    for (rule, files, _) in cases {
        for f in *files {
            home.file(&format!("code/{rule}/{f}"));
        }
    }
    let expected: BTreeMap<String, String> = cases
        .iter()
        .map(|(rule, _, dir)| (format!("code/{rule}/{dir}"), rule.to_string()))
        .collect();
    assert_eq!(home.found(), expected);
    for r in RuleSet::macos().rules.iter().filter(|r| r.artifact.is_some()) {
        assert!(cases.iter().any(|(id, ..)| *id == r.id), "rule {} has no test", r.id);
    }
}

#[test]
fn a_name_alone_is_never_enough() {
    let home = Home::new();
    home.file("docs/build/plans.txt")
        .file("docs/target/x")
        .file("docs/env/notes.txt")
        // node_modules without a lockfile cannot be reproduced exactly.
        .file("nolock/package.json")
        .file("nolock/node_modules/a/i.js")
        // Gradle project whose `build` was not written by Gradle.
        .file("g/build.gradle")
        .file("g/build/thesis.docx")
        // Xcode output next to an exported app.
        .file("x/project.yml")
        .file("x/build/ModuleCache.noindex/m")
        .file("x/build/Release.xcarchive/Info.plist");
    assert_eq!(home.found(), BTreeMap::new());
}

#[test]
fn installed_tools_and_packages_are_not_projects() {
    let home = Home::new();
    for root in [
        ".vscode/extensions/foo",
        "Library/Application Support/App/x",
        "tools/Foo.app/Contents/Resources",
        "p/node_modules/dep",
        "", // the home folder itself
    ] {
        home.file(format!("{root}/package.json").trim_start_matches('/'))
            .file(format!("{root}/yarn.lock").trim_start_matches('/'))
            .file(format!("{root}/node_modules/a/i.js").trim_start_matches('/'));
    }
    assert_eq!(home.found(), BTreeMap::new());
}

#[test]
fn folders_tracked_by_git_are_kept() {
    let home = Home::new();
    home.file("a/package.json")
        .file("a/yarn.lock")
        .file("a/node_modules/dep/i.js")
        .file("b/build.gradle")
        .file("b/build/libs/x.jar")
        .file("c/build.gradle")
        .file("c/build/libs/x.jar")
        .text("c/.gitignore", "build/\n");
    for p in ["a", "b", "c"] {
        home.git(p, &["init", "-q"]);
    }
    // a: node_modules committed. b: `build` untracked but not ignored.
    home.git("a", &["add", "-A"]);
    let found = home.found();
    assert_eq!(found.keys().collect::<Vec<_>>(), ["c/build"]);

    // One committed file inside an ignored folder is enough to keep it.
    home.git("c", &["add", "-f", "build/libs/x.jar"]);
    assert_eq!(home.found(), BTreeMap::new());
}

#[test]
fn a_broken_repository_keeps_everything() {
    let home = Home::new();
    home.file("a/package.json")
        .file("a/yarn.lock")
        .file("a/node_modules/dep/i.js")
        .text("a/.git", "gitdir: /nowhere\n");
    assert_eq!(home.found(), BTreeMap::new());
}

#[cfg(unix)]
#[test]
fn linked_folders_are_left_out() {
    let home = Home::new();
    home.file("shared/dep/i.js").file("a/package.json").file("a/yarn.lock");
    std::os::unix::fs::symlink(home.path.join("shared"), home.path.join("a/node_modules")).unwrap();
    assert_eq!(home.found(), BTreeMap::new());
}

#[test]
fn monorepo_packages_use_the_lockfile_above_but_not_beyond_the_repository() {
    let home = Home::new();
    home.file("mono/pnpm-lock.yaml")
        .file("mono/apps/web/package.json")
        .file("mono/apps/web/node_modules/a/i.js")
        .git("mono", &["init", "-q"])
        .file("yarnroot/yarn.lock")
        .file("yarnroot/other/package.json")
        .file("yarnroot/other/node_modules/a/i.js")
        .git("yarnroot/other", &["init", "-q"]);
    assert_eq!(home.found().keys().collect::<Vec<_>>(), ["mono/apps/web/node_modules"]);
}

#[test]
fn idle_projects_are_told_from_active_ones() {
    let home = Home::new();
    for p in ["old", "edited", "installed", "committed"] {
        home.file(&format!("{p}/package.json"))
            .file(&format!("{p}/yarn.lock"))
            .file(&format!("{p}/src/deep/index.js"))
            .file(&format!("{p}/node_modules/dep/i.js"))
            .text(&format!("{p}/.gitignore"), "node_modules\n")
            .git(p, &["init", "-q"])
            .git(p, &["add", "-A"])
            .git(p, &["commit", "-qm", "x"])
            .age(p, 100);
    }
    home.file("edited/src/deep/index.js")
        .file("installed/node_modules/new-dep/i.js")
        .git("committed", &["commit", "-q", "--allow-empty", "-m", "y"]);

    let now = opendisk_core::journal::now();
    let idle: BTreeMap<String, bool> = findings::find(RuleSet::macos(), &home.path, &MeasureSizer)
        .into_iter()
        .flat_map(|f| f.items)
        .map(|i| {
            let name = i.project.as_ref().unwrap().file_name().unwrap();
            assert!(!i.idle_for(101, now));
            (name.to_string_lossy().into_owned(), i.idle_for(90, now))
        })
        .collect();
    let expected = [
        ("committed", false),
        ("edited", false),
        ("installed", false),
        ("old", true),
    ];
    assert_eq!(idle, expected.map(|(n, i)| (n.to_string(), i)).into());
}

struct NoSystem;

impl System for NoSystem {
    fn trash(&self, _: &Path) -> io::Result<TrashOutcome> {
        panic!("nothing may be trashed")
    }
    fn running_processes(&self) -> std::collections::HashSet<String> {
        Default::default()
    }
    fn available_bytes(&self, _: &Path) -> io::Result<u64> {
        Ok(0)
    }
    fn command_exists(&self, _: &str) -> bool {
        false
    }
    fn run(&self, _: &[String]) -> io::Result<(bool, String)> {
        panic!("nothing may run")
    }
}

#[test]
fn the_cleaner_checks_the_project_again_before_acting() {
    let home = Home::new();
    home.file("a/package.json")
        .file("a/yarn.lock")
        .file("a/node_modules/dep/i.js")
        .git("a", &["init", "-q"]);
    let target = home.path.join("a/node_modules");
    let opts = CleanOptions {
        delete_regenerable: true,
        ..Default::default()
    };
    let select = |path: &Path| {
        [Selection {
            rule_id: Some("project-node-modules".into()),
            path: path.to_path_buf(),
            bytes: 1,
        }]
    };
    let plan = clean::plan(&select(&target), RuleSet::macos(), &home.path, &NoSystem, &opts);
    assert!(plan.items[0].blockers.is_empty(), "{:?}", plan.items[0].blockers);

    // Committed between the preview and the cleaning.
    home.git("a", &["add", "-A"]);
    let report = clean::execute(&plan, RuleSet::macos(), &NoSystem, None, false).unwrap();
    assert_eq!(report.skipped, 1);
    assert!(target.join("dep/i.js").exists());

    // And a rule cannot be pointed at some other folder.
    let plan = clean::plan(
        &select(&home.path.join("a")),
        RuleSet::macos(),
        &home.path,
        &NoSystem,
        &opts,
    );
    assert!(!plan.items[0].blockers.is_empty());
}

/// Regression: walking on rayon's global pool overflowed its 2 MB stacks when
/// waiting tasks piled up. Smaller stacks there make it fail every time if any
/// walk goes back to that pool.
#[test]
fn walks_do_not_use_the_small_stacks_of_the_global_pool() {
    let _ = rayon::ThreadPoolBuilder::new().stack_size(96 << 10).build_global();
    let home = Home::new();
    for p in 0..30 {
        home.file(&format!("p{p}/package.json"))
            .file(&format!("p{p}/yarn.lock"));
        for d in 0..6 {
            let deep = format!("d{d}/").repeat(40);
            home.file(&format!("p{p}/src/{deep}a.js"))
                .file(&format!("p{p}/node_modules/{deep}a.js"));
        }
    }
    assert_eq!(home.found().len(), 30);
}
