use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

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

#[cfg(unix)]
fn open_no_follow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> io::Result<File> {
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
fn errno_text(err: &io::Error) -> String {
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
