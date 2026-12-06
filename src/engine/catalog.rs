pub const CHECK_IDS: &[&str] = &[
    "seo_meta",
    "canonical",
    "structured_data",
    "index_now",
    "og_twitter",
    "viewport",
    "lang",
    "security_headers",
    "ssl",
    "www_redirect",
    "email_auth",
    "secrets",
    "env_parity",
    "health_endpoint",
    "vulnerability",
    "debug_statements",
    "error_pages",
    "image_optimization",
    "legal_pages",
    "favicon",
    "robots_txt",
    "sitemap",
    "llms_txt",
    "ads_txt",
    "humans_txt",
    "license",
];

pub const SERVICE_IDS: &[&str] = &[
    "stripe",
    "paypal",
    "braintree",
    "paddle",
    "lemonsqueezy",
    "sentry",
    "bugsnag",
    "rollbar",
    "honeybadger",
    "datadog",
    "newrelic",
    "logrocket",
    "postmark",
    "sendgrid",
    "mailgun",
    "aws_ses",
    "resend",
    "mailchimp",
    "convertkit",
    "beehiiv",
    "aweber",
    "activecampaign",
    "campaignmonitor",
    "drip",
    "klaviyo",
    "buttondown",
    "plausible",
    "fathom",
    "umami",
    "google_analytics",
    "fullres",
    "datafast",
    "posthog",
    "mixpanel",
    "amplitude",
    "segment",
    "hotjar",
    "auth0",
    "clerk",
    "workos",
    "firebase",
    "supabase",
    "twilio",
    "slack",
    "discord",
    "intercom",
    "crisp",
    "redis",
    "sidekiq",
    "rabbitmq",
    "elasticsearch",
    "convex",
    "aws_s3",
    "cloudinary",
    "cloudflare",
    "algolia",
    "openai",
    "anthropic",
    "google_ai",
    "mistral",
    "cohere",
    "replicate",
    "huggingface",
    "grok",
    "perplexity",
    "together_ai",
    "indexnow",
    "cookieconsent",
    "cookiebot",
    "onetrust",
    "termly",
    "cookieyes",
    "iubenda",
];

const RENAMES: &[(&str, &str)] = &[
    ("seoMeta", "seo_meta"),
    ("ogTwitter", "og_twitter"),
    ("securityHeaders", "security_headers"),
    ("envParity", "env_parity"),
    ("healthEndpoint", "health_endpoint"),
    ("robotsTxt", "robots_txt"),
    ("llmsTxt", "llms_txt"),
    ("adsTxt", "ads_txt"),
    ("humansTxt", "humans_txt"),
    ("indexNow", "index_now"),
];

pub fn is_check(id: &str) -> bool {
    CHECK_IDS.contains(&id)
}

pub fn is_service(id: &str) -> bool {
    SERVICE_IDS.contains(&id)
}

pub fn canonical(id: &str) -> &str {
    if id == "indexnow" {
        "index_now"
    } else {
        id
    }
}

pub fn renamed(id: &str) -> Option<&'static str> {
    RENAMES
        .iter()
        .find(|(old, _)| *old == id)
        .map(|(_, current)| *current)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenamedId {
    pub old: String,
    pub current: &'static str,
    pub place: &'static str,
}

pub fn find_renamed<'a>(
    place: &'static str,
    ids: impl IntoIterator<Item = &'a str>,
) -> Vec<RenamedId> {
    let mut found: Vec<RenamedId> = Vec::new();
    for id in ids {
        if let Some(current) = renamed(id) {
            if !found.iter().any(|r| r.old == id) {
                found.push(RenamedId {
                    old: id.to_string(),
                    current,
                    place,
                });
            }
        }
    }
    found
}

pub fn renamed_ids_message(ids: &[RenamedId]) -> String {
    let lines: Vec<String> = ids
        .iter()
        .map(|r| {
            let fix = if r.place == "ignore" {
                format!(
                    "run 'preflight ignore {}' to update the ignore list",
                    r.current
                )
            } else {
                format!("use {} {}", r.place, r.current)
            };
            format!(
                "unknown check ID {} in {}: renamed to {} in v0.22.0; {fix}",
                super::go_quote(&r.old),
                r.place,
                super::go_quote(r.current)
            )
        })
        .collect();
    if let [line] = lines.as_slice() {
        return line.clone();
    }
    format!(
        "pre-1.0 check IDs are not accepted:\n  {}",
        lines.join("\n  ")
    )
}

const MAX_SUGGEST_EDITS: usize = 2;

pub fn suggest(id: &[u8]) -> Option<&'static str> {
    nearest(id, CHECK_IDS.iter().chain(SERVICE_IDS).copied())
}

/// The candidate within two edits of `word`, ignoring case.
pub fn nearest<'a>(word: &[u8], candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let lower = super::go_to_lower(word);
    let mut best = None;
    let mut best_distance = MAX_SUGGEST_EDITS + 1;
    for candidate in candidates {
        let candidate_lower = super::go_to_lower(candidate);
        if lower.len().abs_diff(candidate_lower.len()) >= best_distance {
            continue;
        }
        let distance = edit_distance(lower.as_bytes(), candidate_lower.as_bytes());
        if distance < best_distance {
            best = Some(candidate);
            best_distance = distance;
        }
    }
    best
}

fn edit_distance(a: &[u8], b: &[u8]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}
