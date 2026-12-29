use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::checks::license::absolute;
use super::go_trim_space;

/// Settings that keep the scanned repository's own config from running a
/// command. Command-line `-c` beats every config file.
///
/// - core.fsmonitor names a program git runs whenever it reads the index.
/// - core.hooksPath points at nothing, so no repository hook runs.
/// - safe.bareRepository=explicit stops git from adopting a directory laid
///   out as a bare repository, which survives a clone and carries config.
/// - protocol.allow=never refuses every transport, so a repository that
///   claims to be a partial clone cannot make git fetch through
///   core.sshCommand.
fn hardening() -> [&'static str; 8] {
    let hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    [
        "-c",
        "core.fsmonitor=false",
        "-c",
        hooks,
        "-c",
        "safe.bareRepository=explicit",
        "-c",
        "protocol.allow=never",
    ]
}

/// Variables that would send git to another repository, set when launchkit
/// runs from a git hook.
const RELOCATING: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// Set on every call: no prompt, no lazy fetch, and no transport handed
/// back by a GIT_ALLOW_PROTOCOL the caller exported.
const FIXED: [(&str, &str); 3] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_ALLOW_PROTOCOL", ""),
];

pub fn environment(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let dropped = |name: &OsStr| {
        let name = name.as_encoded_bytes();
        RELOCATING
            .iter()
            .chain(FIXED.iter().map(|(n, _)| n))
            .any(|n| n.as_bytes().eq_ignore_ascii_case(name))
    };
    let mut env: Vec<_> = vars.into_iter().filter(|(n, _)| !dropped(n)).collect();
    env.extend(FIXED.iter().map(|(n, v)| (n.into(), v.into())));
    env
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    NotInstalled,
    TimedOut,
    Failed { stderr: Vec<u8> },
}

// ponytail: a fixed cap; Chromium's tracked list is about half of it.
pub const MAX_LISTING_BYTES: u64 = 64 << 20;
const MAX_STDERR_BYTES: usize = 64 << 10;

pub fn output(
    root: &Path,
    args: &[&str],
    timeout: Duration,
    max_bytes: u64,
) -> Result<Vec<u8>, Failure> {
    output_in(root, args, timeout, max_bytes, std::env::vars_os())
}

fn output_in(
    root: &Path,
    args: &[&str],
    timeout: Duration,
    max_bytes: u64,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Vec<u8>, Failure> {
    let vars: Vec<_> = vars.into_iter().collect();
    let git = find_git(&vars)?;
    let mut child = Command::new(git)
        .arg("-C")
        .arg(root)
        .args(hardening())
        .args(args)
        .env_clear()
        .envs(environment(vars))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Failure::NotInstalled,
            _ => Failure::Failed { stderr: Vec::new() },
        })?;
    let deadline = Instant::now() + timeout;
    let mut stdout = child.stdout.take().map(|r| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = r.take(max_bytes + 1).read_to_end(&mut out);
            out
        })
    });
    let stderr = child.stderr.take().map(|mut r| {
        std::thread::spawn(move || {
            let (mut kept, mut chunk) = (Vec::new(), [0u8; 8192]);
            while let Ok(n @ 1..) = r.read(&mut chunk) {
                let room = MAX_STDERR_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
            }
            kept
        })
    });
    let too_large = || Failure::Failed { stderr: Vec::new() };
    let mut out = None;
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status;
        }
        if stdout.as_ref().is_some_and(|h| h.is_finished()) {
            let data = finish(stdout.take(), deadline).unwrap_or_default();
            if data.len() as u64 > max_bytes {
                return Err(kill(&mut child, too_large()));
            }
            out = Some(data);
        }
        if Instant::now() > deadline {
            return Err(kill(&mut child, Failure::TimedOut));
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let out = match out {
        Some(out) => out,
        None => finish(stdout, deadline).ok_or(Failure::TimedOut)?,
    };
    let stderr = finish(stderr, deadline).unwrap_or_default();
    if !status.success() {
        return Err(Failure::Failed { stderr });
    }
    if out.len() as u64 > max_bytes {
        return Err(too_large());
    }
    Ok(out)
}

/// The first executable `git` on PATH. One found through a relative entry
/// such as `.` could be planted in the scanned repository, so it is refused
/// rather than run; without PATH there is no git.
fn find_git(vars: &[(OsString, OsString)]) -> Result<PathBuf, Failure> {
    let var = |name: &str| {
        vars.iter()
            .find(|(n, _)| {
                if cfg!(windows) {
                    n.eq_ignore_ascii_case(name)
                } else {
                    n == name
                }
            })
            .map(|(_, v)| v)
    };
    let names: Vec<String> = if cfg!(windows) {
        let exts = var("PATHEXT")
            .map(|e| e.to_string_lossy().into_owned())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| ".com;.exe;.bat;.cmd".into());
        exts.split(';')
            .filter(|e| !e.is_empty())
            .map(|e| format!("git{e}"))
            .collect()
    } else {
        vec!["git".into()]
    };
    let path = var("PATH")
        .filter(|p| !p.is_empty())
        .ok_or(Failure::NotInstalled)?;
    for dir in std::env::split_paths(path) {
        let dir = match dir.as_os_str().is_empty() {
            false => dir,
            true if cfg!(windows) => continue,
            true => PathBuf::from("."),
        };
        let found = names
            .iter()
            .map(|n| lexical(&dir.join(n)))
            .find(|p| is_executable(p));
        if let Some(git) = found {
            // A git found through a relative entry is refused, never run.
            return if git.is_absolute() {
                Ok(git)
            } else {
                Err(Failure::Failed { stderr: Vec::new() })
            };
        }
    }
    Err(Failure::NotInstalled)
}

/// `p` with `.` parts dropped and `name/..` pairs folded by text alone, so
/// `link/..` names the current directory even when `link` is a symlink.
fn lexical(p: &Path) -> PathBuf {
    let mut out: Vec<Component> = Vec::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.last() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) => {}
                _ => out.push(c),
            },
            _ => out.push(c),
        }
    }
    if out.is_empty() {
        PathBuf::from(".")
    } else {
        out.iter().collect()
    }
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c` is a valid NUL-terminated path for the call's duration.
        let rc =
            unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::X_OK, libc::AT_EACCESS) };
        // Some container sandboxes block the access check; fall back on the
        // mode bits there.
        let blocked = || {
            matches!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ENOSYS | libc::EPERM)
            )
        };
        meta.is_file() && (rc == 0 || (blocked() && runnable_by_me(&meta)))
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Whether the effective user may execute a file with `meta`, read from its
/// owner, group and mode bits; root may run anything with an execute bit.
#[cfg(unix)]
fn runnable_by_me(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let mode = meta.mode();
    // SAFETY: these calls read process credentials and cannot fail.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    if uid == 0 {
        return mode & 0o111 != 0;
    }
    if meta.uid() == uid {
        return mode & 0o100 != 0;
    }
    let in_group = meta.gid() == gid || {
        // SAFETY: a null buffer with size 0 returns the group count.
        let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
        let mut groups = vec![0; n.max(0) as usize];
        // SAFETY: `groups` has room for `n` entries.
        let n = unsafe { libc::getgroups(n, groups.as_mut_ptr()) };
        groups.truncate(n.max(0) as usize);
        groups.contains(&meta.gid())
    };
    if in_group {
        return mode & 0o010 != 0;
    }
    mode & 0o001 != 0
}

/// Joins a pipe reader, giving up at `deadline` when something else still
/// holds the pipe open.
fn finish(handle: Option<JoinHandle<Vec<u8>>>, deadline: Instant) -> Option<Vec<u8>> {
    let handle = handle?;
    while !handle.is_finished() {
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    handle.join().ok()
}

fn kill(child: &mut Child, why: Failure) -> Failure {
    let _ = child.kill();
    let _ = child.wait();
    why
}

pub struct Paths {
    buf: Vec<u8>,
    spans: Vec<(u32, u32)>,
}

impl Paths {
    pub fn from_nul_list(buf: Vec<u8>) -> Paths {
        let mut spans = Vec::new();
        let mut start = 0;
        for f in buf.split(|&b| b == 0) {
            if !f.is_empty() {
                spans.push((start as u32, f.len() as u32));
            }
            start += f.len() + 1;
        }
        let mut paths = Paths {
            buf,
            spans: Vec::new(),
        };
        spans.sort_unstable_by(|a, b| paths.path(a).cmp(paths.path(b)));
        spans.dedup_by(|a, b| paths.path(a) == paths.path(b));
        paths.spans = spans;
        paths
    }

    /// The list as git printed it.
    pub fn listing(&self) -> &[u8] {
        &self.buf
    }

    fn path(&self, &(start, len): &(u32, u32)) -> &[u8] {
        &self.buf[start as usize..(start + len) as usize]
    }

    pub fn has(&self, p: &[u8]) -> bool {
        self.spans.binary_search_by(|s| self.path(s).cmp(p)).is_ok()
    }

    pub fn has_under(&self, d: &[u8]) -> bool {
        let key = [d, b"/"].concat();
        let i = self.spans.partition_point(|s| self.path(s) < &key[..]);
        self.spans
            .get(i)
            .is_some_and(|s| self.path(s).starts_with(&key))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.spans.len()
    }
}

pub enum Status {
    /// Not inside a work tree: no `.git` above the root, or the root is
    /// inside a `.git` directory or a bare repository.
    Outside,
    Failed(&'static str),
    Inside {
        tracked: Paths,
        /// `ls-files --others --ignored --exclude-standard --directory`: an
        /// ignored untracked file as itself, a wholly ignored directory as
        /// its path and a trailing slash.
        ignored: Paths,
    },
}

impl Status {
    pub fn is_tracked(&self, rel: &[u8]) -> bool {
        matches!(self, Status::Inside { tracked, .. } if tracked.has(rel))
    }

    pub fn tracks_under(&self, dir: &[u8]) -> bool {
        matches!(self, Status::Inside { tracked, .. } if tracked.has_under(dir))
    }

    pub fn ignores_file(&self, rel: &[u8]) -> bool {
        matches!(self, Status::Inside { ignored, .. } if ignored.has(rel))
    }

    pub fn ignores_dir(&self, rel: &[u8]) -> bool {
        matches!(self, Status::Inside { ignored, .. } if ignored.has(&[rel, b"/"].concat()))
    }
}

const LISTING_TIMEOUT: Duration = Duration::from_secs(20);

pub fn status(root: &Path) -> Status {
    status_in(root, std::env::vars_os)
}

pub fn status_in<V: IntoIterator<Item = (OsString, OsString)>>(
    root: &Path,
    vars: impl Fn() -> V,
) -> Status {
    if !has_git_marker(root) {
        return Status::Outside;
    }
    let git = |args: &[&str]| output_in(root, args, LISTING_TIMEOUT, MAX_LISTING_BYTES, vars());
    let listings = git(&["rev-parse", "--is-inside-work-tree"]).and_then(|inside| {
        if go_trim_space(&inside) != b"true" {
            return Ok(None);
        }
        let tracked = git(&["ls-files", "-z"])?;
        let ignored = git(&[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ])?;
        Ok(Some((tracked, ignored)))
    });
    match listings {
        Ok(None) => Status::Outside,
        Ok(Some((tracked, ignored))) => Status::Inside {
            tracked: Paths::from_nul_list(tracked),
            ignored: Paths::from_nul_list(ignored),
        },
        Err(f) => Status::Failed(failure_reason(&f)),
    }
}

/// Whether the root or a parent holds a `.git` entry: the directory, or the
/// file a linked worktree or a submodule uses.
fn has_git_marker(root: &Path) -> bool {
    absolute(root)
        .ancestors()
        .any(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok())
}

fn failure_reason(f: &Failure) -> &'static str {
    match f {
        Failure::NotInstalled => "git is not installed",
        Failure::TimedOut => "git timed out",
        Failure::Failed { stderr } => {
            let lower = super::text::go_lower(stderr);
            if super::text::contains(&lower, b"dubious ownership")
                || super::text::contains(&lower, b"safe.directory")
            {
                "git refuses this repository (owned by another user, see safe.directory)"
            } else {
                "git could not read this repository"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{environment, output_in, status_in, Paths, Status, MAX_LISTING_BYTES};
    use std::ffi::OsString;
    use std::path::Path;
    #[cfg(unix)]
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect()
    }

    #[test]
    fn the_environment_drops_relocating_and_fixed_names() {
        let got = environment(vars(&[
            ("PATH", "/bin"),
            ("GIT_DIR", "/x"),
            ("git_work_tree", "/y"),
            ("GIT_TERMINAL_PROMPT", "1"),
            ("GIT_AUTHOR_NAME", "a"),
            ("GIT_ALLOW_PROTOCOL", "ssh"),
            ("GIT_NO_LAZY_FETCH", "0"),
        ]));
        assert_eq!(
            got,
            vars(&[
                ("PATH", "/bin"),
                ("GIT_AUTHOR_NAME", "a"),
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_NO_LAZY_FETCH", "1"),
                ("GIT_ALLOW_PROTOCOL", ""),
            ])
        );
    }

    #[test]
    fn paths_answer_files_and_the_directories_above_them() {
        let t = Paths::from_nul_list(b"x.js\0a/bc.js\0a/b/c.js\0a/b/c.js\0".to_vec());
        assert_eq!(t.len(), 3);
        assert!(t.has(b"a/bc.js") && t.has(b"x.js"));
        assert!(!t.has(b"a/b"));
        assert!(t.has_under(b"a") && t.has_under(b"a/b"));
        assert!(!t.has_under(b"a/bc") && !t.has_under(b"x") && !t.has_under(b"a/b/c.js"));
    }

    fn dev_null() -> &'static str {
        if cfg!(windows) {
            "NUL"
        } else {
            "/dev/null"
        }
    }

    fn isolated(extra: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        std::env::vars_os()
            .chain(vars(&[
                ("GIT_CONFIG_GLOBAL", dev_null()),
                ("GIT_CONFIG_NOSYSTEM", "1"),
            ]))
            .chain(vars(extra))
            .collect()
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", dev_null())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[cfg(unix)]
    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn hardened(dir: &Path, args: &[&str], extra: &[(&str, &str)]) -> Option<String> {
        output_in(
            dir,
            args,
            Duration::from_secs(20),
            MAX_LISTING_BYTES,
            isolated(extra),
        )
        .ok()
        .map(|out| String::from_utf8_lossy(&out).into_owned())
    }

    /// Every call the secrets scan and the source walk make, plus `status`,
    /// which reads and may write the index.
    #[cfg(unix)]
    fn every_call(dir: &Path, extra: &[(&str, &str)]) {
        for args in [
            &["rev-parse", "--is-inside-work-tree"][..],
            &["ls-files", "-z"],
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ],
            &["status", "--porcelain"],
        ] {
            hardened(dir, args, extra);
        }
        let _ = status_in(dir, || isolated(extra));
    }

    #[test]
    fn a_listing_past_the_cap_is_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        std::fs::write(dir.path().join("a.js"), "").unwrap();
        git(dir.path(), &["add", "a.js"]);
        let list = |max| {
            output_in(
                dir.path(),
                &["ls-files", "-z"],
                Duration::from_secs(20),
                max,
                isolated(&[]),
            )
        };
        assert_eq!(list(5), Ok(b"a.js\0".to_vec()));
        assert_eq!(list(4), Err(super::Failure::Failed { stderr: Vec::new() }));
    }

    fn without_path() -> Vec<(OsString, OsString)> {
        let mut env = isolated(&[]);
        env.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
        env
    }

    #[test]
    fn without_path_git_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        assert!(matches!(
            status_in(dir.path(), without_path),
            Status::Failed("git is not installed")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_git_in_a_relative_path_entry_is_refused_without_running() {
        use std::os::unix::fs::PermissionsExt;
        let (h, base) = Hostile::new();
        let planted = base.join("bin/git");
        write(&planted, &format!("#!/bin/sh\n{}\n", h.command()));
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cwd = std::env::current_dir().unwrap();
        let relative: PathBuf = cwd
            .components()
            .skip(1)
            .map(|_| "..")
            .collect::<PathBuf>()
            .join(base.join("bin").strip_prefix("/").unwrap());
        assert!(relative.is_relative() && relative.join("git").is_file());
        let real = std::env::var_os("PATH").unwrap();
        let path =
            std::env::join_paths(std::iter::once(relative).chain(std::env::split_paths(&real)))
                .unwrap();
        git(&base, &["init", "-q", "repo"]);
        let mut env = without_path();
        env.push(("PATH".into(), path));
        let inside = output_in(
            &base.join("repo"),
            &["rev-parse", "--is-inside-work-tree"],
            Duration::from_secs(20),
            MAX_LISTING_BYTES,
            env,
        );
        assert!(!h.ran(), "the planted git ran");
        assert_eq!(inside, Err(super::Failure::Failed { stderr: Vec::new() }));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_entry_is_read_by_its_text_not_through_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let real_git = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout;
        let real_git = PathBuf::from(String::from_utf8(real_git).unwrap().trim());
        std::fs::create_dir_all(dir.path().join("elsewhere/child")).unwrap();
        std::os::unix::fs::symlink(&real_git, dir.path().join("elsewhere/git")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere/child"), dir.path().join("link"))
            .unwrap();
        let cwd = std::env::current_dir().unwrap();
        let up: PathBuf = cwd.components().skip(1).map(|_| "..").collect();
        let link_up = up
            .join(dir.path().strip_prefix("/").unwrap())
            .join("link/..");
        assert!(link_up.join("git").is_file());
        git(dir.path(), &["init", "-q", "repo"]);
        let real = std::env::var_os("PATH").unwrap();
        let path =
            std::env::join_paths(std::iter::once(link_up).chain(std::env::split_paths(&real)))
                .unwrap();
        let mut env = without_path();
        env.push(("PATH".into(), path));
        let inside = output_in(
            &dir.path().join("repo"),
            &["rev-parse", "--is-inside-work-tree"],
            Duration::from_secs(20),
            MAX_LISTING_BYTES,
            env,
        );
        assert_eq!(inside, Ok(b"true\n".to_vec()));
    }

    #[cfg(unix)]
    #[test]
    fn the_mode_fallback_reads_the_owner_bits_for_the_owner() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("git");
        write(&file, "");
        let runnable = |mode| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            super::runnable_by_me(&std::fs::metadata(&file).unwrap())
        };
        assert_eq!(
            [0o100, 0o010, 0o001, 0o700, 0o077].map(runnable),
            [true, false, false, true, false]
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_parent_after_a_drive_is_kept() {
        assert_eq!(
            super::lexical(std::path::Path::new(r"C:..\tools\git.exe")),
            std::path::PathBuf::from(r"C:..\tools\git.exe")
        );
        assert_eq!(
            super::lexical(std::path::Path::new(r"C:\..\tools\git.exe")),
            std::path::PathBuf::from(r"C:\tools\git.exe")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_git_the_user_cannot_execute_is_skipped() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("bin/git");
        write(&blocked, "");
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o010)).unwrap();
        git(dir.path(), &["init", "-q", "repo"]);
        let real = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(
            std::iter::once(dir.path().join("bin")).chain(std::env::split_paths(&real)),
        )
        .unwrap();
        let mut env = without_path();
        env.push(("PATH".into(), path));
        let inside = output_in(
            &dir.path().join("repo"),
            &["rev-parse", "--is-inside-work-tree"],
            Duration::from_secs(20),
            MAX_LISTING_BYTES,
            env,
        );
        assert_eq!(inside, Ok(b"true\n".to_vec()));
    }

    #[cfg(unix)]
    struct Hostile {
        _base: tempfile::TempDir,
        marker: PathBuf,
    }

    #[cfg(unix)]
    impl Hostile {
        fn new() -> (Hostile, PathBuf) {
            let base = tempfile::tempdir().unwrap();
            let marker = base.path().join("ran");
            let base_path = base.path().to_path_buf();
            (
                Hostile {
                    _base: base,
                    marker,
                },
                base_path,
            )
        }

        fn command(&self) -> String {
            format!("touch '{}'; false", self.marker.display())
        }

        fn ran(&self) -> bool {
            let ran = self.marker.exists();
            let _ = std::fs::remove_file(&self.marker);
            ran
        }
    }

    /// A clone whose apps/web is laid out as a bare repository with
    /// core.fsmonitor set, which a plain clone keeps, and a work tree whose
    /// own .git/config sets core.fsmonitor.
    #[cfg(unix)]
    #[test]
    fn repository_fsmonitor_commands_do_not_run() {
        let (h, base) = Hostile::new();
        let upstream = base.join("upstream");
        git(&base, &["init", "-q", "-b", "main", "upstream"]);
        let web = upstream.join("apps/web");
        write(&web.join("HEAD"), "ref: refs/heads/main\n");
        write(
            &web.join("config"),
            &format!(
                "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n\tfsmonitor = \"{}\"\n",
                h.command()
            ),
        );
        write(&web.join("objects/.keep"), "");
        write(&web.join("refs/.keep"), "");
        write(&web.join("launchkit.yml"), "projectName: web\n");
        git(&upstream, &["add", "-A"]);
        git(&upstream, &["commit", "-qm", "init"]);
        git(&base, &["clone", "-q", "upstream", "clone"]);
        let embedded = base.join("clone/apps/web");

        let shipped = base.join("shipped");
        git(&base, &["init", "-q", "-b", "main", "shipped"]);
        git(&shipped, &["config", "core.fsmonitor", &h.command()]);
        write(&shipped.join("a.txt"), "x\n");
        git(
            &shipped,
            &["remote", "add", "origin", "https://example.com/o/r.git"],
        );
        assert!(!h.ran(), "fixture setup ran the command");

        for dir in [&embedded, &shipped] {
            every_call(dir, &[]);
            assert!(!h.ran(), "core.fsmonitor ran in {}", dir.display());
        }
        assert_eq!(
            hardened(&shipped, &["config", "--get", "remote.origin.url"], &[]).as_deref(),
            Some("https://example.com/o/r.git\n")
        );
    }

    /// A work tree that claims to be a partial clone of an ssh remote, with
    /// the tracked .gitignore's blob missing: reading the ignore rules makes
    /// git fetch it, which runs core.sshCommand.
    #[cfg(unix)]
    #[test]
    fn a_partial_clone_does_not_fetch() {
        for allow in ["", "ssh:https:file"] {
            let (h, base) = Hostile::new();
            let dir = base.join("partial");
            git(&base, &["init", "-q", "-b", "main", "partial"]);
            write(&dir.join(".gitignore"), "node_modules/\n");
            write(
                &dir.join("package.json"),
                "{\"name\":\"x\",\"version\":\"1.0.0\"}\n",
            );
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-qm", "init"]);
            let blob = git(&dir, &["rev-parse", "HEAD:.gitignore"]);
            let blob = blob.trim();
            git(&dir, &["update-index", "--skip-worktree", ".gitignore"]);
            std::fs::remove_file(dir.join(".gitignore")).unwrap();
            std::fs::remove_file(dir.join(".git/objects").join(&blob[..2]).join(&blob[2..]))
                .unwrap();
            let config = dir.join(".git/config");
            let mut text = std::fs::read_to_string(&config).unwrap();
            text += &format!(
                "[core]\n\trepositoryformatversion = 1\n\tsshCommand = \"{}\"\n[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = ssh://git@127.0.0.1:1/x.git\n\tpromisor = true\n\tpartialclonefilter = blob:none\n",
                h.command()
            );
            std::fs::write(&config, text).unwrap();
            write(&dir.join("untracked/file.txt"), "x\n");
            assert!(!h.ran(), "fixture setup ran the command");

            let extra: &[(&str, &str)] = match allow {
                "" => &[],
                _ => &[("GIT_ALLOW_PROTOCOL", allow)],
            };
            every_call(&dir, extra);
            assert!(!h.ran(), "core.sshCommand ran (GIT_ALLOW_PROTOCOL={allow})");
            let tracked = hardened(&dir, &["ls-files"], extra);
            assert!(tracked.is_some_and(|t| t.contains("package.json")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn repository_hooks_and_config_commands_do_not_run() {
        use std::os::unix::fs::PermissionsExt;
        let (h, base) = Hostile::new();
        let dir = base.join("repo");
        git(&base, &["init", "-q", "-b", "main", "repo"]);
        write(&dir.join("a.txt"), "x\n");
        git(&dir, &["add", "a.txt"]);
        git(&dir, &["commit", "-qm", "init"]);
        for hook in [
            "post-index-change",
            "post-checkout",
            "reference-transaction",
        ] {
            let path = dir.join(".git/hooks").join(hook);
            write(&path, &format!("#!/bin/sh\n{}\n", h.command()));
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (key, value) in [
            ("core.pager", h.command()),
            ("diff.external", h.command()),
            ("credential.helper", format!("!{}", h.command())),
            ("core.sshCommand", h.command()),
        ] {
            git(&dir, &["config", key, &value]);
        }
        let touched = std::process::Command::new("touch")
            .args(["-t", "202001010000"])
            .arg(dir.join("a.txt"))
            .status()
            .unwrap();
        assert!(touched.success());
        every_call(&dir, &[]);
        assert!(!h.ran(), "a repository command ran");
        assert!(matches!(
            status_in(&dir, || isolated(&[])),
            Status::Inside { .. }
        ));
    }

    #[test]
    fn ordinary_repositories_stay_readable() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path();
        let commit_file = |repo: &Path, name: &str| {
            std::fs::write(repo.join(name), "x\n").unwrap();
            git(repo, &["add", name]);
            git(repo, &["commit", "-qm", name]);
        };
        let main = base.join("main");
        git(base, &["init", "-q", "-b", "main", "main"]);
        commit_file(&main, "a.txt");
        let lib = base.join("lib");
        git(base, &["init", "-q", "-b", "main", "lib"]);
        commit_file(&lib, "lib.txt");
        git(&main, &["submodule", "add", "-q", "../lib", "vendor/lib"]);
        git(&main, &["commit", "-qm", "sub"]);
        let wt = base.join("wt");
        git(&main, &["worktree", "add", "-q", "../wt"]);

        let nowhere = base.join("nowhere");
        let elsewhere = [("GIT_DIR", nowhere.to_str().unwrap())];
        for (dir, want) in [
            (&main, "a.txt"),
            (&wt, "a.txt"),
            (&main.join("vendor/lib"), "lib.txt"),
        ] {
            let listed = hardened(dir, &["ls-files"], &elsewhere);
            assert!(
                listed.as_deref().is_some_and(|l| l.contains(want)),
                "{}: {listed:?}",
                dir.display()
            );
            match status_in(dir, || isolated(&elsewhere)) {
                Status::Inside { tracked, .. } => assert!(tracked.has(want.as_bytes())),
                _ => panic!("{} not read as a repository", dir.display()),
            }
        }
    }
}
