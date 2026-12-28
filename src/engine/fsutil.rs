use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

/// filepath.ToSlash.
pub fn to_slash(mut p: Vec<u8>) -> Vec<u8> {
    if cfg!(windows) {
        for b in &mut p {
            if *b == b'\\' {
                *b = b'/';
            }
        }
    }
    p
}

#[derive(Debug)]
pub enum ReadError {
    NotFound,
    Failed(String),
}

/// Go's `fsutil.ReadFile`: reads `path` only if it is a regular file, not
/// a symlink, of at most `max_bytes`. A hostile repo cannot point the read
/// at a FIFO, a device or a huge file.
pub fn read_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadError> {
    let shown = path.display();
    let info = std::fs::symlink_metadata(path).map_err(|e| os_error("lstat", path, &e))?;
    if !info.file_type().is_file() {
        return Err(ReadError::Failed(format!("{shown}: not a regular file")));
    }
    let file = open_no_follow(path).map_err(|e| os_error("open", path, &e))?;
    if !file.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return Err(ReadError::Failed(format!("{shown}: not a regular file")));
    }
    let mut data = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut data)
        .map_err(|e| os_error("read", path, &e))?;
    if data.len() as u64 > max_bytes {
        return Err(ReadError::Failed(format!(
            "{shown}: file exceeds read limit ({max_bytes} bytes)"
        )));
    }
    Ok(data)
}

/// Go's `fsutil.OpenRegularFileIn`: opens `rel`, a path from the scanned
/// project's own config, only if it names a regular file inside `root`.
/// Errors name the file by `rel`, never by an absolute path.
pub fn open_regular_file_in(root: &Path, rel: &[u8]) -> Result<File, ReadError> {
    let shown = String::from_utf8_lossy(rel);
    let fail = |why: &str| ReadError::Failed(format!("{shown}: {why}"));
    let os_fail = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound => ReadError::NotFound,
        _ => fail(&errno_text(&e)),
    };
    if !is_local(rel) {
        return Err(fail("path is outside the project"));
    }
    #[cfg(unix)]
    std::fs::read_dir(root).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => ReadError::NotFound,
        _ => ReadError::Failed(format!("open {}: {}", root.display(), errno_text(&e))),
    })?;
    let path = resolve_in_root(root, rel).map_err(|e| match e {
        Resolve::Fail(why) => fail(why),
        Resolve::Os(e) => os_fail(e),
    })?;
    let info = std::fs::symlink_metadata(&path).map_err(os_fail)?;
    if !info.file_type().is_file() {
        return Err(fail("not a regular file"));
    }
    let file = open_no_follow(&path).map_err(os_fail)?;
    if !file.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return Err(fail("not a regular file"));
    }
    Ok(file)
}

/// filepath.IsLocal.
pub fn is_local(rel: &[u8]) -> bool {
    if cfg!(windows) && (rel.contains(&b':') || rel.split(|&b| is_sep(b)).any(is_device_name)) {
        return false;
    }
    let path = path_of(rel);
    let mut depth = 0i32;
    !rel.is_empty()
        && AsRef::<Path>::as_ref(&path).components().all(|c| match c {
            Component::Normal(_) => {
                depth += 1;
                true
            }
            Component::CurDir => true,
            Component::ParentDir => {
                depth -= 1;
                depth >= 0
            }
            Component::Prefix(_) | Component::RootDir => false,
        })
}

enum Resolve {
    Fail(&'static str),
    Os(io::Error),
}

const ESCAPES: Resolve = Resolve::Fail("path escapes from parent");

fn is_sep(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// splitPathInRoot: `s` split into parts between `prefix` and `suffix`,
/// "." parts dropped except a last one, and whether `s` ends in a slash.
fn split_in_root(
    s: &[u8],
    prefix: &[Vec<u8>],
    suffix: &[Vec<u8>],
) -> Result<(Vec<Vec<u8>>, bool), Resolve> {
    if s.first().is_none_or(|&b| is_sep(b)) {
        return Err(ESCAPES);
    }
    let mut parts = prefix.to_vec();
    let mut split = s.split(|&b| is_sep(b)).filter(|p| !p.is_empty()).peekable();
    while let Some(part) = split.next() {
        if cfg!(windows) && (part.contains(&b':') || is_device_name(part)) {
            return Err(ESCAPES);
        }
        if part != b"." || (split.peek().is_none() && suffix.is_empty()) {
            parts.push(part.to_vec());
        }
    }
    let ends_in_slash = s.last().is_some_and(|&b| is_sep(b));
    parts.extend_from_slice(suffix);
    Ok((parts, ends_in_slash))
}

/// os.Root's doInRoot path walk: symlinks in the path are followed only
/// while they stay inside `root`, and ".." may not climb out of it. The
/// last part is not followed. Returns the resolved path of that part.
// ponytail: path-based, not fd-based like os.Root, so a directory swapped
// for a symlink mid-walk is not caught; hold directory fds if a scan ever
// races a hostile writer.
fn resolve_in_root(root: &Path, rel: &[u8]) -> Result<PathBuf, Resolve> {
    let (mut parts, mut ends_in_slash) = split_in_root(rel, &[], &[])?;
    let join = |parts: &[Vec<u8>]| {
        let mut p = root.to_path_buf();
        for part in parts {
            p.push(path_of(part));
        }
        p
    };
    let (mut i, mut steps, mut restarts, mut symlinks) = (0, 0, 0, 0);
    loop {
        steps += 1;
        if steps > 255 && restarts > 8 {
            return Err(Resolve::Fail("file name too long"));
        }
        if parts[i] == b".." {
            restarts += 1;
            let end = i + parts[i..].iter().take_while(|p| *p == b"..").count();
            let count = end - i;
            if count > i {
                return Err(ESCAPES);
            }
            parts.drain(i - count..end);
            if parts.is_empty() {
                parts.push(b".".to_vec());
            }
            i = 0;
            continue;
        }
        let here = join(&parts[..=i]);
        let last = i == parts.len() - 1;
        if last && !ends_in_slash {
            return Ok(here);
        }
        let info = std::fs::symlink_metadata(&here).map_err(Resolve::Os)?;
        if info.file_type().is_symlink() {
            symlinks += 1;
            if symlinks > 8 {
                return Err(Resolve::Fail("too many levels of symbolic links"));
            }
            let link = std::fs::read_link(&here).map_err(Resolve::Os)?;
            if matches!(
                link.components().next(),
                Some(Component::Prefix(_) | Component::RootDir)
            ) {
                return Err(ESCAPES);
            }
            let (new, slash) = split_in_root(
                link.as_os_str().as_encoded_bytes(),
                &parts[..i],
                &parts[i + 1..],
            )?;
            if last && slash {
                ends_in_slash = true;
            }
            parts = new;
            continue;
        }
        if !info.is_dir() {
            return Err(not_a_directory());
        }
        if last {
            return Ok(here);
        }
        #[cfg(unix)]
        std::fs::read_dir(&here).map_err(Resolve::Os)?;
        i += 1;
    }
}

/// A Windows device name such as NUL or COM1, which opens the device in
/// any directory. With an extension, Windows decides by version.
fn is_device_name(part: &[u8]) -> bool {
    let end = part
        .iter()
        .position(|&b| b == b'.' || b == b':')
        .unwrap_or(part.len());
    let mut base = &part[..end];
    while let [rest @ .., b' '] = base {
        base = rest;
    }
    let upper = base.to_ascii_uppercase();
    let device = match upper.as_slice() {
        b"CON" | b"PRN" | b"AUX" | b"NUL" | b"CONIN$" | b"CONOUT$" => true,
        [b'C', b'O', b'M', num @ ..] | [b'L', b'P', b'T', num @ ..] => {
            matches!(num, [b'1'..=b'9'] | [0xC2, 0xB2 | 0xB3 | 0xB9])
        }
        _ => false,
    };
    device
        && (base.len() == part.len()
            || std::path::absolute(path_of(part))
                .is_ok_and(|p| p.as_os_str().as_encoded_bytes().starts_with(br"\\.\")))
}

/// Go's os.Root on Windows reports a file used as a directory as
/// ERROR_PATH_NOT_FOUND, which counts as a missing file.
fn not_a_directory() -> Resolve {
    if cfg!(windows) {
        Resolve::Os(io::ErrorKind::NotFound.into())
    } else {
        Resolve::Fail("not a directory")
    }
}

#[cfg(unix)]
fn path_of(part: &[u8]) -> &Path {
    use std::os::unix::ffi::OsStrExt;
    Path::new(std::ffi::OsStr::from_bytes(part))
}

#[cfg(not(unix))]
fn path_of(part: &[u8]) -> PathBuf {
    String::from_utf8_lossy(part).into_owned().into()
}

#[cfg(unix)]
pub(crate) fn open_no_follow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(not(unix))]
pub(crate) fn open_no_follow(path: &Path) -> io::Result<File> {
    File::open(path)
}

fn os_error(op: &str, path: &Path, err: &io::Error) -> ReadError {
    if err.kind() == io::ErrorKind::NotFound {
        return ReadError::NotFound;
    }
    ReadError::Failed(format!("{op} {}: {}", path.display(), errno_text(err)))
}

/// Go prints an errno as the lowercased C message without the code, so
/// "Permission denied (os error 13)" reads "permission denied".
pub fn errno_text(err: &io::Error) -> String {
    let text = err.to_string();
    let text = match text.rfind(" (os error ") {
        Some(end) => &text[..end],
        None => &text,
    };
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
