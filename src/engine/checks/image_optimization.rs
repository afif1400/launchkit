use super::{CheckResult, Context, Severity};
use crate::engine::cancel;
use crate::engine::git::{self, Status};
use crate::engine::text::go_lower;
use crate::engine::walk::{base, dir};
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const THRESHOLD: u64 = 500 * 1024;
const SHOWN: usize = 5;

const SOURCE_ROOTS: &[&str] = &["public", "static", "web", "www", "assets"];
const FALLBACK_BUILD_ROOTS: &[&str] = &["dist", "build", "_site", "out"];
const DEPENDENCY_DIRS: &[&[u8]] = &[b"node_modules", b"vendor", b".git"];
const CRAFT_ASSET_COPIES: &[u8] = b"cpresources";
const EXTS: &[&[u8]] = &[
    b".jpg", b".jpeg", b".png", b".gif", b".webp", b".svg", b".bmp", b".tiff",
];

pub struct Image {
    pub rel: Vec<u8>,
    pub size: u64,
}

pub fn run(ctx: &Context) -> CheckResult {
    let (count, images) = large_images(ctx.root, THRESHOLD);
    let mut result = CheckResult {
        details: Vec::new(),
        id: "image_optimization",
        title: "Image optimization",
        passed: true,
        skipped: false,
        inconclusive: false,
        severity: Severity::Info,
        message: "No large images found".into(),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    };
    if count == 0 {
        return result;
    }
    result.passed = false;
    result.severity = Severity::Warn;
    result.message = format!("Found {count} large image(s) over 500KB");
    result.suggestions = images
        .iter()
        .map(|i| {
            [&i.rel[..], b" (", format_size(i.size).as_bytes(), b")"]
                .concat()
                .into()
        })
        .collect();
    if count > SHOWN {
        let more = format!("... and {} more", count - SHOWN);
        result.suggestions.push(more.into_bytes().into());
    }
    result
}

/// The number of images over `threshold` and the first `SHOWN` of them in walk order.
pub fn large_images(root: &Path, threshold: u64) -> (usize, Vec<Image>) {
    let top = without_leading_dot_that_eats_path_length(root);
    let is_dir = |r: &&str| fs::metadata(top.join(r)).is_ok_and(|m| m.is_dir());
    let sources: Vec<&str> = SOURCE_ROOTS.iter().copied().filter(is_dir).collect();
    let roots = if sources.is_empty() {
        FALLBACK_BUILD_ROOTS
    } else {
        &sources[..]
    };
    let walked: Vec<&str> = roots
        .iter()
        .copied()
        .filter(|r| fs::symlink_metadata(top.join(r)).is_ok_and(|m| m.is_dir()))
        .collect();
    if walked.is_empty() {
        return (0, Vec::new());
    }
    let mut w = Walk {
        git: git::status(root),
        threshold,
        count: 0,
        images: Vec::new(),
    };
    for r in walked {
        w.dir(&top.join(r), r.as_bytes().to_vec());
    }
    (w.count, w.images)
}

struct Walk {
    git: Status,
    threshold: u64,
    count: usize,
    images: Vec<Image>,
}

impl Walk {
    fn dir(&mut self, full: &Path, rel: Vec<u8>) {
        let name = base(&rel);
        if DEPENDENCY_DIRS.contains(&name)
            || name == CRAFT_ASSET_COPIES
            || is_uploads_dir(&rel)
            || self.git.ignores_dir(&rel)
        {
            return;
        }
        // Names and types only: a held DirEntry costs about 1 KiB on macOS.
        let entries = fs::read_dir(full).and_then(|rd| {
            rd.map(|e| e.map(|e| (e.file_name(), e.file_type().map(|t| t.is_dir()))))
                .collect::<Result<Vec<_>, _>>()
        });
        let Ok(mut entries) = entries else { return };
        entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        for (name, is_dir) in entries {
            if cancel::requested() {
                return;
            }
            let child = [&rel[..], b"/", name.as_encoded_bytes()].concat();
            match is_dir {
                Ok(true) => self.dir(&full.join(&name), child),
                Ok(false) => self.file(&full.join(&name), child),
                Err(_) => {}
            }
        }
    }

    fn file(&mut self, full: &Path, rel: Vec<u8>) {
        let name = base(&rel);
        let ext = name
            .iter()
            .rposition(|&b| b == b'.')
            .map_or(&b""[..], |i| &name[i..]);
        if !EXTS.contains(&&go_lower(ext)[..]) || self.git.ignores_file(&rel) {
            return;
        }
        let Ok(m) = fs::symlink_metadata(full) else {
            return;
        };
        if m.len() > self.threshold {
            self.count += 1;
            if self.images.len() < SHOWN {
                self.images.push(Image { rel, size: m.len() });
            }
        }
    }
}

fn without_leading_dot_that_eats_path_length(root: &Path) -> PathBuf {
    root.components()
        .filter(|c| *c != Component::CurDir)
        .collect()
}

const WORDPRESS_UPLOADS: &[u8] = b"uploads";
const LARAVEL_STORAGE: &[u8] = b"storage";
const DRUPAL_SITE_FILES: (&[u8], &[u8]) = (b"sites", b"files");

pub fn is_uploads_dir(rel: &[u8]) -> bool {
    let name = base(rel);
    name == WORDPRESS_UPLOADS
        || name == LARAVEL_STORAGE
        || (name == DRUPAL_SITE_FILES.1 && base(dir(dir(rel))) == DRUPAL_SITE_FILES.0)
}

pub fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{}KB", bytes / 1024)
    }
}
