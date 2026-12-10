use super::stripe_webhook::{probe_webhook, run, Webhook};
use super::{CheckResult, Context, Severity};
use crate::engine::config::{OptIn, PreflightConfig, ServiceConfig, StripeWebhookConfig};
use crate::engine::http::tests::{reply, serve};
use crate::engine::http::{Client, TIMEOUT};
use crate::engine::services::{Evidence, LiveProbe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

const NOT_INITIALIZED: &str = "Stripe initialization not found";

fn key(prefix: &str, rest: &str) -> String {
    [prefix, "_", rest].concat()
}

fn secret_env() -> String {
    format!("STRIPE_SECRET_KEY={}\n", key("sk", "test_fixture"))
}

fn all_keys() -> String {
    format!(
        "STRIPE_SECRET_KEY={}\nSTRIPE_PUBLISHABLE_KEY={}\nSTRIPE_WEBHOOK_SECRET={}\n",
        key("sk", "test_x"),
        key("pk", "test_x"),
        key("whsec", "x")
    )
}

const INIT: (&str, &str) = (
    "src/payments.go",
    "package payments\n\nfunc init() { stripe.Key = k }\n",
);

struct Project {
    dir: TempDir,
    config: PreflightConfig,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Project {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let mut config = PreflightConfig {
            stack: "go".into(),
            ..PreflightConfig::default()
        };
        config
            .services
            .insert("stripe".into(), ServiceConfig { declared: true });
        Project { dir, config }
    }

    /// Every Stripe key set, so the result turns on what else is found.
    fn keyed(files: &[(&str, &str)]) -> Project {
        let p = Project::new(files);
        for name in [".env", ".env.example"] {
            std::fs::write(p.dir.path().join(name), all_keys()).unwrap();
        }
        p
    }

    /// The webhook URL, on a site the config names so the scan may reach it.
    fn webhook(mut self, site: &str, path: &str) -> Project {
        self.config.urls.production = site.into();
        self.config.checks.stripe_webhook = OptIn::Enabled(StripeWebhookConfig {
            url: format!("{site}{path}").into(),
        });
        self
    }

    fn run(&self) -> CheckResult {
        run(&Context {
            root: self.dir.path(),
            config: &self.config,
            tracked: Default::default(),
        })
    }
}

fn initialized(r: &CheckResult) -> bool {
    !r.message.contains(NOT_INITIALIZED)
}

#[test]
fn comments_do_not_count_as_initialization() {
    for (body, want) in [
        (
            "package payments\n\n// TODO: integrate real payments. For now this is a stub.\n// Eventually call Stripe() SDK here once we sign up.\n\nfunc Charge() error { return nil }\n",
            false,
        ),
        (
            &*format!(
                "package payments\n\n// stripe.Key = \"{}\"\n",
                key("sk", "live_xxx")
            ),
            false,
        ),
        (
            &format!("package payments\n\nimport \"github.com/stripe/stripe-go\"\n\nfunc init() {{ stripe.Key = \"{}\" }}\n", key("sk", "test")),
            true,
        ),
        (
            "package payments\n\nfunc init() { stripe.Key = k } // configured at boot\n",
            true,
        ),
        ("package payments\n\nfunc Charge() error { return nil }\n", false),
    ] {
        let r = Project::keyed(&[("src/payments.go", body)]).run();
        assert_eq!(initialized(&r), want, "{body:?}: {}", r.message);
    }
}

#[test]
fn a_declared_dependency_counts_and_a_commented_one_does_not() {
    for (file, body, want) in [
        (
            "Gemfile",
            "source 'https://rubygems.org'\n# gem 'stripe'\n",
            false,
        ),
        (
            "Gemfile",
            "source 'https://rubygems.org'\ngem 'stripe'\n",
            true,
        ),
        (
            "package.json",
            "{\n  \"dependencies\": {\n    \"stripe\": \"^14.0.0\"\n  }\n}\n",
            true,
        ),
        (
            "package.json",
            r#"{"description": "take payments with stripe", "dependencies": {}}"#,
            false,
        ),
        ("Gemfile.lock", "GEM\n  specs:\n    stripe (12.0.0)\n", true),
        ("requirements.txt", "django>=5\nstripe==11.1.0\n", true),
        (
            "go.mod",
            "module x\n\nrequire github.com/stripe/stripe-go/v82 v82.0.0\n",
            true,
        ),
    ] {
        let r = Project::keyed(&[(file, body)]).run();
        assert_eq!(initialized(&r), want, "{file} {body:?}: {}", r.message);
    }
}

#[test]
fn the_webhook_url_answers_with_a_route_or_without_one() {
    let client = |addr: std::net::SocketAddr| Client::new(TIMEOUT, &[addr.to_string()]);
    for (status, want) in [
        ("405 Method Not Allowed", Webhook::Reachable),
        ("400 Bad Request", Webhook::Reachable),
        ("200 OK", Webhook::Reachable),
        ("500 Internal Server Error", Webhook::Reachable),
        ("404 Not Found", Webhook::Missing),
    ] {
        let addr = serve(move |_, s| reply(s, status, "", ""));
        let got = probe_webhook(&client(addr), &format!("http://{addr}/webhooks/stripe"));
        assert_eq!(got, want, "{status}");
    }
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert_eq!(
        probe_webhook(&client(closed), &format!("http://{closed}/webhooks/stripe")),
        Webhook::Unreachable
    );
    let public_only = Client::new(TIMEOUT, &[]);
    let addr = serve(|_, s| reply(s, "200 OK", "", ""));
    assert_eq!(
        probe_webhook(&public_only, &format!("http://{addr}/webhooks/stripe")),
        Webhook::Unreachable
    );
}

#[test]
fn the_webhook_url_decides_through_the_check() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    let addr = serve(move |_, s| {
        counted.fetch_add(1, Ordering::SeqCst);
        reply(s, "405 Method Not Allowed", "", "")
    });
    let r = Project::keyed(&[INIT])
        .webhook(&format!("http://{addr}"), "/webhooks/stripe")
        .run();
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        (r.passed, r.message.as_str(), r.live_probe, r.evidence_level),
        (
            true,
            "Stripe integration found with nonempty local key values (authentication not verified), webhook secret present, webhook endpoint reachable",
            Some(LiveProbe::EndpointReachable),
            Some(Evidence::ConfiguredLocally)
        )
    );

    let site = format!("http://{}", serve(|_, s| reply(s, "404 Not Found", "", "")));
    let r = Project::keyed(&[INIT])
        .webhook(&site, "/webhooks/stripe")
        .run();
    assert_eq!(
        (r.passed, r.severity, r.message.as_str(), r.live_probe),
        (
            false,
            Severity::Warn,
            "webhook URL returns 404",
            Some(LiveProbe::EndpointMissing)
        )
    );
    assert_eq!(
        suggestions(&r),
        [format!(
            "Check the route for {site}/webhooks/stripe is deployed"
        )]
    );

    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let site = format!("http://{closed}");
    let r = Project::keyed(&[INIT])
        .webhook(&site, "/webhooks/stripe")
        .run();
    assert_eq!(
        (r.passed, r.message.as_str(), r.live_probe),
        (
            false,
            "webhook URL unreachable",
            Some(LiveProbe::Unavailable)
        )
    );
    assert_eq!(
        suggestions(&r),
        [format!(
            "Check that {site}/webhooks/stripe resolves and accepts connections"
        )]
    );
}

#[test]
fn initialization_in_dependency_trees_is_not_the_projects() {
    let files = [
        (
            "src/a_vendor_helpers.go",
            "package payments\n\nfunc Help() {}\n",
        ),
        (
            "src/payments.go",
            "package payments\n\nfunc init() { stripe.Key = k }\n",
        ),
        (
            "src/vendor/stripe/x.go",
            "package stripe\n\nfunc init() { stripe.Key = k }\n",
        ),
        ("src/node_modules/stripe/a.js", "new Stripe(k)\n"),
    ];
    let p = Project::keyed(&files);
    assert!(initialized(&p.run()), "{}", p.run().message);
    std::fs::remove_file(p.dir.path().join("src/payments.go")).unwrap();
    assert!(!initialized(&p.run()), "{}", p.run().message);
}

#[test]
fn an_env_name_counts_whole() {
    for (env, want) in [
        ("STRIPE_SECRET_KEY=sk\n", true),
        ("export STRIPE_SECRET_KEY=sk\n", true),
        ("STRIPE_SECRET_KEY = sk\n", true),
        ("STRIPE_SECRET_KEY_OLD=sk\n", false),
        ("# STRIPE_SECRET_KEY=sk\n", false),
        ("STRIPE_SECRET_KEY\n", false),
    ] {
        let r = Project::new(&[INIT, (".env", env)]).run();
        assert_eq!(
            r.evidence_level == Some(Evidence::ConfiguredLocally),
            want,
            "{env:?}: {}",
            r.message
        );
    }
}

#[test]
fn a_documented_key_passes_and_says_so() {
    for (file, content, pass) in [
        (".env.example", &*secret_env(), true),
        (".env", "STRIPE_SECRET_KEY=\n", true),
        (".env", "STRIPE_SECRET_KEY=\"\"\n", true),
        (".env", "STRIPE_SECRET_KEY=your_key\n", true),
        (".env", &format!("UNRELATED_{}", secret_env()), false),
    ] {
        let r = Project::new(&[INIT, (file, content)]).run();
        assert_eq!(r.passed, pass, "{file} {content:?}: {}", r.message);
        if pass {
            assert_eq!(
                (r.message.as_str(), r.evidence_level),
                (
                    format!("Stripe integration found, STRIPE_SECRET_KEY documented in {file} (no value set locally, so it is not verified) (webhook secret not found, needed for webhooks), no publishable key (only needed for Stripe.js)").as_str(),
                    Some(Evidence::Documented)
                )
            );
        }
    }
}

#[test]
fn env_variant_files_hold_real_keys() {
    for name in [
        ".env.development.local",
        ".env.production.local",
        ".env.local",
        ".env.test",
        ".env.staging",
    ] {
        let r = Project::new(&[INIT, (name, &secret_env())]).run();
        assert_eq!(
            (r.passed, r.evidence_level),
            (true, Some(Evidence::ConfiguredLocally)),
            "{name}: {}",
            r.message
        );
    }
}

#[test]
fn a_prefixed_publishable_key_counts() {
    let r = Project::new(&[
        (
            "go.mod",
            "module x\n\nrequire github.com/stripe/stripe-go/v82 v82.0.0\n",
        ),
        (
            "cmd/server/main.go",
            "package main\nfunc main(){ stripe.Key = os.Getenv(\"STRIPE_SECRET_KEY\") }\n",
        ),
        (
            ".env",
            &format!(
                "{}NEXT_PUBLIC_STRIPE_PUBLISHABLE_KEY={}\n",
                secret_env(),
                key("pk", "test_fixture")
            ),
        ),
    ])
    .run();
    assert_eq!(
        (r.passed, r.message.as_str()),
        (
            true,
            "Stripe integration found with nonempty local key values (authentication not verified) (webhook secret not found, needed for webhooks)"
        )
    );
}

#[test]
fn nothing_found_lists_every_issue() {
    let r = Project::new(&[
        ("Gemfile", "source 'https://rubygems.org'\n# gem 'stripe'\n"),
        (
            "app/models/user.rb",
            "class User\n  # TODO: call Stripe() once we sign up\nend\n",
        ),
    ])
    .run();
    assert_eq!(
        (r.passed, r.message.as_str(), r.live_probe, r.evidence_level),
        (
            false,
            "STRIPE_SECRET_KEY not found in env files; Stripe initialization not found",
            Some(LiveProbe::NoUrl),
            None
        )
    );
    assert_eq!(
        suggestions(&r),
        [
            "Set STRIPE_SECRET_KEY in your application environment, or document it in .env.example",
            "Ensure Stripe is initialized in your application"
        ]
    );
}

#[test]
fn not_declared_is_skipped() {
    let mut p = Project::keyed(&[INIT]);
    p.config.services.clear();
    let r = p.run();
    assert_eq!(
        (r.skipped, r.severity, r.message.as_str(), r.live_probe),
        (true, Severity::Info, "Stripe not declared, skipping", None)
    );
}

fn suggestions(r: &CheckResult) -> Vec<String> {
    r.suggestions
        .iter()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}
