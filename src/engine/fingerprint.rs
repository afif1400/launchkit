//! Whether a project's files changed between two scans.

use super::checks::secrets::{dir_skipped, file_state, ignore_rules, IgnoreRule};
use super::git::{self, Status};
use super::walk::is_generated_dir;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// A fingerprint of each file's path, size and time. In packages and build
/// output only the files that the secret scan reads count. What git tracks is
/// part of it: staging a file can leak a key and changes no file.
pub fn fingerprint(root: &Path) -> String {
    let git = git::status(root);
    let mut walk = Walk {
        rules: ignore_rules(root, &git),
        git,
        hash: Sha256::new(),
    };
    if let Status::Inside { tracked, .. } = &walk.git {
        walk.hash.update(tracked.listing());
    }
    walk.dir(root, b"", false);
    format!("{:x}", walk.hash.finalize())
}

struct Walk {
    git: Status,
    rules: Vec<IgnoreRule>,
    hash: Sha256,
}

impl Walk {
    fn dir(&mut self, dir: &Path, rel: &[u8], generated: bool) {
        let mut entries: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            let rel = match rel {
                b"" => name.to_vec(),
                _ => [rel, b"/", name].concat(),
            };
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                let generated = generated || is_generated_dir(name);
                if !generated || !dir_skipped(&self.git, &self.rules, &rel, &rel) {
                    self.dir(&entry.path(), &rel, generated);
                }
            } else if !generated || file_state(&self.git, &self.rules, &rel).is_some() {
                let time = meta.modified().ok();
                let time = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                self.hash.update(&rel);
                self.hash
                    .update(format!("\0{}\0{time:?}\0", meta.len()).as_bytes());
            }
        }
    }
}
