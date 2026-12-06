//! The license tests of license_image_test.go, case for case, then the
//! recorded improvement.

use super::license::run;
use super::{CheckResult, Context};
use crate::engine::config::PreflightConfig;
use crate::engine::GoString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const MIT: &str = "MIT License\n\nPermission is hereby granted, free of charge, to any person\n";

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "launchkit-license-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn license(root: &Path) -> CheckResult {
    run(&Context {
        root,
        config: &PreflightConfig::default(),
    })
}

#[test]
fn file_names() {
    for name in [
        "LICENSE",
        "License.md",
        "licence.txt",
        "LICENSE.rst",
        "LICENSE-MIT",
        "COPYING",
        "COPYING.LESSER",
        "UNLICENSE",
        "Unlicense.txt",
    ] {
        let root = temp_dir();
        write_fixture(&root, name, MIT);
        let r = license(&root);
        assert!(r.passed, "{name} not recognized: {r:?}");
        assert_eq!(r.message, "MIT license found");
        assert!(r.suggestions.is_empty());
    }
    for name in [
        "LICENSES.md",
        "licensing-notes.txt",
        "copyingfiles.txt",
        "src/LICENSE",
    ] {
        let root = temp_dir();
        write_fixture(&root, name, MIT);
        let r = license(&root);
        assert!(!r.passed, "{name} counted as the project license: {r:?}");
        assert_eq!(r.message, "No LICENSE file found");
        assert_eq!(
            r.suggestions,
            [
                GoString::from("Add a LICENSE file to your project"),
                GoString::from("Choose a license at https://choosealicense.com")
            ]
        );
    }
    let root = temp_dir();
    write_fixture(&root, "LICENSE", "  \n");
    assert!(!license(&root).passed, "empty LICENSE passed");

    let root = temp_dir();
    write_fixture(
        &root,
        "COPYING.LESSER",
        "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 3\n",
    );
    let r = license(&root);
    assert!(r.passed);
    assert_eq!(r.message, "LGPL license found");
}

#[test]
fn stays_inside_the_repository() {
    let parent = temp_dir();
    write_fixture(&parent, "LICENSE", MIT);
    write_fixture(&parent, "package.json", "{}\n");
    let project = parent.join("project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    assert!(
        !license(&project).passed,
        "own repository passed on the parent's LICENSE"
    );

    let parent = temp_dir();
    write_fixture(&parent, "LICENSE", MIT);
    let project = parent.join("project");
    std::fs::create_dir_all(&project).unwrap();
    assert!(
        !license(&project).passed,
        "passed on a parent outside any repository"
    );

    let repo = temp_dir();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    write_fixture(&repo, "LICENSE", MIT);
    let app = repo.join("apps").join("web");
    std::fs::create_dir_all(&app).unwrap();
    let r = license(&app);
    assert!(r.passed);
    assert_eq!(r.message, "MIT license found (at ../../LICENSE)");

    let outer = temp_dir();
    write_fixture(&outer, "LICENSE", MIT);
    let repo = outer.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let app = repo.join("apps").join("web");
    std::fs::create_dir_all(&app).unwrap();
    assert!(!license(&app).passed, "walked past the repository root");
}

#[test]
fn relative_project_path_finds_the_repository_license() {
    let repo = temp_dir();
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    write_fixture(&repo, "LICENSE", MIT);
    let app = repo.join("apps").join("web");
    std::fs::create_dir_all(&app).unwrap();
    let relative = relative_to_cwd(&app);
    let r = license(&relative);
    assert!(r.passed, "{r:?}");
    assert_eq!(r.message, "MIT license found (at ../../LICENSE)");
}

fn relative_to_cwd(app: &Path) -> PathBuf {
    let cwd = std::env::current_dir().unwrap();
    let up = cwd.components().count() - 1;
    let mut p = PathBuf::new();
    for _ in 0..up {
        p.push("..");
    }
    p.join(app.strip_prefix(app.ancestors().last().unwrap()).unwrap())
}
