use super::parse_rendered_html;
use std::time::{Duration, Instant};

#[test]
fn reads_head_signals_whatever_the_markup_style() {
    let doc = parse_rendered_html(
        br#"<!doctype html>
<html LANG="en-US">
<head>
	<title>  My Site  </title>
	<meta content="https://x.test/og.png" property="OG:IMAGE">
	<meta name='twitter:card' content='summary_large_image' />
	<meta
		name="viewport"
		content="width=device-width, initial-scale=1">
	<meta name=description content="hi">
	<link href="/feed.xml" rel="alternate">
	<link rel="SHORTCUT ICON" href=/favicon.ico>
	<link rel="canonical" href="https://x.test/">
	<script type="application/ld+json">{"@context":"https://schema.org"}</script>
</head>
<body><p>unclosed"#,
    );
    assert_eq!(doc.title, "My Site");
    assert_eq!(doc.html_lang, "en-US");
    assert_eq!(doc.meta("og:image"), "https://x.test/og.png");
    assert_eq!(doc.meta("twitter:card"), "summary_large_image");
    assert_eq!(
        doc.meta_name["viewport"],
        "width=device-width, initial-scale=1"
    );
    assert_eq!(doc.meta_name["description"], "hi");
    assert_eq!(doc.link_href("icon"), "/favicon.ico");
    assert_eq!(doc.link_href("canonical"), "https://x.test/");
    assert_eq!(doc.link_href("alternate"), "/feed.xml");
    assert!(!doc.has_link_rel("manifest"));
    assert!(doc.has_json_ld);
    assert!(!doc.has_meta("og:url"));
}

#[test]
fn garbage_yields_nothing() {
    for input in ["", "not html at all", "<><<<meta", "<meta name=>"] {
        let doc = parse_rendered_html(input.as_bytes());
        assert!(!doc.has_meta("og:image"), "{input}");
        assert_eq!(doc.title, "", "{input}");
        assert!(!doc.has_json_ld, "{input}");
    }
}

#[test]
fn markup_inside_scripts_comments_and_styles_is_text() {
    let doc = parse_rendered_html(
        br#"<head>
<script>document.write('<meta name="description" content="from js">')</script>
<!-- <meta property="og:title" content="commented"> -->
<style>a::after { content: '<link rel=icon href=/x.ico>' }</style>
<noscript><meta name="robots" content="noindex"></noscript>
<noframes><meta name="author" content="frames"></noframes>
<title>Real</title>
</head>"#,
    );
    assert_eq!(doc.meta("description"), "");
    assert_eq!(doc.meta("og:title"), "");
    assert_eq!(doc.link_href("icon"), "");
    assert_eq!(doc.meta("robots"), "");
    assert_eq!(doc.meta("author"), "");
    assert_eq!(doc.title, "Real");
}

#[test]
fn character_references_are_decoded_in_values_and_titles() {
    let doc = parse_rendered_html(
        b"<title>Tom &amp; Jerry&#39;s &copy;</title><meta name=description content=\"a &lt;b&gt; &quot;c&quot;\">",
    );
    assert_eq!(doc.title, "Tom & Jerry's \u{a9}");
    assert_eq!(doc.meta("description"), "a <b> \"c\"");
}

#[test]
fn the_page_title_is_the_first_non_empty_one_in_the_head() {
    let doc = parse_rendered_html(b"<head><title>  </title><title>Second</title></head>");
    assert_eq!(doc.title, "Second");
    let doc = parse_rendered_html(b"<head></head><body><svg><title>Logo</title></svg></body>");
    assert_eq!(doc.title, "");
    let doc = parse_rendered_html(b"<head><title/>Not a title</title></head>");
    assert_eq!(doc.title, "");
}

#[test]
fn the_first_non_empty_href_wins_per_rel() {
    let doc = parse_rendered_html(
        b"<link rel=icon href=' '><link rel='icon icon' href=' /a.ico '><link rel=icon href=/b.ico>",
    );
    assert_eq!(doc.link_href("ICON"), "/a.ico");
}

#[test]
fn an_empty_meta_does_not_shadow_a_later_full_one() {
    let doc = parse_rendered_html(
        b"<meta name=description content=\"\"><meta name=description content=\"Real\"><meta name=description content=\"Late\">",
    );
    assert_eq!(doc.meta("description"), "Real");
}

#[test]
fn a_repeated_attribute_keeps_its_last_value() {
    let doc = parse_rendered_html(b"<meta name=description content=first content=second>");
    assert_eq!(doc.meta("description"), "second");
}

#[test]
fn json_ld_must_parse_and_name_schema_data() {
    for (script, want) in [
        (r#"{"@type":"Organization"}"#, true),
        ("  ", false),
        (r#"{"@context":"https://schema.org""#, false),
        (r#"{"name":"no schema keys"}"#, false),
    ] {
        let page = format!(r#"<script type="application/ld+json">{script}</script>"#);
        assert_eq!(
            parse_rendered_html(page.as_bytes()).has_json_ld,
            want,
            "{script}"
        );
    }
    let page = br#"<script type="application/ld+json"></script><script type="application/ld+json">{"@context":"x"}</script>"#;
    assert!(parse_rendered_html(page).has_json_ld);
}

#[test]
fn hostile_markup_finishes_quickly() {
    let nested = "<div>".repeat(200_000) + "<title>Deep</title>";
    let giant_attr = format!(
        "<meta name=description content=\"{}\">",
        "a".repeat(4 << 20)
    );
    let unclosed = "<a href='".to_string() + &"x".repeat(1 << 20);
    let comments = "<!--".repeat(100_000);
    for page in [nested, giant_attr, unclosed, comments] {
        let start = Instant::now();
        let _ = parse_rendered_html(page.as_bytes());
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "took {:?}",
            start.elapsed()
        );
    }
    let giant = parse_rendered_html(
        format!("<meta name=d content=\"{}\">", "a".repeat(4 << 20)).as_bytes(),
    );
    assert_eq!(giant.meta("d").len(), 4 << 20);
}

#[test]
fn many_rel_tokens_share_one_href() {
    let rels: Vec<String> = (0..200_000).map(|i| format!("r{i}")).collect();
    let href = "h".repeat(1 << 20);
    let page = format!("<link rel=\"{} icon\" href=\"{href}\">", rels.join(" "));
    let start = Instant::now();
    let doc = parse_rendered_html(page.as_bytes());
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "took {:?}",
        start.elapsed()
    );
    assert_eq!(doc.link_href("icon"), href);
    assert_eq!(doc.link_href("r199999"), href);
    assert_eq!(doc.link_href("manifest"), "");
}
