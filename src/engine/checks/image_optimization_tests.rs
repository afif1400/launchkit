use super::image_optimization::{format_size, is_uploads_dir, large_images, run, THRESHOLD};
use super::{Context, Severity};
use crate::engine::config::LaunchkitConfig;
use crate::engine::walk::Tracked;
use std::path::Path;
use std::process::Command;

fn sized(root: &Path, rel: &str, size: u64) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(path).unwrap().set_len(size).unwrap();
}

fn big_image(root: &Path, rel: &str) {
    sized(root, rel, 600 * 1024);
}

fn paths(root: &Path) -> Vec<String> {
    large_images(root, THRESHOLD)
        .1
        .into_iter()
        .map(|i| String::from_utf8(i.rel).unwrap())
        .collect()
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

#[test]
fn build_output_beside_a_source_root_is_not_listed() {
    let root = tempfile::tempdir().unwrap();
    for p in [
        "public/hero.png",
        "dist/hero.png",
        "build/hero.png",
        "out/hero.png",
        "_site/hero.png",
    ] {
        big_image(root.path(), p);
    }
    assert_eq!(paths(root.path()), ["public/hero.png"]);
}

#[test]
fn build_output_is_listed_when_it_is_all_there_is() {
    let root = tempfile::tempdir().unwrap();
    big_image(root.path(), "dist/hero.png");
    assert_eq!(paths(root.path()), ["dist/hero.png"]);
}

#[test]
fn cms_uploads_are_not_listed() {
    let root = tempfile::tempdir().unwrap();
    for p in [
        "web/sites/default/files/upload.jpg",
        "web/wp-content/uploads/2026/photo.jpg",
        "public/storage/avatar.png",
        "web/cpresources/abc/thumb.png",
        "web/themes/custom/site/images/banner.jpg",
        "web/files/brochure-cover.png",
    ] {
        big_image(root.path(), p);
    }
    assert_eq!(
        paths(root.path()),
        [
            "web/files/brochure-cover.png",
            "web/themes/custom/site/images/banner.jpg"
        ]
    );
}

#[test]
fn git_ignored_files_and_directories_are_not_listed() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    git(r, &["init", "-q"]);
    std::fs::write(r.join(".gitignore"), "public/build/\npublic/cache-*.png\n").unwrap();
    big_image(r, "public/hero.png");
    git(r, &["add", ".gitignore", "public/hero.png"]);
    git(r, &["commit", "-qm", "x"]);
    big_image(r, "public/build/hero.abc123.png");
    big_image(r, "public/cache-1.png");
    big_image(r, "public/new.png");
    assert_eq!(paths(r), ["public/hero.png", "public/new.png"]);
}

#[test]
fn uploads_dirs() {
    for (rel, want) in [
        ("public/uploads", true),
        ("web/app/storage", true),
        ("web/sites/default/files", true),
        ("sites/default/files", true),
        ("web/files", false),
        ("web/site/default/files", false),
        ("web/sites/files", false),
        ("web/Uploads", false),
    ] {
        assert_eq!(is_uploads_dir(rel.as_bytes()), want, "{rel}");
    }
}

#[test]
fn sizes_round_to_a_tenth_of_a_megabyte() {
    let got: Vec<String> = [512_001, 1024 * 1024 - 1, 1024 * 1024, 1_310_720, 2_883_584]
        .into_iter()
        .map(format_size)
        .collect();
    assert_eq!(got, ["500KB", "1023KB", "1.0MB", "1.2MB", "2.8MB"]);
}

#[test]
fn the_threshold_is_exclusive_and_extensions_ignore_case() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    sized(r, "public/at.png", THRESHOLD);
    sized(r, "public/over.PNG", THRESHOLD + 1);
    sized(r, "public/dotted.g\u{130}F", THRESHOLD + 1);
    sized(r, "public/.svg", THRESHOLD + 1);
    sized(r, "public/notes.txt", THRESHOLD + 1);
    sized(r, "public/png", THRESHOLD + 1);
    assert_eq!(
        paths(r),
        ["public/.svg", "public/dotted.g\u{130}F", "public/over.PNG"]
    );
}

#[test]
fn reports_the_first_five_and_counts_the_rest() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..7 {
        sized(root.path(), &format!("public/i{i}.jpg"), 600 * 1024 + i);
    }
    sized(root.path(), "public/i7.jpg", 1_310_720);
    let r = run(&Context {
        root: root.path(),
        config: &LaunchkitConfig::default(),
        tracked: Tracked::default(),
    });
    assert!(!r.passed);
    assert_eq!(r.severity, Severity::Warn);
    assert_eq!(r.message, "Found 8 large image(s) over 500KB");
    let got: Vec<&str> = r.suggestions.iter().filter_map(|s| s.as_str()).collect();
    assert_eq!(
        got,
        [
            "public/i0.jpg (600KB)",
            "public/i1.jpg (600KB)",
            "public/i2.jpg (600KB)",
            "public/i3.jpg (600KB)",
            "public/i4.jpg (600KB)",
            "... and 3 more"
        ]
    );
}

#[test]
fn passes_without_large_images() {
    let root = tempfile::tempdir().unwrap();
    sized(root.path(), "public/small.png", 10);
    let r = run(&Context {
        root: root.path(),
        config: &LaunchkitConfig::default(),
        tracked: Tracked::default(),
    });
    assert!(r.passed);
    assert_eq!(r.severity, Severity::Info);
    assert_eq!(r.message, "No large images found");
    assert!(r.suggestions.is_empty());
}

#[cfg(unix)]
#[test]
fn symlinks_and_unreadable_dirs_are_not_followed() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let outside = tempfile::tempdir().unwrap();
    big_image(outside.path(), "big.png");
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    big_image(r, "assets/real.png");
    symlink(outside.path().join("big.png"), r.join("assets/out.png")).unwrap();
    symlink(r.join("assets/real.png"), r.join("assets/in.png")).unwrap();
    symlink(outside.path(), r.join("assets/linked")).unwrap();
    big_image(r, "assets/locked/a.png");
    std::fs::set_permissions(r.join("assets/locked"), PermissionsExt::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(r.join("assets/locked")).is_ok();
    let got = paths(r);
    std::fs::set_permissions(r.join("assets/locked"), PermissionsExt::from_mode(0o755)).unwrap();
    let want: &[&str] = match readable {
        true => &["assets/locked/a.png", "assets/real.png"],
        false => &["assets/real.png"],
    };
    assert_eq!(got, want);
}

#[cfg(unix)]
#[test]
fn a_linked_source_root_counts_as_present_but_is_not_walked() {
    let outside = tempfile::tempdir().unwrap();
    big_image(outside.path(), "big.png");
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("public")).unwrap();
    big_image(root.path(), "dist/hero.png");
    assert!(paths(root.path()).is_empty());
}

#[test]
fn counts_every_large_image_but_keeps_only_the_shown_ones() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..7 {
        big_image(root.path(), &format!("public/{i}.png"));
    }
    let (count, shown) = large_images(root.path(), THRESHOLD);
    let shown: Vec<_> = shown
        .into_iter()
        .map(|i| String::from_utf8(i.rel).unwrap())
        .collect();
    assert_eq!(count, 7);
    assert_eq!(
        shown,
        [
            "public/0.png",
            "public/1.png",
            "public/2.png",
            "public/3.png",
            "public/4.png"
        ]
    );
}
