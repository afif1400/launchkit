use std::collections::HashSet;

use super::is_example_file;
use crate::engine::go_trim_space;
use crate::engine::text::{contains, go_lower, go_re};
use regex::bytes::Regex;
use sha2::{Digest, Sha256};

const TOKEN: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";
const BASE64: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-+/";
const TOKEN_DOT: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-.";

#[derive(Clone, Copy)]
enum Edge {
    Free,
    Token { fixed: bool, class: &'static [u8] },
}

const OPEN: Edge = Edge::Token {
    fixed: false,
    class: TOKEN,
};
const FIXED: Edge = Edge::Token {
    fixed: true,
    class: TOKEN,
};

struct Rule {
    pattern: &'static str,
    label: &'static str,
    edge: Edge,
    accept: Option<fn(&[u8]) -> bool>,
}

const fn rule(pattern: &'static str, label: &'static str, edge: Edge) -> Rule {
    Rule {
        pattern,
        label,
        edge,
        accept: None,
    }
}

const GOOGLE_API_KEY: &str = "Google API key";
const AWS_SECRET: &str = "AWS Secret Access Key";
const URL_CREDENTIALS: &str = "Credentials in a URL";
const URL_CREDENTIALS_RE: &str = r#"\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|rediss?|amqps?|mssql|sqlserver|smtps?|s?ftp|ftps|https?)://([^\s:/@'"<>]+):([^\s@/'"<>]+)@([A-Za-z0-9.-]+)"#;

const RULES: &[Rule] = &[
    rule(r"sk_live_[a-zA-Z0-9]{24,}", "Stripe live key", OPEN),
    rule(r"sk_test_[a-zA-Z0-9]{24,}", "Stripe test key", OPEN),
    rule(r"rk_live_[a-zA-Z0-9]{24,}", "Stripe restricted key", OPEN),
    rule(
        r"rk_test_[a-zA-Z0-9]{24,}",
        "Stripe restricted test key",
        OPEN,
    ),
    rule(r"whsec_[a-zA-Z0-9]{32,}", "Stripe webhook secret", OPEN),
    rule(r"pdl_live_[a-zA-Z0-9]{32,}", "Paddle live API key", OPEN),
    rule(r"pdl_test_[a-zA-Z0-9]{32,}", "Paddle test API key", OPEN),
    rule(r"sqsp_[a-zA-Z0-9]{50,}", "LemonSqueezy API key", OPEN),
    rule(r"shpat_[a-fA-F0-9]{32}", "Shopify access token", FIXED),
    rule(r"sk-[a-zA-Z0-9]{48,}", "OpenAI API key", OPEN),
    rule(r"sk-proj-[a-zA-Z0-9_-]{48,}", "OpenAI project key", OPEN),
    rule(
        r"sk-svcacct-[a-zA-Z0-9_-]{48,}",
        "OpenAI service account key",
        OPEN,
    ),
    rule(r"sk-ant-[a-zA-Z0-9_-]{90,}", "Anthropic API key", OPEN),
    rule(
        r"AIza[0-9A-Za-z_-]{35}",
        GOOGLE_API_KEY,
        Edge::Token {
            fixed: true,
            class: BASE64,
        },
    ),
    rule(r"r8_[a-zA-Z0-9]{37}", "Replicate API token", FIXED),
    rule(r"hf_[a-zA-Z0-9]{34}", "Hugging Face API token", FIXED),
    rule(r"xai-[a-zA-Z0-9]{48,}", "Grok/xAI API key", OPEN),
    rule(r"pplx-[a-zA-Z0-9]{48,}", "Perplexity API key", OPEN),
    rule(r"AKIA[0-9A-Z]{16}", "AWS Access Key ID", FIXED),
    rule(r"ASIA[0-9A-Z]{16}", "AWS temporary Access Key ID", FIXED),
    rule(
        r#"(?i)aws.{0,20}secret.{0,20}['"][0-9a-zA-Z/+]{40}['"]"#,
        AWS_SECRET,
        Edge::Free,
    ),
    Rule {
        pattern: r"GOOG[0-9A-Z]{20,57}",
        label: "Google Cloud HMAC access ID",
        edge: Edge::Token {
            fixed: true,
            class: BASE64,
        },
        accept: Some(has_digit),
    },
    rule(r"dop_v1_[a-f0-9]{64}", "DigitalOcean access token", FIXED),
    rule(r"sbp_[a-zA-Z0-9]{40,}", "Supabase service key", OPEN),
    // A JWT only when its payload makes it a Supabase service-role key,
    // which bypasses row level security. Anon keys are public by design.
    Rule {
        pattern: r"eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{20,}",
        label: "Supabase service-role key",
        edge: Edge::Token {
            fixed: false,
            class: TOKEN_DOT,
        },
        accept: Some(is_supabase_service_role_jwt),
    },
    rule(r"xox[baprs]-[a-zA-Z0-9-]{10,}", "Slack token", OPEN),
    rule(
        r"xapp-[0-9]-[A-Za-z0-9]+-[0-9]+-[A-Za-z0-9]{32,}",
        "Slack app-level token",
        OPEN,
    ),
    rule(
        r"https://hooks\.slack\.com/services/T[A-Z0-9]+/B[A-Z0-9]+/[a-zA-Z0-9]+",
        "Slack webhook URL",
        Edge::Free,
    ),
    rule(
        r"[MN][A-Za-z0-9]{24}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27}",
        "Discord bot token",
        Edge::Token {
            fixed: true,
            class: TOKEN_DOT,
        },
    ),
    rule(
        r"SG\.[a-zA-Z0-9_-]{22}\.[a-zA-Z0-9_-]{43}",
        "SendGrid API key",
        FIXED,
    ),
    rule(r"key-[a-f0-9]{32}", "Mailgun API key", FIXED),
    rule(r"re_[a-zA-Z0-9]{32,}", "Resend API key", OPEN),
    rule(
        r"re_[a-zA-Z0-9]{8}_[a-zA-Z0-9]{20,}",
        "Resend API key",
        OPEN,
    ),
    rule(
        r"ghp_[a-zA-Z0-9]{36}",
        "GitHub personal access token",
        FIXED,
    ),
    rule(r"gho_[a-zA-Z0-9]{36}", "GitHub OAuth token", FIXED),
    rule(r"ghu_[a-zA-Z0-9]{36}", "GitHub user-to-server token", FIXED),
    rule(
        r"ghs_[a-zA-Z0-9]{36}",
        "GitHub server-to-server token",
        FIXED,
    ),
    rule(r"ghr_[a-zA-Z0-9]{36}", "GitHub refresh token", FIXED),
    rule(
        r"github_pat_[a-zA-Z0-9]{22}_[a-zA-Z0-9]{59}",
        "GitHub fine-grained PAT",
        FIXED,
    ),
    rule(
        r"glpat-[a-zA-Z0-9_-]{20,}",
        "GitLab personal access token",
        OPEN,
    ),
    rule(r"gldt-[a-zA-Z0-9_-]{20,}", "GitLab deploy token", OPEN),
    rule(r"npm_[a-zA-Z0-9]{36}", "npm access token", FIXED),
    rule(
        r"-----BEGIN (RSA |EC |DSA |OPENSSH )?PRIVATE KEY-----",
        "Private key",
        Edge::Free,
    ),
    rule(
        r"-----BEGIN PGP PRIVATE KEY BLOCK-----",
        "PGP private key",
        Edge::Free,
    ),
    rule(r"ya29\.[0-9A-Za-z_-]+", "Google OAuth access token", OPEN),
    Rule {
        pattern: URL_CREDENTIALS_RE,
        label: URL_CREDENTIALS,
        edge: Edge::Free,
        accept: Some(url_holds_real_credentials),
    },
];

#[derive(Debug, PartialEq)]
pub struct Hit {
    pub line: usize,
    pub label: &'static str,
    pub fingerprint: String,
    /// The type and a short hash, to tell keys apart in a report.
    pub name: String,
    /// A Google API key used from the browser (Maps, a Firebase web
    /// config), public by design and secured by referrer restrictions.
    pub browser: bool,
}

pub struct Rules(Vec<Regex>);

impl Rules {
    pub fn new() -> Rules {
        Rules(RULES.iter().map(|r| go_re(r.pattern)).collect())
    }
}

const BROWSER_HINTS: &[&str] = &[
    "maps.googleapis.com",
    "maps/api/js",
    "google.maps",
    "firebaseconfig",
    "authdomain",
];
const BROWSER_DIRS: &[&str] = &["/public/", "/static/", "/assets/", "/web/js/", "/wwwroot/"];

pub fn find_secrets(rules: &Rules, content: &[u8], name: &[u8], path: &[u8]) -> Vec<Hit> {
    let mut raw = Vec::new();
    for (i, re) in rules.0.iter().enumerate() {
        for m in re.find_iter(content) {
            raw.push((m.start(), i, m.end()));
        }
    }
    if raw.is_empty() {
        return Vec::new();
    }
    let lines = Lines::new(content);
    let mut raw: Vec<_> = raw
        .into_iter()
        .map(|(s, i, e)| (lines.of(s), i, s, e))
        .collect();
    raw.sort_by_key(|&(line, i, s, _)| (line, i, s));

    let example = is_example_file(name);
    let mut hits = Vec::new();
    let mut headers = Vec::new();
    let mut seen = (usize::MAX, HashSet::new());
    let mut browser_line = (usize::MAX, false);
    for (line, i, s, e) in raw {
        let m = &content[s..e];
        if !plausible(&RULES[i], content, s, e) {
            continue;
        }
        let fingerprint = fingerprint(m);
        if seen.0 != line {
            seen = (line, HashSet::new());
        }
        if !seen.1.insert(fingerprint.clone()) {
            continue;
        }
        let start = lines.start(line);
        if m.starts_with(b"-----BEGIN")
            && (example || !go_trim_space(&content[start..s]).is_empty())
        {
            headers.push((hits.len(), line, e - start));
        }
        let label = RULES[i].label;
        let hit = Hit {
            line: line + 1,
            label,
            fingerprint,
            name: String::new(),
            browser: label == GOOGLE_API_KEY && {
                if browser_line.0 != line {
                    browser_line = (line, is_browser_key(path, lines.text(line)));
                }
                browser_line.1
            },
        };
        hits.push((hit, s, e));
    }
    let drop: Vec<usize> = headers
        .into_iter()
        .filter(|&(_, line, col)| !key_material_follows(&lines, line, col))
        .map(|(hit, _, _)| hit)
        .collect();
    let mut i = 0;
    hits.retain(|_| {
        i += 1;
        drop.binary_search(&(i - 1)).is_err()
    });
    for (hit, s, e) in &mut hits {
        hit.name = short_name(hit, content, *s, *e);
    }
    hits.into_iter().map(|(hit, ..)| hit).collect()
}

struct Lines<'a> {
    content: &'a [u8],
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(content: &'a [u8]) -> Self {
        let mut starts = vec![0];
        starts.extend(
            content
                .iter()
                .enumerate()
                .filter(|&(i, &b)| b == b'\n' && i + 1 < content.len())
                .map(|(i, _)| i + 1),
        );
        Lines { content, starts }
    }

    fn of(&self, pos: usize) -> usize {
        self.starts.partition_point(|&s| s <= pos) - 1
    }

    fn start(&self, line: usize) -> usize {
        self.starts[line]
    }

    fn count(&self) -> usize {
        self.starts.len()
    }

    fn text(&self, line: usize) -> &'a [u8] {
        let end = self
            .starts
            .get(line + 1)
            .map_or(self.content.len(), |&next| next);
        let text = &self.content[self.starts[line]..end];
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        text.strip_suffix(b"\r").unwrap_or(text)
    }
}

fn plausible(rule: &Rule, content: &[u8], start: usize, end: usize) -> bool {
    let m = &content[start..end];
    if rule.accept.is_some_and(|accept| !accept(m)) {
        return false;
    }
    let Edge::Token { fixed, class } = rule.edge else {
        return true;
    };
    if start > 0 && class.contains(&content[start - 1]) {
        return false;
    }
    if fixed && end < content.len() && class.contains(&content[end]) {
        return false;
    }
    !looks_like_placeholder(m)
}

fn fingerprint(m: &[u8]) -> String {
    let sum = Sha256::digest(m);
    let mut out = String::from("sha256:");
    for b in sum {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// The type and a short hash of what makes this key itself: not the code
/// around it, so a formatter does not make it a new finding.
fn short_name(hit: &Hit, content: &[u8], start: usize, end: usize) -> String {
    let label = hit.label;
    // Each search below ends at the next key, so the file is read once.
    let (m, rest) = (&content[start..end], &content[end..]);
    let hash = if label == URL_CREDENTIALS {
        let next = find(rest, b"://").unwrap_or(rest.len());
        fingerprint(&url_without_password(m, &content[start..end + next]))
    } else if label == AWS_SECRET {
        // The match ends in the quoted 40 characters.
        fingerprint(&m[m.len() - 41..m.len() - 1])
    } else if m.starts_with(b"-----BEGIN") {
        let body = find(rest, b"-----").map_or(&rest[..0], |i| &rest[..i]);
        let body = body.iter().filter(|b| !b.is_ascii_whitespace());
        fingerprint(&m.iter().chain(body).copied().collect::<Vec<_>>())
    } else {
        hit.fingerprint.clone()
    };
    format!("{label} {}", &hash[.."sha256:".len() + 12])
}

/// The URL `rest` starts with, up to its query. People choose passwords, and
/// a weak one could be guessed from its hash in a shared report, so all from
/// the user name to the last `@` is left out.
fn url_without_password(m: &[u8], rest: &[u8]) -> Vec<u8> {
    let ends = |b: &u8| b.is_ascii_whitespace() || b"'\"<>`\\".contains(b);
    let url = &rest[..rest.iter().position(ends).unwrap_or(rest.len())];
    let user = find(m, b"://").map_or(0, |i| i + 3);
    let user = user + m[user..].iter().position(|&b| b == b':').unwrap_or(0);
    let at = url.iter().rposition(|&b| b == b'@').unwrap_or(url.len());
    let site = url[at..].split(|b| b"?#".contains(b)).next();
    [&url[..user], site.unwrap_or_default()].concat()
}

fn find(text: &[u8], part: &[u8]) -> Option<usize> {
    text.windows(part.len()).position(|w| w == part)
}

const PLACEHOLDER_WORDS: &[&str] = &[
    "example",
    "placeholder",
    "changeme",
    "your",
    "dummy",
    "redacted",
    "sample",
    "fake",
    "xxxx",
    "0000000",
    "1234567",
    "abcdef",
];

fn looks_like_placeholder(m: &[u8]) -> bool {
    let lower = go_lower(m);
    if PLACEHOLDER_WORDS
        .iter()
        .any(|w| contains(&lower, w.as_bytes()))
    {
        return true;
    }
    let body = m
        .split(|b| !b.is_ascii_alphanumeric())
        .fold(
            &b""[..],
            |best, run| {
                if run.len() > best.len() {
                    run
                } else {
                    best
                }
            },
        );
    if body.len() < 16 {
        return false;
    }
    let mut distinct = [false; 128];
    body.iter().for_each(|&b| distinct[b as usize] = true);
    distinct.iter().filter(|&&d| d).count() < 6
}

fn has_digit(m: &[u8]) -> bool {
    m.iter().any(u8::is_ascii_digit)
}

fn is_browser_key(path: &[u8], line: &[u8]) -> bool {
    let lower = go_lower(line);
    BROWSER_HINTS.iter().any(|h| contains(&lower, h.as_bytes()))
        || BROWSER_DIRS.iter().any(|d| contains(path, d.as_bytes()))
}

fn key_material_follows(lines: &Lines, line: usize, col: usize) -> bool {
    let mut text = lines.text(line)[col..].to_vec();
    for i in line + 1..lines.count().min(line + 6) {
        text.push(b'\n');
        text.extend_from_slice(lines.text(i));
    }
    let mut unescaped = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\\' && matches!(text.get(i + 1), Some(b'r' | b'n')) {
            unescaped.push(b'\n');
            i += 2;
        } else {
            unescaped.push(text[i]);
            i += 1;
        }
    }
    for seg in unescaped.split(|&b| b == b'\n') {
        let mut seg = go_trim_space(seg);
        while let [b'"' | b'\'' | b',' | b'\\', rest @ ..] = seg {
            seg = rest;
        }
        while let [rest @ .., b'"' | b'\'' | b',' | b'\\'] = seg {
            seg = rest;
        }
        if seg.starts_with(b"-----END") {
            return false;
        }
        let base64 = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
        if seg.len() < 40 || !seg.iter().all(base64) {
            continue;
        }
        let mut distinct = [false; 128];
        seg.iter().for_each(|&b| distinct[b as usize] = true);
        if distinct.iter().filter(|&&d| d).count() >= 16 {
            return true;
        }
    }
    false
}

const URL_PLACEHOLDER_PASSWORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "changeme",
    "example",
    "placeholder",
    "your",
    "xxx",
    "token",
    "apikey",
    "api_key",
    "redacted",
    "dummy",
    "fake",
    "test",
    "demo",
    "admin",
    "root",
    "qwerty",
    "letmein",
    "hunter",
];

const URL_LOCAL_HOST_SUFFIXES: &[&str] = &[
    ".local",
    ".localhost",
    ".test",
    ".internal",
    ".example",
    ".invalid",
    ".lan",
    "example.com",
    "example.org",
    "example.net",
];

fn url_holds_real_credentials(m: &[u8]) -> bool {
    thread_local! {
        static RE: Regex = go_re(URL_CREDENTIALS_RE);
    }
    let Some((user, pass, host)) = RE.with(|re| {
        re.captures(m)
            .map(|c| (c[1].to_vec(), c[2].to_vec(), c[3].to_vec()))
    }) else {
        return false;
    };
    let mut host = &host[..];
    while let [b'.' | b'-', rest @ ..] = host {
        host = rest;
    }
    while let [rest @ .., b'.' | b'-'] = host {
        host = rest;
    }
    let host = host.to_ascii_lowercase();
    if [&user[..], &pass[..]]
        .concat()
        .iter()
        .any(|b| b"${}*[]()#".contains(b))
        || contains(&pass, b"%s")
        || contains(&pass, b"%d")
    {
        return false;
    }
    let lower_pass = go_lower(&pass);
    if pass.len() < 6 || lower_pass == go_lower(&user) {
        return false;
    }
    let plain: Vec<u8> = lower_pass
        .iter()
        .map(|&b| match b {
            b'0' => b'o',
            b'1' => b'i',
            b'3' => b'e',
            b'4' | b'@' => b'a',
            b'5' => b's',
            b'7' => b't',
            b => b,
        })
        .collect();
    if URL_PLACEHOLDER_PASSWORDS
        .iter()
        .any(|w| contains(&lower_pass, w.as_bytes()) || contains(&plain, w.as_bytes()))
    {
        return false;
    }
    if looks_like_placeholder(&pass) {
        return false;
    }
    if !host.contains(&b'.') || is_private_ipv4(&host) {
        return false;
    }
    !URL_LOCAL_HOST_SUFFIXES
        .iter()
        .any(|s| host.ends_with(s.as_bytes()))
}

fn is_private_ipv4(host: &[u8]) -> bool {
    let parts: Vec<&[u8]> = host.split(|&b| b == b'.').collect();
    let dotted_quad = parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.iter().all(u8::is_ascii_digit));
    if !dotted_quad {
        return false;
    }
    if ["10.", "127.", "192.168.", "169.254.", "0."]
        .iter()
        .any(|p| host.starts_with(p.as_bytes()))
    {
        return true;
    }
    parts[0] == b"172" && parts[1].len() == 2 && (&b"16"[..]..=&b"31"[..]).contains(&parts[1])
}

/// The key every `supabase start` prints (issuer "supabase-demo") is public.
fn is_supabase_service_role_jwt(token: &[u8]) -> bool {
    let parts: Vec<&[u8]> = token.split(|&b| b == b'.').collect();
    if parts.len() != 3 {
        return false;
    }
    let mut payload = parts[1];
    while let [rest @ .., b'='] = payload {
        payload = rest;
    }
    let Some(payload) = base64_url_decode(payload) else {
        return false;
    };
    if nesting(&payload) > MAX_JSON_NESTING {
        return false;
    }
    let Ok(claims) = serde_json::from_str::<Claims>(&String::from_utf8_lossy(&payload)) else {
        return false;
    };
    claims.role == Claim::Text("service_role".into())
        && claims.iss != Claim::Text("supabase-demo".into())
}

const MAX_JSON_NESTING: usize = 10_000;

fn nesting(json: &[u8]) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0usize, 0, false, false);
    for &b in json {
        match (in_string, escaped, b) {
            (true, true, _) => escaped = false,
            (true, false, b'\\') => escaped = true,
            (true, false, b'"') | (false, _, b'"') => in_string = !in_string,
            (false, _, b'{' | b'[') => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            (false, _, b'}' | b']') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

fn base64_url_decode(s: &[u8]) -> Option<Vec<u8>> {
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[derive(Debug, Default, PartialEq)]
enum Claim {
    #[default]
    Unset,
    Text(String),
    Unpaired,
}

#[derive(Default)]
struct Claims {
    role: Claim,
    iss: Claim,
}

impl<'de> serde::Deserialize<'de> for Claims {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = Claims;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }

            fn visit_unit<E>(self) -> Result<Claims, E> {
                Ok(Claims::default())
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Claims, A::Error> {
                let mut claims = Claims::default();
                while let Some(Key(key)) = map.next_key()? {
                    let slot = match fold_name(&String::from_utf8_lossy(&key)).as_str() {
                        "ROLE" => &mut claims.role,
                        "ISS" => &mut claims.iss,
                        _ => {
                            map.next_value::<serde::de::IgnoredAny>()?;
                            continue;
                        }
                    };
                    let raw = map.next_value::<&serde_json::value::RawValue>()?.get();
                    if raw == "null" {
                        continue;
                    }
                    if !raw.starts_with('"') {
                        return Err(serde::de::Error::custom("not a string"));
                    }
                    *slot =
                        serde_json::from_str::<String>(raw).map_or(Claim::Unpaired, Claim::Text);
                }
                Ok(claims)
            }
        }
        d.deserialize_option(OptionVisit(Visit))
    }
}

struct Key(Vec<u8>);

impl<'de> serde::Deserialize<'de> for Key {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit;
        impl serde::de::Visitor<'_> for Visit {
            type Value = Key;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a key")
            }

            fn visit_bytes<E>(self, v: &[u8]) -> Result<Key, E> {
                Ok(Key(v.to_vec()))
            }

            fn visit_str<E>(self, v: &str) -> Result<Key, E> {
                Ok(Key(v.as_bytes().to_vec()))
            }
        }
        d.deserialize_bytes(Visit)
    }
}

struct OptionVisit<V>(V);

impl<'de, V: serde::de::Visitor<'de, Value = Claims>> serde::de::Visitor<'de> for OptionVisit<V> {
    type Value = Claims;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.expecting(f)
    }

    fn visit_none<E>(self) -> Result<Claims, E> {
        Ok(Claims::default())
    }

    fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Claims, D::Error> {
        d.deserialize_map(self.0)
    }
}

fn fold_name(key: &str) -> String {
    key.chars()
        .map(|c| match c {
            '\u{17F}' => 'S',
            '\u{212A}' => 'K',
            c => c.to_ascii_uppercase(),
        })
        .collect()
}
