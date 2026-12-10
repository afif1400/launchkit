//! Stripe: the API keys in the project's env files, Stripe set up in code
//! or declared as a dependency, and a route at the configured webhook URL.

use std::ffi::OsString;
use std::path::Path;

use super::{CheckResult, Context, Severity};
use crate::engine::http::Client;
use crate::engine::page::scan_client;
use crate::engine::services::{
    manifest_dependencies, Evidence, LiveProbe, ServiceEntry, ServiceScan, Shape,
};
use crate::engine::text::{go_re, trim_space};
use crate::engine::walk::read_source_file;
use crate::engine::{go_to_lower, GoString};

const ID: &str = "stripe";
const TITLE: &str = "Stripe";

const SECRET_KEYS: [&str; 3] = ["STRIPE_SECRET_KEY", "STRIPE_SECRET", "STRIPE_API_KEY"];
const PUBLISHABLE_KEYS: [&str; 3] = ["STRIPE_PUBLISHABLE_KEY", "STRIPE_KEY", "STRIPE_PUBLIC_KEY"];
const WEBHOOK_SECRET: [&str; 1] = ["STRIPE_WEBHOOK_SECRET"];

/// What a GET to the webhook URL said. Nothing is posted: a webhook route
/// accepts only signed POSTs, so any answer but 404 is the route existing.
#[derive(Debug, PartialEq)]
pub enum Webhook {
    Reachable,
    /// 404: no route there.
    Missing,
    /// No response at all: the host is down, the name does not resolve, or
    /// the address is refused.
    Unreachable,
}

pub fn run(ctx: &Context) -> CheckResult {
    let declared = ctx
        .config
        .services
        .get(&GoString::from(ID))
        .is_some_and(|s| s.declared);
    if !declared {
        let mut r = result(false, "Stripe not declared, skipping".into(), Vec::new());
        r.severity = Severity::Info;
        r.skipped = true;
        return r;
    }
    let root = ctx.root;
    let (secret, secret_file) = env_key(root, &SECRET_KEYS);
    let (publishable, _) = env_key(root, &PUBLISHABLE_KEYS);
    let (webhook_secret, _) = env_key(root, &WEBHOOK_SECRET);
    let (mut issues, mut suggestions): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    if secret == EnvKey::Missing {
        issues.push("STRIPE_SECRET_KEY not found in env files".into());
        suggestions.push(
            "Set STRIPE_SECRET_KEY in your application environment, or document it in .env.example"
                .into(),
        );
    }
    let initialized = init_found(ctx);
    if !initialized {
        issues.push("Stripe initialization not found".into());
        suggestions.push("Ensure Stripe is initialized in your application".into());
    }
    let mut live_probe = LiveProbe::NoUrl;
    let mut webhook_note = "";
    let webhook = ctx.config.checks.stripe_webhook.block();
    if let Some(cfg) = webhook.filter(|c| !c.url.is_empty()) {
        let url = text(&cfg.url);
        match probe_webhook(&scan_client(&ctx.config.urls), &url) {
            Webhook::Reachable => {
                live_probe = LiveProbe::EndpointReachable;
                webhook_note = ", webhook endpoint reachable";
            }
            Webhook::Missing => {
                live_probe = LiveProbe::EndpointMissing;
                issues.push("webhook URL returns 404".into());
                suggestions.push(format!("Check the route for {url} is deployed"));
            }
            Webhook::Unreachable => {
                live_probe = LiveProbe::Unavailable;
                issues.push("webhook URL unreachable".into());
                suggestions.push(format!("Check that {url} resolves and accepts connections"));
            }
        }
    }
    let evidence = match secret {
        EnvKey::Set => Some(Evidence::ConfiguredLocally),
        EnvKey::Documented => Some(Evidence::Documented),
        EnvKey::Missing => initialized.then_some(Evidence::Source),
    };
    let mut r = if issues.is_empty() {
        let mut message = match secret {
            EnvKey::Documented => format!(
                "Stripe integration found, STRIPE_SECRET_KEY documented in {} (no value set locally, so it is not verified)",
                text(secret_file.as_encoded_bytes())
            ),
            _ => "Stripe integration found with nonempty local key values (authentication not verified)".into(),
        };
        message += if webhook_secret == EnvKey::Missing {
            " (webhook secret not found, needed for webhooks)"
        } else {
            ", webhook secret present"
        };
        // The publishable key only matters for Stripe.js in the browser; a
        // Checkout-only server app never needs it.
        if publishable == EnvKey::Missing {
            message += ", no publishable key (only needed for Stripe.js)";
        }
        message += webhook_note;
        result(true, message, Vec::new())
    } else {
        result(false, issues.join("; "), suggestions)
    };
    r.live_probe = Some(live_probe);
    r.evidence_level = evidence;
    r
}

/// Asks the webhook URL with a GET.
pub fn probe_webhook(client: &Client, url: &str) -> Webhook {
    match client.get(url) {
        Err(_) => Webhook::Unreachable,
        Ok(response) if response.status == 404 => Webhook::Missing,
        Ok(_) => Webhook::Reachable,
    }
}

/// Stripe set up in code, across the languages with an official SDK.
const CODE: &[&str] = &[
    r"\bStripe\.api_key\b",
    r"\bstripe\.(?:Key|api_key)\b",
    r"\bnew Stripe\(",
    r"\bStripe\(",
    r"\bstripe\.setApiKey\b",
    r"\\Stripe\\StripeClient|\bStripe::",
    r"\bLaravel\\Cashier\b|\bCashier::",
    r"\bSTRIPE_(?:SECRET_KEY|SECRET|API_KEY)\b",
    r#"from\s+["']stripe["']|require\s*\(\s*["']stripe["']\)"#,
];

/// Stripe's source search: the code patterns over source files only, with
/// `#` comments stripped only in Ruby and Python, the way Sentry's runs.
static SEARCH: [ServiceEntry; 1] = [ServiceEntry {
    id: ID,
    title: TITLE,
    shape: Shape::Sentry {
        files: &[],
        manifest: &[],
    },
    env: &[],
    live: None,
    code: CODE,
    deps: &[],
    signal_env: &[],
    code_found: "",
    not_found: "",
    not_found_suggestions: &[],
}];

/// Stripe declared in a manifest, by manifest. One list for all of them
/// would let a bare "stripe" match the prose of a package.json description.
const DEPENDENCIES: [(&str, &[&str]); 8] = [
    ("Gemfile.lock", &[r"(?m)^\s+stripe \("]),
    (
        "composer.json",
        &[r#""stripe/stripe-php""#, r#""laravel/cashier""#],
    ),
    ("package.json", &[r#""(?:stripe|@stripe/[\w-]+)"\s*:"#]),
    ("Gemfile", &[r#"gem ['"](?:stripe|pay|stripe-rails)['"]"#]),
    (
        "requirements.txt",
        &[r"(?im)^\s*(?:stripe|dj-stripe)\s*(?:[=<>~!\[;]|$)"],
    ),
    (
        "pyproject.toml",
        &[
            r#"(?im)["']stripe\s*(?:[=<>~!\[]|["'])"#,
            r"(?im)^\s*stripe\s*=",
        ],
    ),
    ("Pipfile", &[r"(?im)^\s*stripe\s*="]),
    ("go.mod", &[r"github\.com/stripe/stripe-go"]),
];

/// Whether a manifest's dependency list declares Stripe, or the source
/// sets it up outside comments: `// TODO: call Stripe() here` does not.
fn init_found(ctx: &Context) -> bool {
    let declared = DEPENDENCIES.iter().any(|(name, patterns)| {
        read_source_file(&ctx.root.join(name)).is_ok_and(|content| {
            let deps = manifest_dependencies(name, &content);
            patterns.iter().any(|p| go_re(p).is_match(&deps))
        })
    });
    declared
        || ServiceScan::new(ctx.root, ctx.config, &ctx.tracked, None, &SEARCH)
            .code_match(&SEARCH[0])
            .is_ok()
}

/// How far a project's env files establish a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EnvKey {
    Missing,
    /// Named in an example file, or with an empty or placeholder value.
    Documented,
    /// A real env file assigns a meaningful value.
    Set,
}

const EXAMPLE_ENV_MARKERS: &[&str] = &["example", "sample", "template", "dist", "defaults"];

// ponytail: services.rs has the same env reading behind a prefix matcher;
// share one that takes any name matcher when both can change together.
/// The strongest status any root env file gives one of `names`, and the
/// file that gave it.
fn env_key(root: &Path, names: &[&str]) -> (EnvKey, OsString) {
    let (real, examples) = project_env_files(root);
    let mut best = (EnvKey::Missing, OsString::new());
    for name in real {
        match env_file_status(&root.join(&name), false, names) {
            EnvKey::Set => return (EnvKey::Set, name),
            EnvKey::Documented if best.0 == EnvKey::Missing => best = (EnvKey::Documented, name),
            _ => {}
        }
    }
    for name in examples {
        if best.0 == EnvKey::Missing
            && env_file_status(&root.join(&name), true, names) != EnvKey::Missing
        {
            best = (EnvKey::Documented, name);
        }
    }
    best
}

/// The regular files at the root named `.env` or `.env.*`, split into real
/// ones and examples, each in name order.
fn project_env_files(root: &Path) -> (Vec<OsString>, Vec<OsString>) {
    let Ok(dir) = std::fs::read_dir(root) else {
        return (Vec::new(), Vec::new());
    };
    let mut names: Vec<OsString> = dir
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name())
        .filter(|n| n == ".env" || n.as_encoded_bytes().starts_with(b".env."))
        .collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    names.into_iter().partition(|n| {
        !go_to_lower(n.as_encoded_bytes())
            .split('.')
            .any(|part| EXAMPLE_ENV_MARKERS.contains(&part))
    })
}

/// One env file's status for `names`. In an example file every value is
/// a sample, so a matching name only documents the key.
fn env_file_status(path: &Path, example: bool, names: &[&str]) -> EnvKey {
    let Ok(content) = read_source_file(path) else {
        return EnvKey::Missing;
    };
    let mut status = EnvKey::Missing;
    for line in content.split(|&b| b == b'\n') {
        let Some((name, value)) = env_assignment(line) else {
            continue;
        };
        if !names.iter().any(|n| n.as_bytes() == name) {
            continue;
        }
        if !example && meaningful_env_value(value) {
            return EnvKey::Set;
        }
        status = EnvKey::Documented;
    }
    status
}

/// `NAME=value`, with `export`, framework public prefixes and quotes
/// removed. The name is uppercased.
fn env_assignment(line: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let line = trim_space(
        trim_space(line)
            .strip_prefix(b"export ")
            .unwrap_or(trim_space(line)),
    );
    if line.starts_with(b"#") {
        return None;
    }
    let eq = line.iter().position(|&b| b == b'=')?;
    let mut name = go_upper(trim_space(&line[..eq]));
    for p in ["NEXT_PUBLIC_", "VITE_", "REACT_APP_", "PUBLIC_"] {
        if let Some(rest) = name.strip_prefix(p.as_bytes()) {
            name = rest.to_vec();
        }
    }
    let mut value = trim_space(&line[eq + 1..]);
    match value.first() {
        Some(&q @ (b'"' | b'\'')) => {
            let end = value[1..].iter().position(|&b| b == q)?;
            value = &value[1..end + 1];
        }
        _ => {
            if let Some(i) = value.windows(2).position(|w| w == b" #") {
                value = trim_space(&value[..i]);
            }
        }
    }
    (!name.is_empty()).then_some((name, value))
}

/// Each character's simple uppercase, and U+FFFD for each byte that is not
/// valid UTF-8.
fn go_upper(s: &[u8]) -> Vec<u8> {
    if s.is_ascii() {
        return s.to_ascii_uppercase();
    }
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        for c in chunk.valid().chars() {
            let mut upper = c.to_uppercase();
            out.push(if upper.len() == 1 {
                upper.next().unwrap_or(c)
            } else {
                c
            });
        }
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out.into_bytes()
}

fn meaningful_env_value(value: &[u8]) -> bool {
    let lower = go_to_lower(trim_space(value));
    !lower.is_empty()
        && ![
            "your_",
            "your-",
            "placeholder",
            "changeme",
            "replace_me",
            "${",
        ]
        .iter()
        .any(|hint| lower.contains(hint))
}

/// Config text as message text: one U+FFFD per byte that is not UTF-8.
fn text(s: &[u8]) -> String {
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

fn result(passed: bool, message: String, suggestions: Vec<String>) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed,
        skipped: false,
        inconclusive: false,
        severity: if passed {
            Severity::Info
        } else {
            Severity::Warn
        },
        message,
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: suggestions.into_iter().map(Into::into).collect(),
    }
}
