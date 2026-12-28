//! source_walk.go, file_coverage.go and readfile.go: which directories and
//! files the shipped-source walk reads, and the coverage it reports.

use std::fs::{self, FileType};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use super::fsutil;
use super::git::{self, Paths};

pub const MAX_SOURCE_FILE_SIZE: u64 = 2 << 20;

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

/// The files git tracks under the scan root. Listed the first time a walk
/// asks, then shared by every walk of the scan; None when git cannot list
/// them.
#[derive(Default)]
pub struct Tracked(OnceLock<Option<Paths>>);

impl Tracked {
    pub fn get(&self, root: &Path) -> Option<&Paths> {
        self.0
            .get_or_init(|| {
                #[cfg(test)]
                LISTINGS.lock().unwrap().push(root.to_path_buf());
                load_tracked_upto(root, git::MAX_LISTING_BYTES)
            })
            .as_ref()
    }
}

/// The root of every listing asked of git, on any thread.
#[cfg(test)]
pub static LISTINGS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

fn load_tracked_upto(root: &Path, max_bytes: u64) -> Option<Paths> {
    git::output(root, &["ls-files", "-z"], Duration::from_secs(5), max_bytes)
        .ok()
        .map(Paths::from_nul_list)
}

/// Whether a directory of this name holds installed packages or build output.
pub fn is_generated_dir(name: &[u8]) -> bool {
    one_of(name, DEPENDENCY_DIRS) || one_of(name, TOOLCHAIN_DIRS)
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
pub const TOOLCHAIN_DIRS: &[&str] = &[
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

/// walkPolicy. `skip_dir` is the shipped-code walk the debug scan uses;
/// `skip_search_dir` is the service search's, which keeps tests, scripts
/// and CMS plugins, since a plugin's directory is often the only sign of
/// an integration.
pub struct Policy<'a> {
    pub root: &'a Path,
    pub tracked: Option<&'a Paths>,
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
        self.skips_dir(full, true)
    }

    pub fn skip_search_dir(&self, full: &Path) -> bool {
        self.skips_dir(full, false)
    }

    fn skips_dir(&self, full: &Path, shipped: bool) -> bool {
        let rel = self.rel(full);
        let name = base(&rel);
        if is_generated_dir(name) || is_cms_core_dir(full, &rel) {
            return true;
        }
        if shipped && (one_of(name, TEST_DIRS) || is_cms_extension_dir(&rel)) {
            return true;
        }
        if shipped && (name == b"scripts" || name == b"bin") && at_project_root(&rel) {
            return true;
        }
        if !is_output_dir(&rel) {
            return false;
        }
        if let Some(t) = self.tracked {
            return !t.has_under(&rel);
        }
        if shipped {
            return at_project_root(&rel)
                || name == b"public"
                || name == b"static"
                || name == b"assets";
        }
        // An untracked web root is still searched: a script tag in
        // public/index.html is the integration.
        at_project_root(&rel) && !one_of(name, &["public", "static", "out", "assets"])
    }

    pub fn skip_file(&self, full: &Path) -> bool {
        let Some(t) = self.tracked else { return false };
        let rel = self.rel(full);
        if t.has(&rel) {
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

/// The entries of `dir` in byte order of their names, each with its file
/// type (symlinks are not followed). Only the path and type are kept: a
/// `DirEntry` holds the whole platform directory record, about 1 KiB each on
/// macOS, so a directory of thousands of files would cost megabytes.
pub fn list_dir(dir: &Path) -> io::Result<Vec<(PathBuf, io::Result<FileType>)>> {
    let mut entries = fs::read_dir(dir)?
        .map(|e| e.map(|e| (e.path(), e.file_type())))
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort_by(|a, b| {
        a.0.as_os_str()
            .as_encoded_bytes()
            .cmp(b.0.as_os_str().as_encoded_bytes())
    });
    Ok(entries)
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
        let files = |max| load_tracked_upto(dir.path(), max).map(|t| t.len());
        assert_eq!(files(5), Some(1));
        assert_eq!(files(4), None);
    }
}
