use super::error_pages_tests::{site, suggestions, summary, Project};
use super::favicon;
use super::Severity;

const MISSING_APPLE_AND_MANIFEST: &str = "Missing: apple-touch-icon, web manifest";

#[test]
fn a_favicon_declared_in_a_layout_counts() {
    let cases: [(&str, &[(&str, &str)]); 5] = [
        (
            "next",
            &[
                (
                    "app/layout.tsx",
                    "export const metadata = { title: 'x', icons: { icon: '/brand/logo.svg' } }\n",
                ),
                ("public/brand/logo.svg", "<svg/>"),
            ],
        ),
        (
            "next",
            &[(
                "src/app/layout.tsx",
                "export const metadata = { icons: '/brand/logo.png' }\n",
            )],
        ),
        (
            "angular",
            &[
                ("src/favicon.ico", "ico"),
                (
                    "src/index.html",
                    r#"<html><head><link rel="icon" type="image/x-icon" href="favicon.ico"></head></html>"#,
                ),
            ],
        ),
        (
            "rails",
            &[(
                "app/views/layouts/application.html.erb",
                r#"<head><%= favicon_link_tag %><link href="/brand/mark.png" rel="shortcut icon"></head>"#,
            )],
        ),
        (
            "svelte",
            &[(
                "src/app.html",
                r#"<head><link rel="icon" href="%sveltekit.assets%/brand.png" /></head>"#,
            )],
        ),
    ];
    for (stack, files) in cases {
        let r = Project::new(stack, files).run(favicon::run);
        assert_eq!(
            summary(&r),
            (false, false, Severity::Warn, MISSING_APPLE_AND_MANIFEST),
            "{files:?}"
        );
        assert_eq!(
            suggestions(&r),
            [
                "Add apple-touch-icon.png (180x180px) for iOS",
                "Add manifest.json for PWA support"
            ]
        );
    }
}

#[test]
fn a_favicon_in_the_rendered_homepage_counts() {
    let url = site(&[(
        "/",
        "200 OK",
        "text/html",
        r#"<html><head><link rel="icon" href="/cdn/icon.png"></head></html>"#,
    )]);
    let r = Project::new("node", &[("package.json", "{}")])
        .production(&url)
        .run(favicon::run);
    assert_eq!(
        summary(&r),
        (false, false, Severity::Warn, MISSING_APPLE_AND_MANIFEST)
    );
}

#[test]
fn a_missing_favicon_warns_with_a_suggestion_for_each_missing_asset() {
    let r = Project::new("node", &[("package.json", "{}")]).run(favicon::run);
    assert_eq!(
        (summary(&r), suggestions(&r)),
        (
            (
                false,
                false,
                Severity::Warn,
                "Missing: favicon, apple-touch-icon, web manifest"
            ),
            vec![
                "Add favicon.ico or favicon.png to public/",
                "Use https://realfavicongenerator.net for complete icon set",
                "Add apple-touch-icon.png (180x180px) for iOS",
                "Add manifest.json for PWA support"
            ]
        )
    );
}

#[test]
fn a_commented_out_link_does_not_count() {
    let r = Project::new(
        "angular",
        &[(
            "src/index.html",
            r#"<html><head><!-- <link rel="icon" href="favicon.ico"> --></head></html>"#,
        )],
    )
    .run(favicon::run);
    assert_eq!(
        r.message,
        "Missing: favicon, apple-touch-icon, web manifest"
    );
}

#[test]
fn the_configured_layout_declares_icons() {
    let r = Project::new(
        "node",
        &[(
            "views/base.html",
            r#"<head><link rel="icon" href="/m.svg"><link rel="apple-touch-icon" href="/a.png"></head>"#,
        )],
    )
    .main_layout("views/base.html")
    .run(favicon::run);
    assert_eq!(r.message, "Missing: web manifest");
}

#[test]
fn routes_that_generate_icons_count_by_name() {
    let generated = Project::new(
        "next",
        &[
            ("app/(site)/icon.tsx", "x"),
            ("app/apple-icon.v2.jsx", "x"),
            ("src/app/m/Manifest.TSX", "x"),
        ],
    )
    .run(favicon::run);
    assert_eq!(
        summary(&generated),
        (
            true,
            false,
            Severity::Info,
            "All icons and manifest present"
        )
    );
    let not_generated = Project::new(
        "next",
        &[
            ("app/icons.tsx", "x"),
            ("app/apple-icon.png.bak", "x"),
            ("app/node_modules/x/icon.tsx", "x"),
            ("app/manifest.json.ts.map", "x"),
        ],
    )
    .run(favicon::run);
    assert_eq!(
        not_generated.message,
        "Missing: favicon, apple-touch-icon, web manifest"
    );
}

#[test]
fn a_blocked_site_leaves_what_the_source_lacks_unverified() {
    let blocked = site(&[("/", "403 Forbidden", "text/html", "<html>blocked</html>")]);
    let r = Project::new("static", &[("public/favicon.ico", "x")])
        .production(&blocked)
        .run(favicon::run);
    assert_eq!(
        summary(&r),
        (
            false,
            true,
            Severity::Warn,
            "Could not verify apple-touch-icon, web manifest: prod: blocked (HTTP 403), and not found in source"
        )
    );
}

#[cfg(unix)]
#[test]
fn an_icon_listed_in_a_directory_that_cannot_be_searched_does_not_count() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let project = Project::new(
        "next",
        &[
            ("app/locked/icon.tsx", "x"),
            ("app/locked/apple-icon.tsx", "x"),
            ("app/locked/manifest.ts", "x"),
        ],
    );
    let locked = project.dir.path().join("app/locked");
    std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o400)).unwrap();
    let result = project.run(favicon::run);
    std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(
        result.message,
        "Missing: favicon, apple-touch-icon, web manifest"
    );
}
