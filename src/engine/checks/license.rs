//! license.go: the first non-empty license file in the project directory or,
//! for an app inside a repository, in its parents up to the repository root.

use super::{CheckResult, Context, Severity};
use crate::engine::walk::read_source_file;
use crate::engine::{go_to_lower, go_trim_space};
use std::path::{Component, Path, PathBuf};

pub fn run(ctx: &Context) -> CheckResult {
    let mut result = CheckResult {
        details: Vec::new(),
        id: "license",
        title: "LICENSE file",
        passed: false,
        skipped: false,
        inconclusive: false,
        severity: Severity::Warn,
        message: "No LICENSE file found".into(),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: vec![
            "Add a LICENSE file to your project".into(),
            "Choose a license at https://choosealicense.com".into(),
        ],
    };
    let root = absolute(ctx.root);
    for (up, dir) in directories_to_check(&root).iter().enumerate() {
        for name in license_files_in(dir) {
            let Ok(content) = read_source_file(&dir.join(&name)) else {
                continue;
            };
            let content = go_trim_space(&content);
            if content.is_empty() {
                continue;
            }
            let mut message = match detect_license_type(&go_to_lower(content)) {
                "" => "LICENSE file found".to_string(),
                kind => format!("{kind} license found"),
            };
            if up > 0 {
                let name = name.to_string_lossy();
                message += &format!(" (at {}{name})", "../".repeat(up));
            }
            result.passed = true;
            result.severity = Severity::Info;
            result.message = message;
            result.suggestions.clear();
            return result;
        }
    }
    result
}

pub fn absolute(root: &Path) -> PathBuf {
    let joined = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let mut clean = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            c => clean.push(c),
        }
    }
    clean
}

/// getDirectoriesToCheck: the project directory and, when it sits below a
/// repository root within five levels, every parent up to that root.
fn directories_to_check(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    if is_repo_root(root) {
        return dirs;
    }
    for parent in root.ancestors().skip(1).take(5) {
        dirs.push(parent.to_path_buf());
        if is_repo_root(parent) {
            return dirs;
        }
    }
    dirs.truncate(1);
    dirs
}

fn is_repo_root(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(".git")).is_ok()
}

/// licenseFilesIn: the non-directory entries with a license name, sorted by
/// name as os.ReadDir sorts them.
fn license_files_in(dir: &Path) -> Vec<std::ffi::OsString> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let Ok(entries) = entries.collect::<Result<Vec<_>, _>>() else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .into_iter()
        .filter(|e| !e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name())
        .filter(|n| is_license_file_name(n.as_encoded_bytes()))
        .collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    names
}

/// isLicenseFileName: LICENSE, LICENCE.md, COPYING.LESSER, LICENSE-MIT,
/// UNLICENSE, in any case.
pub fn is_license_file_name(name: &[u8]) -> bool {
    let lower = go_to_lower(name);
    ["license", "licence", "copying", "unlicense"]
        .iter()
        .any(|stem| {
            lower
                .strip_prefix(stem)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-']))
        })
}

/// detectLicenseType over lowercased content.
pub fn detect_license_type(c: &str) -> &'static str {
    let has = |s: &str| c.contains(s);
    if has("mit license") || has("permission is hereby granted, free of charge") {
        "MIT"
    } else if has("apache license") && has("version 2.0") {
        "Apache 2.0"
    } else if has("gnu affero general public license") {
        if has("version 3") {
            "AGPL-3.0"
        } else {
            "AGPL"
        }
    } else if has("gnu lesser general public license") {
        "LGPL"
    } else if has("gnu general public license") {
        if has("version 3") {
            "GPL-3.0"
        } else if has("version 2") {
            "GPL-2.0"
        } else {
            "GPL"
        }
    } else if has("bsd") {
        if has("3-clause") || has("three-clause") {
            "BSD-3-Clause"
        } else if has("2-clause") || has("two-clause") {
            "BSD-2-Clause"
        } else {
            "BSD"
        }
    } else if has("isc license") {
        "ISC"
    } else if has("mozilla public license") {
        "MPL-2.0"
    } else if has("unlicense") || has("this is free and unencumbered") {
        "Unlicense"
    } else if has("creative commons") {
        "Creative Commons"
    } else if has("proprietary") || has("all rights reserved") {
        "Proprietary"
    } else {
        ""
    }
}
