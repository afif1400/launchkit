use super::find_main_layout;
use std::fs;
use tempfile::TempDir;

fn project(files: &[&str]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "<html></html>").unwrap();
    }
    dir
}

fn layout(stack: &str, files: &[&str]) -> Option<String> {
    find_main_layout(project(files).path(), stack.as_bytes())
}

#[test]
fn sveltekit_remix_and_nuxt_layouts_are_found_even_under_stack_vite() {
    let cases = [
        ("remix", "app/root.tsx"),
        ("nuxt", "app.vue"),
        ("vite", "src/app.html"),
        ("vite", "app/root.tsx"),
    ];
    for (stack, file) in cases {
        assert_eq!(layout(stack, &[file]).as_deref(), Some(file), "{stack}");
    }
    assert_eq!(layout("remix", &[]), None);
}

#[test]
fn the_stack_s_own_layout_comes_before_the_shared_ones() {
    assert_eq!(
        layout("svelte", &["index.html", "src/app.html"]).as_deref(),
        Some("src/app.html")
    );
    assert_eq!(
        layout("unknown", &["index.html", "src/app.html"]).as_deref(),
        Some("index.html")
    );
}

#[test]
fn a_monorepo_app_s_layout_counts_before_the_shared_conventions() {
    assert_eq!(
        layout("next", &["index.php", "apps/web/app/layout.tsx"]).as_deref(),
        Some("apps/web/app/layout.tsx")
    );
    assert_eq!(
        layout(
            "next",
            &["packages/b/app/layout.js", "apps/z/app/layout.jsx"]
        )
        .as_deref(),
        Some("apps/z/app/layout.jsx")
    );
}

#[test]
fn a_theme_directory_matches_the_first_theme_in_sorted_order() {
    assert_eq!(
        layout(
            "wordpress",
            &[
                "wp-content/themes/zeta/header.php",
                "wp-content/themes/alpha/header.php",
                "wp-content/themes/beta/footer.php",
            ]
        )
        .as_deref(),
        Some("wp-content/themes/alpha/header.php")
    );
    assert_eq!(
        layout(
            "drupal",
            &["themes/custom/site/templates/layout/html.html.twig"]
        )
        .as_deref(),
        Some("themes/custom/site/templates/layout/html.html.twig")
    );
    assert_eq!(layout("ghost", &["content/themes/x/other.hbs"]), None);
}

#[test]
fn a_directory_with_a_layout_s_name_is_not_a_layout() {
    let dir = project(&[]);
    fs::create_dir_all(dir.path().join("index.html")).unwrap();
    fs::create_dir_all(dir.path().join("wp-content/themes/a/header.php")).unwrap();
    assert_eq!(find_main_layout(dir.path(), b"wordpress"), None);
}

#[cfg(unix)]
#[test]
fn a_symlinked_monorepo_app_is_not_searched() {
    let dir = project(&["elsewhere/app/layout.tsx"]);
    fs::create_dir(dir.path().join("apps")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("elsewhere"), dir.path().join("apps/web")).unwrap();
    assert_eq!(find_main_layout(dir.path(), b"next"), None);
}
