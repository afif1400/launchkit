//! source_walk.go, file_coverage.go and readfile.go: which directories and
//! files the shipped-source walk reads, and the coverage it reports.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::fsutil;

pub const MAX_SOURCE_FILE_SIZE: u64 = 2 << 20;

pub struct Tracked {
    files: HashSet<Vec<u8>>,
    dirs: HashSet<Vec<u8>>,
}

/// path.Dir for a clean slash-separated relative path.
pub fn dir(p: &[u8]) -> &[u8] {
    match p.iter().rposition(|&b| b == b'/') {
        Some(i) => &p[..i],
        None => b".",
    }
}

/// path.Base for a clean slash-separated relative path.
pub fn base(p: &[u8]) -> &[u8] {
    match p.iter().rposition(|&b| b == b'/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// ponytail: Go reads all of `git ls-files`; a 279 MB index of a million
/// long paths took both engines near 800 MiB. Output past this is treated
/// as a failure, which walks without the tracked list. Chromium's list is
/// about half of it.
const MAX_TRACKED_BYTES: u64 = 64 << 20;

/// loadTrackedFiles: `git ls-files -z` with gitutil.Command's hardening,
/// killed after 5 seconds. None outside a work tree, on any failure, or
/// past MAX_TRACKED_BYTES.
pub fn load_tracked(root: &Path) -> Option<Tracked> {
    load_tracked_upto(root, MAX_TRACKED_BYTES)
}

fn load_tracked_upto(root: &Path, max_bytes: u64) -> Option<Tracked> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root);
    for c in [
        "core.fsmonitor=false",
        "core.hooksPath=/dev/null",
        "safe.bareRepository=explicit",
        "protocol.allow=never",
    ] {
        cmd.args(["-c", c]);
    }
    cmd.args(["ls-files", "-z"]);
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
    ] {
        cmd.env_remove(v);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout
            .take(max_bytes + 1)
            .read_to_end(&mut out)
            .map(|_| out)
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !reader.is_finished() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let out = reader.join().ok()?.ok()?;
    if out.len() as u64 > max_bytes {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let status = loop {
        if let Some(s) = child.try_wait().ok()? {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    if !status.success() {
        return None;
    }
    let mut t = Tracked {
        files: HashSet::new(),
        dirs: HashSet::new(),
    };
    for f in out.split(|&b| b == 0).filter(|f| !f.is_empty()) {
        t.files.insert(f.to_vec());
        let mut d = dir(f);
        while d != b"." && !t.dirs.contains(d) {
            t.dirs.insert(d.to_vec());
            d = dir(d);
        }
    }
    Some(t)
}

fn one_of(name: &[u8], set: &[&str]) -> bool {
    set.iter().any(|s| s.as_bytes() == name)
}

const DEPENDENCY_DIRS: &[&str] = &[
    "node_modules",
    "bower_components",
    "vendor",
    ".git",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".output",
    ".turbo",
    ".vercel",
    ".netlify",
    ".cache",
    "coverage",
    "__pycache__",
    "_site",
    "cpresources",
    "_generated",
    ".convex",
    ".claude",
    ".agents",
];
// checks.go toolchainDirs.
const TOOLCHAIN_DIRS: &[&str] = &[
    "target",
    ".venv",
    "venv",
    ".pytest_cache",
    "_build",
    "deps",
    ".gradle",
    ".svelte-kit",
];
const OUTPUT_DIRS: &[&str] = &[
    "public", "static", "storage", "log", "logs", "tmp", "out", "cache",
];
const WEB_ROOT_DIRS: &[&str] = &[
    "public",
    "web",
    "static",
    "www",
    "htdocs",
    "public_html",
    "docroot",
];
const MONOREPO_ROOTS: &[&str] = &["apps", "packages", "services"];
const TEST_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "spec",
    "__mocks__",
    "cypress",
    "e2e",
    "fixtures",
    "testdata",
];

fn is_output_dir(rel: &[u8]) -> bool {
    let name = base(rel);
    one_of(name, OUTPUT_DIRS) || (name == b"assets" && one_of(base(dir(rel)), WEB_ROOT_DIRS))
}

fn at_project_root(rel: &[u8]) -> bool {
    let parts: Vec<&[u8]> = rel.split(|&b| b == b'/').collect();
    parts.len() == 1 || (parts.len() == 3 && one_of(parts[0], MONOREPO_ROOTS))
}

fn is_cms_core_dir(full: &Path, rel: &[u8]) -> bool {
    match base(rel) {
        b"wp-admin" | b"wp-includes" => true,
        b"core" => {
            let parent = base(dir(rel));
            parent == b"web"
                || parent == b"docroot"
                || fs::metadata(full.join("lib").join("Drupal.php")).is_ok()
        }
        _ => false,
    }
}

fn is_cms_extension_dir(rel: &[u8]) -> bool {
    let (name, parent) = (base(rel), base(dir(rel)));
    (parent == b"wp-content" && one_of(name, &["plugins", "uploads", "upgrade", "cache"]))
        || (name == b"contrib" && one_of(parent, &["modules", "themes", "profiles"]))
        || (name == b"libraries" && (parent == b"web" || parent == b"docroot"))
}

/// walkPolicy with shipped=true, the only mode the debug scan uses.
pub struct Policy<'a> {
    pub root: &'a Path,
    pub tracked: Option<Tracked>,
}

impl Policy<'_> {
    /// relPath: slash-separated on every OS.
    pub fn rel(&self, full: &Path) -> Vec<u8> {
        let rel = match full.strip_prefix(self.root) {
            Ok(r) if r.as_os_str().is_empty() => return b".".to_vec(),
            Ok(r) => r,
            Err(_) => full,
        };
        fsutil::to_slash(rel.as_os_str().as_encoded_bytes().to_vec())
    }

    pub fn skip_dir(&self, full: &Path) -> bool {
        let rel = self.rel(full);
        let name = base(&rel);
        if one_of(name, DEPENDENCY_DIRS)
            || one_of(name, TOOLCHAIN_DIRS)
            || is_cms_core_dir(full, &rel)
        {
            return true;
        }
        if one_of(name, TEST_DIRS) || is_cms_extension_dir(&rel) {
            return true;
        }
        if (name == b"scripts" || name == b"bin") && at_project_root(&rel) {
            return true;
        }
        if !is_output_dir(&rel) {
            return false;
        }
        if let Some(t) = &self.tracked {
            return !t.dirs.contains(&rel);
        }
        at_project_root(&rel) || name == b"public" || name == b"static" || name == b"assets"
    }

    pub fn skip_file(&self, full: &Path) -> bool {
        let Some(t) = &self.tracked else { return false };
        let rel = self.rel(full);
        if t.files.contains(&rel) {
            return false;
        }
        let mut d = dir(&rel);
        while d != b"." {
            if is_output_dir(d) {
                return true;
            }
            d = dir(d);
        }
        false
    }
}

/// looksBundled: any line over 2000 bytes.
pub fn looks_bundled(content: &[u8]) -> bool {
    let mut run = 0;
    for &c in content {
        if c == b'\n' {
            run = 0;
            continue;
        }
        run += 1;
        if run > 2000 {
            return true;
        }
    }
    false
}

/// readSourceFile: fsutil.ReadFile capped at MAX_SOURCE_FILE_SIZE.
pub fn read_source_file(path: &Path) -> Result<Vec<u8>, fsutil::ReadError> {
    fsutil::read_file(path, MAX_SOURCE_FILE_SIZE)
}

#[cfg(test)]
mod tests {
    use super::load_tracked_upto;
    use std::process::Command;

    #[test]
    fn a_tracked_list_past_the_cap_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .status();
            assert!(ok.unwrap().success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(dir.path().join("a.js"), "").unwrap();
        git(&["add", "a.js"]);
        let files = |max| load_tracked_upto(dir.path(), max).map(|t| t.files.len());
        assert_eq!(files(5), Some(1));
        assert_eq!(files(4), None);
    }
}
