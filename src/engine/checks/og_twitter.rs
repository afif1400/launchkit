//! Open Graph and Twitter card tags, and the size of the images they name:
//! on the rendered homepage when a site is configured, else in the layout,
//! the Next.js metadata object and the image files beside it.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::seo_meta::{
    metadata_object, nested_block, read_layout, rendered_result, verdict, COMMENTS,
};
use super::{missing_ids, CheckResult, Context, Severity};
use crate::engine::fsutil;
use crate::engine::html::parse_rendered_html;
use crate::engine::http::{Client, Url, MAX_RESPONSE_BODY, TIMEOUT};
use crate::engine::text::go_re;
use crate::engine::{go_quote, go_to_lower};

const ID: &str = "og_twitter";
const TITLE: &str = "OG & Twitter cards configured";

/// Minimum and recommended (width, height) for each image tag.
const OG_SIZES: ((i64, i64), (i64, i64)) = ((200, 200), (1200, 630));
const TWITTER_SIZES: ((i64, i64), (i64, i64)) = ((300, 157), (1200, 600));

fn sizes(name: &str) -> ((i64, i64), (i64, i64)) {
    if name == "twitter:image" {
        TWITTER_SIZES
    } else {
        OG_SIZES
    }
}

/// How far under the recommended size a rendered image may be before it
/// is called out: 1200x628 is what Facebook's own tooling exported.
const SIZE_TOLERANCE: f64 = 0.95;

pub fn run(ctx: &Context) -> CheckResult {
    if ctx.url_configured() {
        return run_rendered(ctx);
    }
    let layout = match read_layout(ctx, ID, TITLE, &[]) {
        Ok(layout) => layout,
        Err(r) => return *r,
    };
    let content = COMMENTS.strip_comments(&layout.content);
    let next_sources = layout.next_sources();
    let og_image_url = meta_content(&content, &OG_IMAGE_CONTENT);
    let twitter_image_url = meta_content(&content, &TWITTER_IMAGE_CONTENT);

    let mut missing: Vec<&str> = TAGS
        .iter()
        .filter(|tag| {
            !(tag.tag.is_match(&content)
                || tag.alternates.iter().any(|re| re.is_match(&content))
                || next_og_twitter(&content, tag.name)
                || next_sources.iter().any(|s| next_og_twitter(s, tag.name)))
        })
        .map(|tag| tag.name)
        .collect();

    let mut og_local: Option<PathBuf> = None;
    let mut twitter_local: Option<PathBuf> = None;
    for rel in IMAGE_FILES {
        let path = ctx.root.join(rel);
        if fs::metadata(&path).is_err() {
            continue;
        }
        if rel.contains("opengraph") || rel.contains("og") {
            missing.retain(|&m| m != "og:image");
            og_local.get_or_insert(path.clone());
        }
        if rel.contains("twitter") {
            missing.retain(|&m| m != "twitter:image");
            twitter_local.get_or_insert(path);
        }
    }
    for dir in ["app", "src/app"] {
        walk_files(&ctx.root.join(dir), |path, name| {
            let name = go_to_lower(name);
            let raster = [".png", ".jpg", ".jpeg"].iter().any(|e| name.ends_with(e));
            if name.starts_with("opengraph-image.") {
                missing.retain(|&m| m != "og:image");
                if raster {
                    og_local.get_or_insert_with(|| path.to_path_buf());
                }
            }
            if name.starts_with("twitter-image.") {
                missing.retain(|&m| m != "twitter:image" && m != "twitter:card");
                if raster {
                    twitter_local.get_or_insert_with(|| path.to_path_buf());
                }
            }
        });
    }

    // With no site configured there is no base, so only absolute image
    // URLs are fetched; a relative one is not measured at all. The client
    // loads the OS root certificates, so it is built only for a fetch.
    let mut client = None;
    let mut warnings = Vec::new();
    let mut finding_ids = missing_ids(&missing);
    let mut details = Vec::new();
    for (name, url, local) in [
        ("og:image", og_image_url, og_local),
        ("twitter:image", twitter_image_url, twitter_local),
    ] {
        let (w, h) = if !url.is_empty() {
            let full = resolve_image_url(&url, "");
            if full.is_empty() {
                continue;
            }
            let client = client.get_or_insert_with(|| Client::new(TIMEOUT, &[]));
            match fetch_dimensions(client, &full) {
                Ok(dims) => dims,
                Err(e) => {
                    details.push(format!("{name} fetch error: {e}").into());
                    continue;
                }
            }
        } else {
            let Some(dims) = local.and_then(|p| local_dimensions(&p)) else {
                continue;
            };
            dims
        };
        details.push(format!("{name} dimensions: {w}x{h}").into());
        let ((mw, mh), (rw, rh)) = sizes(name);
        if w < mw || h < mh {
            warnings.push(format!("{name} too small ({w}x{h}, min {mw}x{mh})"));
            finding_ids.push(format!("too small:{name}").into());
        } else if w < rw || h < rh {
            warnings.push(format!(
                "{name} below recommended ({w}x{h}, recommended {rw}x{rh})"
            ));
            finding_ids.push(format!("below recommended:{name}").into());
        }
    }

    if missing.is_empty() && warnings.is_empty() {
        return CheckResult {
            details,
            ..verdict(
                ID,
                TITLE,
                true,
                "OG and Twitter card metadata configured",
                &[],
            )
        };
    }
    let mut parts = Vec::new();
    if !missing.is_empty() {
        parts.push(format!("Missing: {}", missing.join(", ")));
    }
    parts.extend(warnings.iter().cloned());
    let mut suggestions = Vec::new();
    if missing.contains(&"og:image") {
        suggestions.push("Add og:image for rich social media previews");
    }
    if missing.contains(&"twitter:card") {
        suggestions.push("Add twitter:card for Twitter/X previews");
    }
    if !warnings.is_empty() {
        suggestions.push("Use 1200x630 for OG images, 1200x600 for Twitter");
    }
    CheckResult {
        details,
        finding_ids,
        ..verdict(ID, TITLE, false, &parts.join("; "), &suggestions)
    }
}

/// The rendered verdict, then the size of each image the page names.
/// X falls back to og:image, so twitter:image is missing only when
/// neither is there.
fn run_rendered(ctx: &Context) -> CheckResult {
    let Some(mut r) = rendered_result(ctx, ID, TITLE, |_, doc| {
        let mut missing: Vec<String> = ["og:image", "og:url", "og:type", "twitter:card"]
            .into_iter()
            .filter(|name| !doc.has_meta(name))
            .map(Into::into)
            .collect();
        if !doc.has_meta("twitter:image") && !doc.has_meta("og:image") {
            missing.push("twitter:image".into());
        }
        missing
    }) else {
        unreachable!("a site is configured");
    };
    if !r.passed {
        return r;
    }
    let site = ctx.site();
    let (page, base) = if ctx.config.urls.production.is_empty() {
        (&site.homepages.staging, ctx.staging_url())
    } else {
        (&site.homepages.production, ctx.production_url())
    };
    let doc = parse_rendered_html(&page.html);
    // One request per image URL, however many tags name it.
    let mut measured: HashMap<String, Option<(i64, i64)>> = HashMap::new();
    for name in ["og:image", "twitter:image"] {
        let raw = doc.meta(name);
        if raw.is_empty() {
            continue;
        }
        let url = resolve_image_url(raw, &base);
        let dims = *measured.entry(url.clone()).or_insert_with(|| {
            (!url.is_empty())
                .then(|| fetch_dimensions(&site.client, &url).ok())
                .flatten()
        });
        let Some((w, h)) = dims else {
            r.passed = false;
            r.severity = Severity::Warn;
            r.inconclusive = true;
            r.message += &format!("; {name} could not be verified");
            continue;
        };
        r.details.push(format!("{name} dimensions: {w}x{h}").into());
        let ((mw, mh), (rw, rh)) = sizes(name);
        if w < mw || h < mh {
            r.passed = false;
            r.severity = Severity::Warn;
            r.message += &format!("; {name} too small ({w}x{h}, min {mw}x{mh})");
            r.finding_ids.push(format!("too small:{name}").into());
        } else if (w as f64) < rw as f64 * SIZE_TOLERANCE || (h as f64) < rh as f64 * SIZE_TOLERANCE
        {
            r.passed = false;
            r.severity = Severity::Warn;
            r.message += &format!("; {name} below recommended ({w}x{h}, recommended {rw}x{rh})");
            r.finding_ids
                .push(format!("below recommended:{name}").into());
        }
    }
    r.message = r.message.trim().to_string();
    r
}

struct Tag {
    name: &'static str,
    tag: Regex,
    alternates: Vec<Regex>,
}

/// The tags in name order, so the missing list reads the same every run.
static TAGS: LazyLock<Vec<Tag>> = LazyLock::new(|| {
    let tag = |name, attr: &str, alternates: &[&str]| Tag {
        name,
        tag: go_re(&format!(r#"(?i)<meta[^>]+{attr}=["']{name}["'][^>]*>"#)),
        alternates: alternates.iter().map(|p| go_re(p)).collect(),
    };
    let image_file = |stem: &str| format!(r"(?i){stem}\.(png|jpg|jpeg|svg|webp)");
    vec![
        tag(
            "og:image",
            "property",
            &["(?i)og:image", &image_file("opengraph-image")],
        ),
        tag("og:type", "property", &[]),
        tag("og:url", "property", &["(?i)metadataBase"]),
        tag("twitter:card", "name", &[&image_file("twitter-image")]),
        tag("twitter:image", "name", &[&image_file("twitter-image")]),
    ]
});

/// Static image files that stand in for the og:image or twitter:image tag.
const IMAGE_FILES: [&str; 10] = [
    "app/opengraph-image.png",
    "app/opengraph-image.jpg",
    "app/twitter-image.png",
    "app/twitter-image.jpg",
    "public/og-image.png",
    "public/og-image.jpg",
    "public/og.png",
    "public/opengraph.png",
    "public/opengraph-image.png",
    "public/twitter-image.png",
];

pub(super) static OG_IMAGE_CONTENT: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?i)<meta[^>]+property=["']og:image["'][^>]*>"#));
pub(super) static TWITTER_IMAGE_CONTENT: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?i)<meta[^>]+name=["']twitter:image["'][^>]*>"#));
static CONTENT_ATTR: LazyLock<Regex> = LazyLock::new(|| go_re(r#"(?i)content=["']([^"']+)["']"#));

/// The content attribute of the first meta tag `tag` matches.
pub(super) fn meta_content(html: &[u8], tag: &Regex) -> String {
    tag.find(html)
        .and_then(|t| CONTENT_ATTR.captures(t.as_bytes()))
        .map(|c| String::from_utf8_lossy(&c[1]).into_owned())
        .unwrap_or_default()
}

static OPEN_GRAPH: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?s)openGraph\s*:\s*\{"));
static TWITTER: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?s)twitter\s*:\s*\{"));
static IMAGES_KEY: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)images\s*:\s*\["));
static IMAGE_KEY: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)image\s*:\s*[^\s,}]"));
static METADATA_BASE: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)metadataBase\s*:"));
static URL_KEY: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)url\s*:\s*[^\s,}]"));
static TYPE_KEY: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)type\s*:\s*[^\s,}]"));
static CARD_KEY: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)card\s*:\s*[^\s,}]"));

/// Whether the Next.js metadata object in `content` sets the tag `name`
/// through its openGraph or twitter block (or metadataBase for og:url).
fn next_og_twitter(content: &[u8], name: &str) -> bool {
    let Some(object) = metadata_object(content) else {
        return false;
    };
    let in_block = |block: &Regex, keys: &[&Regex]| {
        nested_block(object, block).is_some_and(|b| keys.iter().any(|k| k.is_match(b)))
    };
    match name {
        "og:image" => in_block(&OPEN_GRAPH, &[&IMAGES_KEY, &IMAGE_KEY]),
        "og:url" => METADATA_BASE.is_match(object) || in_block(&OPEN_GRAPH, &[&URL_KEY]),
        "og:type" => in_block(&OPEN_GRAPH, &[&TYPE_KEY]),
        "twitter:card" => in_block(&TWITTER, &[&CARD_KEY]),
        "twitter:image" => in_block(&TWITTER, &[&IMAGES_KEY, &IMAGE_KEY]),
        _ => false,
    }
}

/// Calls `visit` with the path and name of every entry under `dir` that
/// is not a directory, depth first in name order, without following
/// symlinks and skipping node_modules and .git.
fn walk_files(dir: &Path, mut visit: impl FnMut(&Path, &[u8])) {
    if fs::metadata(dir).is_err() {
        return;
    }
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let name = path.file_name().map_or(&b""[..], |n| n.as_encoded_bytes());
        if !meta.is_dir() {
            visit(&path, name);
            continue;
        }
        if name == b"node_modules" || name == b".git" {
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        pending.extend(children);
    }
}

/// A browser's resolution of an image URL against the site: whitespace
/// ignored, absolute URLs kept as written, a protocol-relative one given
/// the site's scheme. "" when there is no base or the result is not http.
pub(super) fn resolve_image_url(image: &str, base: &str) -> String {
    let image = image.trim();
    if image.is_empty() {
        return String::new();
    }
    let lower = image.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return image.to_string();
    }
    let base = base.trim();
    if base.is_empty() {
        return String::new();
    }
    let base = if base.starts_with("http://") || base.starts_with("https://") {
        base.to_string()
    } else {
        format!("https://{base}")
    };
    let Some(base) = Url::parse(&format!("{}/", base.strip_suffix('/').unwrap_or(&base))) else {
        return String::new();
    };
    let Some(reference) = Url::parse(image) else {
        return String::new();
    };
    let resolved = base.resolve(&reference);
    if resolved.scheme != "http" && resolved.scheme != "https" {
        return String::new();
    }
    resolved.to_string()
}

/// The size of the image at `url`, or why it could not be measured: no
/// 200 answer, or not a PNG, JPEG, GIF or WebP.
fn fetch_dimensions(client: &Client, url: &str) -> Result<(i64, i64), String> {
    let response = client
        .get(url)
        .map_err(|e| format!("fetch {url}: Get {}: {e}", go_quote(url)))?;
    if response.status != 200 {
        return Err(format!("fetch {url}: HTTP {}", response.status));
    }
    let mut body = Vec::new();
    response
        .into_body()
        .read_to_end(&mut body)
        .map_err(|e| format!("decode {url}: {e}"))?;
    image_size(&body).ok_or_else(|| format!("decode {url}: image: unknown format"))
}

/// The size of a local image, read only if it is a regular file.
fn local_dimensions(path: &Path) -> Option<(i64, i64)> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = fsutil::open_no_follow(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    file.take(MAX_RESPONSE_BODY).read_to_end(&mut data).ok()?;
    image_size(&data)
}

/// The width and height a PNG, GIF, JPEG or WebP header declares, read
/// without decoding pixels. None for any other or malformed data.
pub(super) fn image_size(b: &[u8]) -> Option<(i64, i64)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        png_size(b)
    } else if b.len() >= 6 && &b[..4] == b"GIF8" && b[5] == b'a' {
        gif_size(b)
    } else if b.starts_with(b"\xff\xd8") {
        jpeg_size(b)
    } else if b.len() >= 15 && &b[..4] == b"RIFF" && &b[8..15] == b"WEBPVP8" {
        webp_size(b)
    } else {
        None
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// IHDR, which must come first, and for a paletted image the PLTE chunk
/// before any image data. Every chunk read must carry a valid CRC.
fn png_size(b: &[u8]) -> Option<(i64, i64)> {
    let mut pos = 8;
    let mut header: Option<(i64, i64, u8)> = None;
    loop {
        let len = be32(b.get(pos..pos + 4)?);
        let kind = b.get(pos + 4..pos + 8)?;
        let data = b.get(pos + 8..(pos + 8).checked_add(len as usize)?)?;
        let crc = b.get(pos + 8 + len as usize..pos + 12 + len as usize)?;
        let mut sum = flate2::Crc::new();
        sum.update(kind);
        sum.update(data);
        let checked = || (sum.sum() == be32(crc)).then_some(());
        match (kind, header) {
            (b"IHDR", None) => {
                if len != 13 || data[10] != 0 || data[11] != 0 || data[12] > 1 {
                    return None;
                }
                let (w, h) = (be32(&data[0..4]) as i32, be32(&data[4..8]) as i32);
                if w <= 0 || h <= 0 || (w as i64 * h as i64).checked_mul(8).is_none() {
                    return None;
                }
                let (depth, color) = (data[8], data[9]);
                let valid = match depth {
                    1 | 2 | 4 => matches!(color, 0 | 3),
                    8 => matches!(color, 0 | 2 | 3 | 4 | 6),
                    16 => matches!(color, 0 | 2 | 4 | 6),
                    _ => false,
                };
                if !valid {
                    return None;
                }
                checked()?;
                if color != 3 {
                    return Some((w as i64, h as i64));
                }
                header = Some((w as i64, h as i64, depth));
            }
            (_, None) | (b"IHDR" | b"tRNS" | b"IDAT" | b"IEND", Some(_)) => return None,
            (b"PLTE", Some((w, h, depth))) => {
                let entries = len / 3;
                if !len.is_multiple_of(3) || entries == 0 || entries > 256 || entries > 1 << depth {
                    return None;
                }
                checked()?;
                return Some((w, h));
            }
            _ => {
                if len > 0x7fff_ffff {
                    return None;
                }
                checked()?;
            }
        }
        pos += 12 + len as usize;
    }
}

/// The logical screen size, after a complete global color table if the
/// header declares one.
fn gif_size(b: &[u8]) -> Option<(i64, i64)> {
    let header = b.get(..13)?;
    if &header[..6] != b"GIF87a" && &header[..6] != b"GIF89a" {
        return None;
    }
    if header[10] & 0x80 != 0 && b.len() < 13 + 3 * (1 << (1 + (header[10] & 7))) {
        return None;
    }
    let w = u16::from_le_bytes([header[6], header[7]]);
    let h = u16::from_le_bytes([header[8], header[9]]);
    Some((w as i64, h as i64))
}

/// Walks the markers to the first baseline, extended or progressive SOF.
/// A JFIF file ends there; any other must still reach its scan data.
fn jpeg_size(b: &[u8]) -> Option<(i64, i64)> {
    let mut pos = 2;
    let mut jfif = false;
    let mut size = None;
    loop {
        let mut pair = [*b.get(pos)?, *b.get(pos + 1)?];
        pos += 2;
        while pair[0] != 0xff {
            pair = [pair[1], *b.get(pos)?];
            pos += 1;
        }
        let mut marker = pair[1];
        if marker == 0 {
            continue;
        }
        while marker == 0xff {
            marker = *b.get(pos)?;
            pos += 1;
        }
        if marker == 0xd9 {
            return size;
        }
        if (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let n = (u16::from_be_bytes([*b.get(pos)?, *b.get(pos + 1)?]) as usize).checked_sub(2)?;
        if marker == 0xda {
            return size;
        }
        pos += 2;
        let segment = b.get(pos..pos + n)?;
        pos += n;
        match marker {
            0xc0..=0xc2 => {
                if size.is_some() {
                    return None;
                }
                size = Some(sof_size(segment)?);
                if jfif {
                    return size;
                }
            }
            0xe0 if segment.len() >= 5 => jfif = &segment[..5] == b"JFIF\0",
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => {}
            _ => return None,
        }
    }
}

/// The frame size from an SOF segment of 1, 3 or 4 eight-bit components
/// with sampling factors the decoder supports.
fn sof_size(s: &[u8]) -> Option<(i64, i64)> {
    let components = match s.len() {
        9 => 1,
        15 => 3,
        18 => 4,
        _ => return None,
    };
    if s[0] != 8 || s[5] as usize != components {
        return None;
    }
    let mut sampling = [(0u8, 0u8); 4];
    for i in 0..components {
        let c = &s[6 + 3 * i..9 + 3 * i];
        if s[6..6 + 3 * i].chunks(3).any(|p| p[0] == c[0]) || c[2] > 3 {
            return None;
        }
        let (hv, h, v) = (c[1], c[1] >> 4, c[1] & 0x0f);
        if !(1..=4).contains(&h) || !(1..=4).contains(&v) || h == 3 || v == 3 {
            return None;
        }
        let supported = match (components, i) {
            (1, _) => true,
            (3, 0) => v != 4,
            (3, 1) => sampling[0].0 % h == 0 && sampling[0].1 % v == 0,
            (3, _) => sampling[1] == (h, v),
            (_, 0) => hv == 0x11 || hv == 0x22,
            (_, 1 | 2) => hv == 0x11,
            _ => sampling[0] == (h, v),
        };
        if !supported {
            return None;
        }
        sampling[i] = if components == 1 { (1, 1) } else { (h, v) };
    }
    let h = u16::from_be_bytes([s[1], s[2]]);
    let w = u16::from_be_bytes([s[3], s[4]]);
    Some((w as i64, h as i64))
}

/// The RIFF chunks up to the first VP8, VP8L or VP8X header. Each chunk
/// must fit in the RIFF length and be present in full before the next.
fn webp_size(b: &[u8]) -> Option<(i64, i64)> {
    let mut left = (le32(&b[4..8]) as usize).checked_sub(4)?;
    let mut pos = 12;
    loop {
        if left < 8 {
            return None;
        }
        left -= 8;
        let header = b.get(pos..pos + 8)?;
        let len = le32(&header[4..8]) as usize;
        if len > left {
            return None;
        }
        let start = pos + 8;
        let data = &b[start.min(b.len())..start.saturating_add(len).min(b.len())];
        match &header[..4] {
            b"VP8 " => {
                if data.len() < 10 || data[0] & 1 != 0 || data[3..6] != [0x9d, 0x01, 0x2a] {
                    return None;
                }
                let w = u16::from_le_bytes([data[6], data[7] & 0x3f]);
                let h = u16::from_le_bytes([data[8], data[9] & 0x3f]);
                return Some((w as i64, h as i64));
            }
            b"VP8L" => {
                if data.len() < 5 || data[0] != 0x2f {
                    return None;
                }
                let bits = le32(&data[1..5]);
                if bits >> 29 != 0 {
                    return None;
                }
                return Some((
                    (bits & 0x3fff) as i64 + 1,
                    ((bits >> 14) & 0x3fff) as i64 + 1,
                ));
            }
            b"VP8X" => {
                if len != 10 || data.len() < 10 {
                    return None;
                }
                let w = le32(&[data[4], data[5], data[6], 0]);
                let h = le32(&[data[7], data[8], data[9], 0]);
                return Some((w as i64 + 1, h as i64 + 1));
            }
            b"ALPH" => return None,
            _ => {}
        }
        if data.len() < len {
            return None;
        }
        left -= len;
        pos = start + len;
        if len % 2 == 1 {
            if left == 0 || b.len() <= pos {
                return None;
            }
            left -= 1;
            pos += 1;
        }
        if left == 0 {
            return None;
        }
    }
}
