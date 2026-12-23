//! Keeps the interface consistent: looks live in `style` and `components`, screens only put
//! components together, and the gallery shows every component there is.

use std::fs;
use std::path::{Path, PathBuf};

fn sources(dir: &str) -> Vec<(PathBuf, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(dir);
    let mut found = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let code = fs::read_to_string(&path).unwrap();
                found.push((path, code));
            }
        }
    }
    assert!(!found.is_empty());
    found
}

/// `text(` is used in ` text(`, not in `age_text(`.
fn uses(code: &str, what: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(what)
        .any(|(at, _)| !what.starts_with(word) || !code[..at].chars().next_back().is_some_and(word))
}

fn refuse(dir: &str, banned: &[&str], instead: &str) {
    let mut wrong = Vec::new();
    for (path, code) in sources(dir) {
        for (n, line) in code.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            for what in banned.iter().filter(|b| uses(code, b)) {
                wrong.push(format!("{}:{}: {what}", path.display(), n + 1));
            }
        }
    }
    assert!(wrong.is_empty(), "{instead}\n{}", wrong.join("\n"));
}

#[test]
fn screens_set_no_looks_of_their_own() {
    let banned = [
        // Colours, text and corners.
        ".fill(",
        ".hover_fill(",
        ".color(",
        ".border(",
        ".shadow(",
        ".font(",
        ".radius(",
        "Color",
        "TextStyle",
        "text(",
        "rich(",
        // Sizes and spacing.
        ".w(",
        ".h(",
        ".size(",
        ".gap(",
        ".padding(",
        ".p(",
        ".px(",
        ".py(",
        ".pt(",
        ".pb(",
        ".pl(",
        ".pr(",
        ".m(",
        ".mx(",
        ".my(",
        ".mt(",
        ".mb(",
        ".ml(",
        ".mr(",
        "space::",
        "radius::",
        " row()",
        " col()",
        " el()",
    ];
    refuse("views", &banned, "make or extend a component for this:");
}

#[test]
fn components_take_colours_and_text_styles_from_the_theme() {
    let banned = [
        "srgb",
        "Color::WHITE",
        "Color::BLACK",
        "TextStyle::new",
        "Color::rgb",
    ];
    refuse("components", &banned, "add it to style.rs:");
}

#[test]
fn the_gallery_shows_every_component() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let exports = fs::read_to_string(src.join("components/mod.rs")).unwrap();
    let gallery = fs::read_to_string(src.join("gallery.rs")).unwrap();
    let names: Vec<&str> = exports
        .split("pub use ")
        .skip(1)
        .flat_map(|e| {
            e.split(';')
                .next()
                .unwrap()
                .split("::")
                .nth(1)
                .unwrap()
                .split(',')
        })
        .map(|n| n.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
        // A constant is a name, not something to see.
        .filter(|n| n.chars().any(char::is_lowercase))
        .collect();
    assert!(names.len() > 15, "{names:?}");
    let missing: Vec<_> = names
        .iter()
        .filter(|n| {
            let uses = ["(", "::<", " {"].map(|after| format!("{n}{after}"));
            !uses.iter().any(|used| gallery.contains(used))
        })
        .collect();
    assert!(missing.is_empty(), "not in gallery.rs: {missing:?}");
}
