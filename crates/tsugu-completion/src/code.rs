//! Stateless, bounded context from the current buffer. Never scan the file system.
use crate::Request;
use std::collections::BTreeSet;
pub fn enrich(r: &Request) -> String {
    if r.language == "text" {
        return r.prefix.clone();
    }
    let mut identifiers: BTreeSet<_> = r.symbols.split_whitespace().take(32).collect();
    if r.language == "rust" {
        let mut parser = tree_sitter::Parser::new();
        if parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .is_ok()
        {
            if let Some(tree) = parser.parse(&r.prefix, None) {
                let mut cursor = tree.walk();
                for child in tree.root_node().named_children(&mut cursor).take(128) {
                    if let Some(name) = child.child_by_field_name("name") {
                        if let Ok(id) = name.utf8_text(r.prefix.as_bytes()) {
                            identifiers.insert(id);
                        }
                    }
                }
            }
        }
    }
    if identifiers.is_empty() {
        return r.prefix.clone();
    }
    let comment = match r.language.as_str() {
        "python" | "ruby" | "shellscript" => "#",
        "rust" | "javascript" | "typescript" | "go" | "cpp" | "c" | "java" => "//",
        _ => return r.prefix.clone(),
    };
    format!(
        "{comment} Symbols: {}\n{}",
        identifiers
            .into_iter()
            .take(32)
            .collect::<Vec<_>>()
            .join(", "),
        r.prefix
    )
}
/// Reuse a previous continuation only for a non-trivial matching line prefix.
pub fn repeat(prefix: &str, suffix: &str) -> String {
    let Some((before, last)) = prefix.rsplit_once('\n') else {
        return String::new();
    };
    let key = last.trim_start();
    if key.chars().count() < 4 {
        return String::new();
    }
    before
        .lines()
        .rev()
        .find_map(|line| {
            let tail = line.trim_start().strip_prefix(key)?;
            let end = suffix.lines().next().unwrap_or_default();
            let text = if end.is_empty() {
                tail
            } else {
                tail.strip_suffix(end)?
            };
            (!text.is_empty() && text.len() <= 512).then(|| text.to_owned())
        })
        .unwrap_or_default()
}
#[test]
fn context() {
    let r = Request {
        prefix: "fn add() {}\nfn main() {".into(),
        language: "rust".into(),
        symbols: "hello".into(),
        ..Request::default()
    };
    assert!(enrich(&r).starts_with("// Symbols: add, hello"));
    assert_eq!(repeat("println!(x);\n  print", ");"), "ln!(x");
    assert_eq!(repeat("abcde\nabc", ""), "");
}
