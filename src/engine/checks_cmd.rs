//! `checks`: every ID `ignore`, `--only` and `--skip` accept, grouped.

use super::catalog;
use std::io::Write;

/// The heading each core check is listed under, in `catalog::CHECKS` order.
#[rustfmt::skip]
const CHECK_GROUPS: &[(&str, &str)] = &[
    ("seo_meta", "SEO & Social"),
    ("canonical", "SEO & Social"),
    ("structured_data", "SEO & Social"),
    ("index_now", "SEO & Social"),
    ("og_twitter", "SEO & Social"),
    ("viewport", "SEO & Social"),
    ("lang", "SEO & Social"),
    ("security_headers", "Security & Infrastructure"),
    ("ssl", "Security & Infrastructure"),
    ("www_redirect", "Security & Infrastructure"),
    ("email_auth", "Security & Infrastructure"),
    ("secrets", "Security & Infrastructure"),
    ("env_parity", "Environment & Health"),
    ("health_endpoint", "Environment & Health"),
    ("vulnerability", "Code Quality & Performance"),
    ("debug_statements", "Code Quality & Performance"),
    ("error_pages", "Code Quality & Performance"),
    ("image_optimization", "Code Quality & Performance"),
    ("legal_pages", "Legal & Compliance"),
    ("favicon", "Web Standard Files"),
    ("robots_txt", "Web Standard Files"),
    ("sitemap", "Web Standard Files"),
    ("llms_txt", "Web Standard Files"),
    ("ads_txt", "Web Standard Files"),
    ("humans_txt", "Web Standard Files"),
    ("license", "Web Standard Files"),
];

/// (ID, display name, heading, description) for each service, in
/// `catalog::SERVICES` order.
#[rustfmt::skip]
pub const SERVICE_INFO: &[(&str, &str, &str, &str)] = &[
    ("stripe", "Stripe", "Payments", "Verifies API keys, webhook secret, SDK initialization"),
    ("paypal", "PayPal", "Payments", "Verifies PayPal SDK or API integration"),
    ("braintree", "Braintree", "Payments", "Verifies Braintree SDK initialization"),
    ("paddle", "Paddle", "Payments", "Verifies Paddle.js initialization"),
    ("lemonsqueezy", "LemonSqueezy", "Payments", "Verifies Lemon Squeezy SDK/API"),
    ("sentry", "Sentry", "Error Tracking & Monitoring", "Verifies Sentry.init() in application code"),
    ("bugsnag", "Bugsnag", "Error Tracking & Monitoring", "Verifies Bugsnag.start() initialization"),
    ("rollbar", "Rollbar", "Error Tracking & Monitoring", "Verifies Rollbar.init() initialization"),
    ("honeybadger", "Honeybadger", "Error Tracking & Monitoring", "Verifies Honeybadger.configure() initialization"),
    ("datadog", "Datadog", "Error Tracking & Monitoring", "Verifies Datadog RUM or APM initialization"),
    ("newrelic", "New Relic", "Error Tracking & Monitoring", "Verifies New Relic browser agent or APM"),
    ("logrocket", "LogRocket", "Error Tracking & Monitoring", "Verifies LogRocket.init() initialization"),
    ("postmark", "Postmark", "Email (Transactional)", "Verifies API key in env or SDK initialization"),
    ("sendgrid", "SendGrid", "Email (Transactional)", "Verifies API key in env or SDK initialization"),
    ("mailgun", "Mailgun", "Email (Transactional)", "Verifies API key in env or SDK initialization"),
    ("aws_ses", "AWS SES", "Email (Transactional)", "Verifies SES configuration or SDK initialization"),
    ("resend", "Resend", "Email (Transactional)", "Verifies API key in env or SDK initialization"),
    ("mailchimp", "Mailchimp", "Email (Marketing)", "Verifies Mailchimp API/SDK integration"),
    ("convertkit", "Kit", "Email (Marketing)", "Verifies Kit (ConvertKit) API/forms"),
    ("beehiiv", "Beehiiv", "Email (Marketing)", "Verifies Beehiiv API integration"),
    ("aweber", "AWeber", "Email (Marketing)", "Verifies AWeber API/forms"),
    ("activecampaign", "ActiveCampaign", "Email (Marketing)", "Verifies ActiveCampaign API integration"),
    ("campaignmonitor", "Campaign Monitor", "Email (Marketing)", "Verifies Campaign Monitor API integration"),
    ("drip", "Drip", "Email (Marketing)", "Verifies Drip API/widget integration"),
    ("klaviyo", "Klaviyo", "Email (Marketing)", "Verifies Klaviyo API/forms integration"),
    ("buttondown", "Buttondown", "Email (Marketing)", "Verifies Buttondown API integration"),
    ("plausible", "Plausible Analytics", "Analytics", "Verifies Plausible script tag in templates"),
    ("fathom", "Fathom Analytics", "Analytics", "Verifies Fathom script tag in templates"),
    ("umami", "Umami Analytics", "Analytics", "Verifies Umami script tag in templates"),
    ("google_analytics", "Google Analytics", "Analytics", "Verifies GA/GTM script in templates"),
    ("fullres", "Fullres Analytics", "Analytics", "Verifies Fullres script in templates"),
    ("datafast", "Datafa.st Analytics", "Analytics", "Verifies Datafa.st script in templates"),
    ("posthog", "PostHog", "Analytics", "Verifies posthog.init() initialization"),
    ("mixpanel", "Mixpanel", "Analytics", "Verifies mixpanel.init() initialization"),
    ("amplitude", "Amplitude", "Analytics", "Verifies amplitude.init() initialization"),
    ("segment", "Segment", "Analytics", "Verifies analytics.load() initialization"),
    ("hotjar", "Hotjar", "Analytics", "Verifies Hotjar tracking code in templates"),
    ("auth0", "Auth0", "Auth", "Verifies Auth0 SDK/API configuration"),
    ("clerk", "Clerk", "Auth", "Verifies Clerk SDK initialization"),
    ("workos", "WorkOS", "Auth", "Verifies WorkOS SDK initialization"),
    ("firebase", "Firebase", "Auth", "Verifies Firebase Auth initialization"),
    ("supabase", "Supabase", "Auth", "Verifies Supabase Auth configuration"),
    ("twilio", "Twilio", "Communication", "Verifies Twilio SDK/API configuration"),
    ("slack", "Slack", "Communication", "Verifies Slack API/webhook configuration"),
    ("discord", "Discord", "Communication", "Verifies Discord webhook/bot configuration"),
    ("intercom", "Intercom", "Communication", "Verifies Intercom widget initialization"),
    ("crisp", "Crisp", "Communication", "Verifies Crisp chat widget initialization"),
    ("redis", "Redis", "Infrastructure", "Verifies Redis connection configuration"),
    ("sidekiq", "Sidekiq", "Infrastructure", "Verifies Sidekiq configuration files"),
    ("rabbitmq", "RabbitMQ", "Infrastructure", "Verifies RabbitMQ connection configuration"),
    ("elasticsearch", "Elasticsearch", "Infrastructure", "Verifies Elasticsearch client configuration"),
    ("convex", "Convex", "Infrastructure", "Verifies Convex SDK initialization"),
    ("aws_s3", "AWS S3", "Storage & CDN", "Verifies AWS S3 SDK/API configuration"),
    ("cloudinary", "Cloudinary", "Storage & CDN", "Verifies Cloudinary SDK initialization"),
    ("cloudflare", "Cloudflare", "Storage & CDN", "Verifies Cloudflare API configuration"),
    ("algolia", "Algolia", "Search", "Verifies Algolia SDK initialization"),
    ("openai", "OpenAI", "AI", "Verifies OpenAI SDK/API configuration"),
    ("anthropic", "Anthropic Claude", "AI", "Verifies Anthropic SDK/API configuration"),
    ("google_ai", "Google AI (Gemini)", "AI", "Verifies Google AI (Gemini) configuration"),
    ("mistral", "Mistral AI", "AI", "Verifies Mistral AI SDK configuration"),
    ("cohere", "Cohere", "AI", "Verifies Cohere SDK/API configuration"),
    ("replicate", "Replicate", "AI", "Verifies Replicate API configuration"),
    ("huggingface", "Hugging Face", "AI", "Verifies Hugging Face API configuration"),
    ("grok", "Grok (X/Twitter)", "AI", "Verifies Grok (xAI) API configuration"),
    ("perplexity", "Perplexity", "AI", "Verifies Perplexity API configuration"),
    ("together_ai", "Together AI", "AI", "Verifies Together AI API configuration"),
    ("indexnow", "IndexNow", "SEO", "Verifies the IndexNow key file (through the index_now check)"),
    ("cookieconsent", "CookieConsent", "Cookie Consent", "Verifies CookieConsent.js initialization"),
    ("cookiebot", "Cookiebot", "Cookie Consent", "Verifies Cookiebot script in templates"),
    ("onetrust", "OneTrust", "Cookie Consent", "Verifies OneTrust script in templates"),
    ("termly", "Termly", "Cookie Consent", "Verifies Termly script in templates"),
    ("cookieyes", "CookieYes", "Cookie Consent", "Verifies CookieYes script in templates"),
    ("iubenda", "Iubenda", "Cookie Consent", "Verifies Iubenda script in templates"),
];

/// The service's display name, or its ID when the catalog has none.
pub fn service_name(id: &str) -> &str {
    SERVICE_INFO
        .iter()
        .find(|(s, ..)| *s == id)
        .map_or(id, |(_, name, ..)| name)
}

pub const HELP: &str = "List all available check and service IDs that can be ignored

Usage:
  preflight checks [flags]

Flags:
  -h, --help   help for checks
";

pub fn print(out: &mut dyn Write) -> std::io::Result<()> {
    let mut text = String::from("=== Checks ===\n\n");
    let mut group = "";
    for (check, (id, heading)) in catalog::CHECKS.iter().zip(CHECK_GROUPS) {
        debug_assert_eq!(check.id, *id);
        if *heading != group {
            if !group.is_empty() {
                text.push('\n');
            }
            group = heading;
            text.push_str(&format!("{group}:\n"));
        }
        let suffix = if check.opt_in { " (opt-in)" } else { "" };
        text.push_str(&format!("  - {id}{suffix}\n"));
    }
    text.push_str("\n=== Services (with validation checks) ===\n\n");
    text.push_str("These services have checks that verify proper integration:\n\n");
    group = "";
    for (id, _, heading, description) in SERVICE_INFO {
        if *heading != group {
            if !group.is_empty() {
                text.push('\n');
            }
            group = heading;
            text.push_str(&format!("{group}:\n"));
        }
        text.push_str(&format!("  - {id}: {description}\n"));
    }
    text.push_str("\nUse 'preflight ignore <id>' to silence a check or service\n");
    text.push_str("Use 'preflight unignore <id>' to re-enable it\n");
    out.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_follows_the_catalog() {
        let checks: Vec<_> = catalog::CHECKS.iter().map(|c| c.id).collect();
        let grouped: Vec<_> = CHECK_GROUPS.iter().map(|(id, _)| *id).collect();
        assert_eq!(grouped, checks);
        let services: Vec<_> = catalog::SERVICES.iter().map(|(id, _)| *id).collect();
        let described: Vec<_> = SERVICE_INFO.iter().map(|(id, ..)| *id).collect();
        assert_eq!(described, services);
    }

    #[test]
    fn listing_groups_ids_and_marks_opt_in_checks() {
        let mut out = Vec::new();
        print(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("=== Checks ===\n\nSEO & Social:\n  - seo_meta\n  - canonical\n"));
        assert!(text.contains("\n  - index_now (opt-in)\n"));
        assert!(text.contains("\n\nLegal & Compliance:\n  - legal_pages\n\nWeb Standard Files:\n"));
        assert!(text.contains(
            "Payments:\n  - stripe: Verifies API keys, webhook secret, SDK initialization\n"
        ));
        assert!(text.ends_with(
            "  - iubenda: Verifies Iubenda script in templates\n\nUse 'preflight ignore <id>' to silence a check or service\nUse 'preflight unignore <id>' to re-enable it\n"
        ));
    }
}
