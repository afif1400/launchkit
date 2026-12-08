use super::error_pages_tests::{dead_site, site, suggestions, summary, url, Files, Project};
use super::legal_pages::{self, layout_chrome, resolve_template};
use super::wellknown::project_rel_on;
use super::Severity;
use crate::engine::http::tests::{reply, serve};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The Craft site that showed the include problem: the legal pages live on
/// other domains and only appear as links in a footer the layout includes.
const KOBO_FOOTER: &str = r#"<ul>
  <li><a href="https://www.kobo.com/termsofuse?style=onestore&amp;store=CA">Terms of Use</a></li>
  <li><a href="https://authorize.kobo.com/terms/privacypolicy">Privacy Policy</a></li>
</ul>"#;

const BOTH_LINKED: &str = "Found privacy link, terms link";
const BOTH_MISSING: &str = "Missing: privacy policy, terms of service";
const SOURCE_PAGES: [(&str, &str); 2] = [
    (
        "app/privacy/page.tsx",
        "export default function P() { return <h1>Privacy</h1> }",
    ),
    (
        "app/terms/page.tsx",
        "export default function T() { return <h1>Terms</h1> }",
    ),
];
const FROM_SOURCE: &str = "Found privacy at app/privacy/page.tsx, terms at app/terms/page.tsx";

#[test]
fn links_in_templates_the_layout_includes_count() {
    let cases: [(&str, Files, &str); 5] = [
        (
            "templates/_layout.twig",
            &[
                (
                    "templates/_layout.twig",
                    "<body>{% block content %}{% endblock %}{% include 'globals/_footer' %}</body>",
                ),
                ("templates/globals/_footer.twig", KOBO_FOOTER),
            ],
            BOTH_LINKED,
        ),
        (
            "",
            &[
                (
                    "templates/_layout.twig",
                    r#"{% include "globals/_footer.twig" with { site: 1 } %}"#,
                ),
                ("templates/globals/_footer.twig", KOBO_FOOTER),
            ],
            BOTH_LINKED,
        ),
        (
            "resources/views/layouts/app.blade.php",
            &[
                (
                    "resources/views/layouts/app.blade.php",
                    "<body>@include('partials.footer')</body>",
                ),
                (
                    "resources/views/partials/footer.blade.php",
                    r#"<a href="/privacy-policy">Privacy</a><a href="/terms">Terms</a>"#,
                ),
            ],
            BOTH_LINKED,
        ),
        (
            "templates/_layout.twig",
            &[
                ("templates/_layout.twig", "{% include 'globals/_chrome' %}"),
                (
                    "templates/globals/_chrome.twig",
                    "{% include 'globals/_footer' %}",
                ),
                ("templates/globals/_footer.twig", KOBO_FOOTER),
            ],
            BOTH_LINKED,
        ),
        (
            "templates/_layout.twig",
            &[
                ("templates/_layout.twig", "{% include 'globals/_footer' %}"),
                (
                    "templates/globals/_footer.twig",
                    r#"<p>&copy; 2026</p><a href="/contact">Contact</a>"#,
                ),
            ],
            BOTH_MISSING,
        ),
    ];
    for (layout, files, want) in cases {
        let mut project = Project::new("craft", files);
        if !layout.is_empty() {
            project = project.main_layout(layout);
        }
        assert_eq!(project.run(legal_pages::run).message, want, "{files:?}");
    }
}

#[test]
fn a_dynamic_include_target_is_skipped() {
    let project = Project::new(
        "craft",
        &[(
            "templates/_layout.twig",
            r#"{% include "globals/" ~ handle ~ "_footer" %}{% include partialName %}"#,
        )],
    );
    assert_eq!(
        layout_chrome(project.dir.path(), "templates/_layout.twig"),
        Vec::<String>::new()
    );
}

#[test]
fn include_targets_resolve_to_template_files() {
    let project = Project::new(
        "craft",
        &[
            ("templates/globals/_footer.twig", "footer"),
            ("templates/partials/nav.html.twig", "nav"),
            ("resources/views/partials/footer.blade.php", "blade footer"),
            ("app/views/shared/_footer.html.erb", "erb footer"),
        ],
    );
    let cases = [
        (
            "templates",
            "globals/_footer",
            Some("templates/globals/_footer.twig"),
        ),
        (
            "templates",
            "globals/footer",
            Some("templates/globals/_footer.twig"),
        ),
        (
            "templates",
            "globals/_footer.twig",
            Some("templates/globals/_footer.twig"),
        ),
        (
            "templates",
            "partials/nav",
            Some("templates/partials/nav.html.twig"),
        ),
        (
            "resources/views/layouts",
            "partials.footer",
            Some("resources/views/partials/footer.blade.php"),
        ),
        (
            "app/views/layouts",
            "shared/footer",
            Some("app/views/shared/_footer.html.erb"),
        ),
        ("templates", "globals/_header", None),
        ("templates", "../../../etc/passwd", None),
        ("templates", "  ", None),
    ];
    for (from, target, want) in cases {
        assert_eq!(
            resolve_template(project.dir.path(), from, target).as_deref(),
            want,
            "{target}"
        );
    }
}

#[test]
fn a_blocked_host_leaves_the_verdict_to_the_source() {
    let blocked = url(serve(|_, s| reply(s, "403 Forbidden", "", "")));
    let blocked = format!("{blocked}/");
    let with_pages = Project::new("next", &SOURCE_PAGES)
        .production(&blocked)
        .run(legal_pages::run);
    assert_eq!(
        summary(&with_pages),
        (
            true,
            false,
            Severity::Info,
            "Found privacy at app/privacy/page.tsx, terms at app/terms/page.tsx (not verified on the deployed site: prod: blocked (HTTP 403))"
        )
    );
    let without = Project::new("next", &[])
        .production(&blocked)
        .run(legal_pages::run);
    assert_eq!(
        summary(&without),
        (
            false,
            true,
            Severity::Warn,
            "Could not verify privacy policy, terms of service on the deployed site (prod: blocked (HTTP 403)), and not found in source"
        )
    );
}

#[test]
fn an_unreachable_host_leaves_the_verdict_to_the_source() {
    let r = Project::new("next", &SOURCE_PAGES)
        .production(&dead_site())
        .run(legal_pages::run);
    assert_eq!(
        r.message,
        format!("{FROM_SOURCE} (not verified on the deployed site: prod: unreachable)")
    );
}

/// A host that answers every path with a page that carries a fresh nonce,
/// CSRF token and hidden input, and echoes the path.
fn nonce_site(pages: &'static [(&'static str, &'static str)]) -> String {
    let n = Arc::new(AtomicUsize::new(0));
    url(serve(move |path, s| {
        let i = n.fetch_add(1, Ordering::SeqCst);
        let body = match pages.iter().find(|(p, _)| *p == path) {
            Some((_, body)) => format!(
                r#"<html><head><script nonce="n{i}"></script></head><body>{body}</body></html>"#
            ),
            None => format!(
                r#"<!doctype html><html><head><title>Acme</title>
<meta name="csrf-token" content="tok{i}">
<script nonce="n{i}">window.__CSRF__ = {{"csrfToken":"x{i}"}}</script></head>
<body><form><input type="hidden" name="authenticity_token" value="a{i}"></form>
<div id="root"></div><p>Sorry, {path} was not found</p></body></html>"#
            ),
        };
        reply(s, "200 OK", "Content-Type: text/html\r\n", &body)
    }))
}

#[test]
fn a_nonce_stamping_catch_all_is_not_a_page() {
    let r = Project::new("unknown", &[])
        .production(&nonce_site(&[]))
        .run(legal_pages::run);
    assert_eq!(
        summary(&r),
        (
            false,
            true,
            Severity::Warn,
            "Could not verify privacy policy, terms of service on the deployed site (blocked or no conclusive answer), and not found in source"
        )
    );
    let real = Project::new("unknown", &[])
        .production(&nonce_site(&[
            (
                "/privacy",
                "<h1>Privacy Policy</h1><p>We collect very little.</p>",
            ),
            ("/terms", "<h1>Terms of Service</h1><p>Be nice.</p>"),
        ]))
        .run(legal_pages::run);
    assert_eq!(
        real.message,
        "Found privacy at /privacy (via HTTP), terms at /terms (via HTTP)"
    );
}

#[test]
fn a_catch_all_that_varies_per_request_is_not_evidence() {
    let n = Arc::new(AtomicUsize::new(0));
    let varying = url(serve(move |_, s| {
        let i = n.fetch_add(1, Ordering::SeqCst);
        let body = format!(
            "<!doctype html><html><body><div id=root></div><p>request {i}</p></body></html>"
        );
        reply(s, "200 OK", "Content-Type: text/html\r\n", &body)
    }));
    let r = Project::new("unknown", &[])
        .production(&varying)
        .run(legal_pages::run);
    assert_eq!((r.passed, r.inconclusive), (false, true), "{}", r.message);
}

#[test]
fn source_paths_are_reported_with_forward_slashes() {
    let r = Project::new(
        "unknown",
        &[("src/pages/privacy.tsx", "x"), ("app/terms/page.tsx", "x")],
    )
    .run(legal_pages::run);
    assert_eq!(
        summary(&r),
        (
            true,
            false,
            Severity::Info,
            "Found privacy at src/pages/privacy.tsx, terms at app/terms/page.tsx"
        )
    );
}

#[test]
fn a_same_site_redirect_is_judged_by_where_it_lands() {
    let moved = url(serve(|path, s| match path {
        "/privacy" | "/terms" => reply(
            s,
            "301 Moved Permanently",
            &format!("Location: /en{path}-page\r\n"),
            "",
        ),
        "/en/privacy-page" | "/en/terms-page" => {
            reply(s, "200 OK", "Content-Type: text/html\r\n", "<h1>page</h1>")
        }
        _ => reply(s, "404 Not Found", "", ""),
    }));
    let r = Project::new("unknown", &[])
        .production(&moved)
        .run(legal_pages::run);
    assert_eq!(
        r.message,
        "Found privacy at /privacy (via HTTP), terms at /terms (via HTTP)"
    );
}

#[test]
fn a_redirect_that_ends_in_a_404_is_a_miss() {
    let slashing = url(serve(|path, s| {
        if path != "/" && !path.ends_with('/') {
            return reply(
                s,
                "308 Permanent Redirect",
                &format!("Location: {path}/\r\n"),
                "",
            );
        }
        reply(
            s,
            "404 Not Found",
            "Content-Type: text/plain\r\n",
            "404 page not found\n",
        )
    }));
    let r = Project::new("unknown", &[])
        .production(&slashing)
        .run(legal_pages::run);
    assert_eq!(
        (summary(&r), suggestions(&r)),
        (
            (false, false, Severity::Warn, BOTH_MISSING),
            vec![
                "Add a privacy policy page (e.g., /privacy)",
                "Add terms of service page (e.g., /terms)"
            ]
        )
    );
}

#[test]
fn a_redirect_off_the_site_is_not_a_miss() {
    let dead = dead_site().replace("127.0.0.1", "localhost");
    let leaving = url(serve(move |path, s| {
        if path == "/" {
            return reply(s, "200 OK", "Content-Type: text/html\r\n", "<html></html>");
        }
        reply(s, "302 Found", &format!("Location: {dead}/landing\r\n"), "")
    }));
    let r = Project::new("unknown", &[])
        .production(&leaving)
        .run(legal_pages::run);
    assert_eq!(
        summary(&r),
        (
            false,
            true,
            Severity::Warn,
            "Could not verify privacy policy, terms of service on the deployed site (blocked or no conclusive answer), and not found in source"
        )
    );
}

#[test]
fn a_static_site_serves_html_files() {
    let r = Project::new("unknown", &[])
        .production(&site(&[
            (
                "/privacy.html",
                "200 OK",
                "text/html",
                "<h1>/privacy.html</h1>",
            ),
            ("/terms.html", "200 OK", "text/html", "<h1>/terms.html</h1>"),
        ]))
        .run(legal_pages::run);
    assert_eq!(
        r.message,
        "Found privacy at /privacy.html (via HTTP), terms at /terms.html (via HTTP)"
    );
}

#[test]
fn source_pages_still_count_when_the_site_answers() {
    let r = Project::new("next", &SOURCE_PAGES)
        .production(&site(&[]))
        .run(legal_pages::run);
    assert_eq!(
        r.message,
        format!("{FROM_SOURCE} (from source; not at the URLs probed on the deployed site)")
    );
}

#[test]
fn the_homepage_links_the_pages_wherever_they_live() {
    let home = site(&[(
        "/",
        "200 OK",
        "text/html",
        r#"<html><body><footer>
<!-- <a href="/old-terms">Terms of Service</a> -->
<a href="/datenschutz">Privacy Policy</a>
<a class="x" href='https://legal.example.net/acme/agb'><span>Terms of Service</span></a>
</footer></body></html>"#,
    )]);
    let r = Project::new("unknown", &[])
        .production(&home)
        .run(legal_pages::run);
    assert_eq!(
        r.message,
        "Found privacy at /datenschutz (linked from the homepage), terms at https://legal.example.net/acme/agb (linked from the homepage)"
    );
    let not_links = site(&[(
        "/",
        "200 OK",
        "text/html",
        r##"<a href="/a">About</a><!-- <a href="/privacy">Privacy</a> --><a href="#">Terms of use</a>"##,
    )]);
    let r = Project::new("unknown", &[])
        .production(&not_links)
        .run(legal_pages::run);
    assert_eq!(r.message, BOTH_MISSING);
}

#[test]
fn bytes_that_are_not_utf8_in_a_linked_href_show_as_replacement_characters() {
    let home = url(serve(|path, s| {
        if path != "/" {
            return reply(s, "404 Not Found", "", "");
        }
        let body: &[u8] =
            b"<a href=\"/%70rivacy-center\">Datenschutz</a><a href=\"/x/terms\xfe\">AGB</a>";
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(body);
    }));
    let r = Project::new("unknown", &[])
        .production(&home)
        .run(legal_pages::run);
    assert_eq!(
        r.message,
        "Found privacy at /%70rivacy-center (linked from the homepage), terms at /x/terms\u{FFFD} (linked from the homepage)"
    );
}

#[test]
fn a_windows_layout_path_that_names_a_drive_or_its_root_is_refused() {
    for rel in [
        r"C:\x",
        "C:x",
        r"C:\proj\templates\_layout.twig",
        r"\x",
        r"\\host\share\x",
    ] {
        assert_eq!(project_rel_on(rel, true), None, "{rel}");
    }
}

#[test]
fn a_windows_layout_written_with_backslashes_becomes_a_slash_separated_project_path() {
    assert_eq!(
        project_rel_on(r"templates\layouts\_base.twig", true).as_deref(),
        Some("templates/layouts/_base.twig")
    );
    assert_eq!(
        project_rel_on(r"templates\_base.twig", false).as_deref(),
        Some(r"templates\_base.twig")
    );
}

#[cfg(unix)]
#[test]
fn a_layout_reached_through_a_link_out_of_the_project_is_not_read() {
    let outside = Project::new("craft", &[("views/_layout.twig", KOBO_FOOTER)]);
    let project = Project::new("craft", &[]).main_layout("theme/_layout.twig");
    std::os::unix::fs::symlink(
        outside.dir.path().join("views"),
        project.dir.path().join("theme"),
    )
    .unwrap();
    assert_eq!(project.run(legal_pages::run).message, BOTH_MISSING);
}

#[cfg(unix)]
#[test]
fn pages_in_a_directory_that_cannot_be_searched_do_not_count() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let project = Project::new(
        "unknown",
        &[
            ("src/locked/privacy.tsx", "x"),
            ("src/locked/terms.tsx", "x"),
        ],
    );
    let locked = project.dir.path().join("src/locked");
    std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o400)).unwrap();
    let result = project.run(legal_pages::run);
    std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(result.message, BOTH_MISSING);
}
