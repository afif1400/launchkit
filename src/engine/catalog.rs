/// A core check, as Go's `catalog.Checks` lists it.
pub struct CoreCheck {
    pub id: &'static str,
    pub category: &'static str,
    pub opt_in: bool,
}

/// Go's `catalog.Checks`, in its order, which `core_coverage` follows.
pub const CHECKS: &[CoreCheck] = &[
    CoreCheck {
        id: "seo_meta",
        category: "SEO",
        opt_in: false,
    },
    CoreCheck {
        id: "canonical",
        category: "SEO",
        opt_in: false,
    },
    CoreCheck {
        id: "structured_data",
        category: "SEO",
        opt_in: false,
    },
    CoreCheck {
        id: "index_now",
        category: "INDEXNOW",
        opt_in: true,
    },
    CoreCheck {
        id: "og_twitter",
        category: "SOCIAL",
        opt_in: false,
    },
    CoreCheck {
        id: "viewport",
        category: "MOBILE",
        opt_in: false,
    },
    CoreCheck {
        id: "lang",
        category: "LANG",
        opt_in: false,
    },
    CoreCheck {
        id: "security_headers",
        category: "SECURITY",
        opt_in: false,
    },
    CoreCheck {
        id: "ssl",
        category: "SSL",
        opt_in: false,
    },
    CoreCheck {
        id: "www_redirect",
        category: "INFRA",
        opt_in: false,
    },
    CoreCheck {
        id: "email_auth",
        category: "EMAIL",
        opt_in: true,
    },
    CoreCheck {
        id: "secrets",
        category: "SECRETS",
        opt_in: true,
    },
    CoreCheck {
        id: "env_parity",
        category: "ENV",
        opt_in: true,
    },
    CoreCheck {
        id: "health_endpoint",
        category: "HEALTH",
        opt_in: false,
    },
    CoreCheck {
        id: "vulnerability",
        category: "DEPS",
        opt_in: false,
    },
    CoreCheck {
        id: "debug_statements",
        category: "DEBUG",
        opt_in: false,
    },
    CoreCheck {
        id: "error_pages",
        category: "PAGES",
        opt_in: false,
    },
    CoreCheck {
        id: "image_optimization",
        category: "PERF",
        opt_in: false,
    },
    CoreCheck {
        id: "legal_pages",
        category: "LEGAL",
        opt_in: false,
    },
    CoreCheck {
        id: "favicon",
        category: "ICONS",
        opt_in: false,
    },
    CoreCheck {
        id: "robots_txt",
        category: "FILES",
        opt_in: false,
    },
    CoreCheck {
        id: "sitemap",
        category: "FILES",
        opt_in: false,
    },
    CoreCheck {
        id: "llms_txt",
        category: "FILES",
        opt_in: false,
    },
    CoreCheck {
        id: "ads_txt",
        category: "FILES",
        opt_in: true,
    },
    CoreCheck {
        id: "humans_txt",
        category: "FILES",
        opt_in: true,
    },
    CoreCheck {
        id: "license",
        category: "LICENSE",
        opt_in: true,
    },
];

/// Go's `catalog.Services` as (ID, category), in detection and report order.
pub const SERVICES: &[(&str, &str)] = &[
    ("stripe", "PAYMENTS"),
    ("paypal", "PAYMENTS"),
    ("braintree", "PAYMENTS"),
    ("paddle", "PAYMENTS"),
    ("lemonsqueezy", "PAYMENTS"),
    ("sentry", "ERRORS"),
    ("bugsnag", "ERRORS"),
    ("rollbar", "ERRORS"),
    ("honeybadger", "ERRORS"),
    ("datadog", "ERRORS"),
    ("newrelic", "ERRORS"),
    ("logrocket", "ERRORS"),
    ("postmark", "EMAIL"),
    ("sendgrid", "EMAIL"),
    ("mailgun", "EMAIL"),
    ("aws_ses", "EMAIL"),
    ("resend", "EMAIL"),
    ("mailchimp", "EMAIL"),
    ("convertkit", "EMAIL"),
    ("beehiiv", "EMAIL"),
    ("aweber", "EMAIL"),
    ("activecampaign", "EMAIL"),
    ("campaignmonitor", "EMAIL"),
    ("drip", "EMAIL"),
    ("klaviyo", "EMAIL"),
    ("buttondown", "EMAIL"),
    ("plausible", "ANALYTICS"),
    ("fathom", "ANALYTICS"),
    ("umami", "ANALYTICS"),
    ("google_analytics", "ANALYTICS"),
    ("fullres", "ANALYTICS"),
    ("datafast", "ANALYTICS"),
    ("posthog", "ANALYTICS"),
    ("mixpanel", "ANALYTICS"),
    ("amplitude", "ANALYTICS"),
    ("segment", "ANALYTICS"),
    ("hotjar", "ANALYTICS"),
    ("auth0", "AUTH"),
    ("clerk", "AUTH"),
    ("workos", "AUTH"),
    ("firebase", "AUTH"),
    ("supabase", "AUTH"),
    ("twilio", "NOTIFY"),
    ("slack", "NOTIFY"),
    ("discord", "NOTIFY"),
    ("intercom", "CHAT"),
    ("crisp", "CHAT"),
    ("redis", "INFRA"),
    ("sidekiq", "JOBS"),
    ("rabbitmq", "JOBS"),
    ("elasticsearch", "SEARCH"),
    ("convex", "INFRA"),
    ("aws_s3", "STORAGE"),
    ("cloudinary", "STORAGE"),
    ("cloudflare", "INFRA"),
    ("algolia", "SEARCH"),
    ("openai", "AI"),
    ("anthropic", "AI"),
    ("google_ai", "AI"),
    ("mistral", "AI"),
    ("cohere", "AI"),
    ("replicate", "AI"),
    ("huggingface", "AI"),
    ("grok", "AI"),
    ("perplexity", "AI"),
    ("together_ai", "AI"),
    ("indexnow", "INDEXNOW"),
    ("cookieconsent", "LEGAL"),
    ("cookiebot", "LEGAL"),
    ("onetrust", "LEGAL"),
    ("termly", "LEGAL"),
    ("cookieyes", "LEGAL"),
    ("iubenda", "LEGAL"),
];

const CATEGORY_ICONS: &[(&str, &str)] = &[
    ("ENV", "📋"),
    ("HEALTH", "💓"),
    ("PAYMENTS", "💳"),
    ("ERRORS", "🐛"),
    ("ANALYTICS", "📊"),
    ("INFRA", "🔧"),
    ("JOBS", "⚡"),
    ("SEO", "🔍"),
    ("SECURITY", "🔒"),
    ("SECRETS", "🔑"),
    ("AI", "🤖"),
    ("EMAIL", "📧"),
    ("AUTH", "🔐"),
    ("STORAGE", "📦"),
    ("SEARCH", "🔎"),
    ("CHAT", "💬"),
    ("NOTIFY", "🔔"),
    ("SOCIAL", "📱"),
    ("ICONS", "🎨"),
    ("FILES", "📄"),
    ("SSL", "🔐"),
    ("LICENSE", "📜"),
    ("DEPS", "📦"),
    ("INDEXNOW", "🔗"),
    ("MOBILE", "📱"),
    ("LANG", "🌐"),
    ("PAGES", "📃"),
    ("DEBUG", "🐞"),
    ("PERF", "⚡"),
    ("LEGAL", "⚖️ "),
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
    CHECKS.iter().any(|c| c.id == id)
}

pub fn is_service(id: &str) -> bool {
    SERVICES.iter().any(|(s, _)| *s == id)
}

/// Go's `checks.KnownID`: a check or service ID, after `canonical`.
pub fn is_known(id: &str) -> bool {
    let id = canonical(id);
    is_check(id) || is_service(id)
}

pub fn category(id: &str) -> Option<&'static str> {
    CHECKS
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.category)
        .or_else(|| SERVICES.iter().find(|(s, _)| *s == id).map(|(_, c)| *c))
}

pub fn icon(category: &str) -> &'static str {
    CATEGORY_ICONS
        .iter()
        .find(|(c, _)| *c == category)
        .map_or("•", |(_, icon)| icon)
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
                    "run 'launchkit ignore {}' to update the ignore list",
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
    nearest(
        id,
        CHECKS
            .iter()
            .map(|c| c.id)
            .chain(SERVICES.iter().map(|(s, _)| *s)),
    )
}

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
