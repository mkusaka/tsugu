//! Stateless, bounded context from the current buffer. Never scan the file system.
use crate::Request;
use std::collections::BTreeSet;
const SYMBOL_LIMIT: usize = 32;

// Share one visit budget across nested declaration lists. Walking backward
// favors definitions near the caret after reserving space for editor symbols.
fn declarations<'a>(
    list: tree_sitter::Node<'_>,
    source: &'a str,
    qualifier: Option<&str>,
    names: &mut BTreeSet<&'a str>,
    remaining: &mut usize,
    depth: usize,
) -> bool {
    for i in (0..list.named_child_count()).rev() {
        if *remaining == 0 || (qualifier.is_none() && names.len() >= SYMBOL_LIMIT) {
            break;
        }
        *remaining -= 1;
        let Some(item) = list.named_child(i) else {
            continue;
        };
        // Use the name bound by an import, never the source path or
        // the original spelling behind an alias. Do not resolve globs.
        let binding = if item.kind() == "use_declaration" {
            item.child_by_field_name("argument").unwrap_or(item)
        } else {
            item
        };
        let name = match binding.kind() {
            "use_as_clause" => binding.child_by_field_name("alias"),
            "identifier" if item.kind() == "use_declaration" || list.kind() == "use_list" => {
                Some(binding)
            }
            _ => binding.child_by_field_name("name"),
        };
        // Error recovery can expose the incomplete path at the caret as
        // a top-level item. Its final token is not a prior declaration.
        let name = name
            .filter(|node| node.end_byte() < source.len())
            .and_then(|node| node.utf8_text(source.as_bytes()).ok());
        // A resolved Type:: path must not compete with bare function,
        // provider or struct names. Never truncate a large variant list
        // into a false unique match. Propagate resolution to the root.
        if binding.kind() == "enum_item" && qualifier.is_some() && qualifier == name {
            names.clear();
            if let Some(body) = binding.child_by_field_name("body").filter(|body| {
                !body.has_error() && body.named_child_count() <= (*remaining).min(SYMBOL_LIMIT)
            }) {
                declarations(body, source, None, names, remaining, 0);
            }
            return true;
        }
        if names.len() < SYMBOL_LIMIT {
            if let Some(id) = name.filter(|id| !id.is_empty() && *id != "_") {
                names.insert(id);
            }
        }
        if depth > 0 {
            let nested = match binding.kind() {
                "scoped_use_list" => binding.child_by_field_name("list"),
                "use_list" => Some(binding),
                _ => binding
                    .child_by_field_name("body")
                    .filter(|body| body.kind() == "declaration_list"),
            };
            if let Some(body) = nested {
                let nested_path = qualifier.and_then(|path| {
                    if binding.kind() != "mod_item" {
                        return None;
                    }
                    path.strip_prefix(name?)?.strip_prefix("::")
                });
                if declarations(body, source, nested_path, names, remaining, depth - 1) {
                    return true;
                }
            }
        }
    }
    false
}

pub fn enrich(r: &Request) -> String {
    enrich_cancellable(r, &|| false).unwrap_or_else(|| r.prefix.clone())
}

/// Stop expensive parsing before claiming a model request. The caller
/// checks cancellation at entry and before using the returned prompt.
pub fn enrich_cancellable(r: &Request, cancel: &dyn Fn() -> bool) -> Option<String> {
    Some(format_prompt(r, collect_names(r, cancel)?))
}

fn rust_tree(prefix: &str, suffix: &str, cancel: &dyn Fn() -> bool) -> Option<tree_sitter::Tree> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .ok()?;
    let mut progress = |_: &tree_sitter::ParseState| {
        // Prevent an unwinding callback from crossing the C parser.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(cancel)).unwrap_or(true)
    };
    let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);
    parser.parse_with_options(
        &mut |offset, _| {
            if offset < prefix.len() {
                &prefix.as_bytes()[offset..]
            } else {
                suffix
                    .as_bytes()
                    .get(offset - prefix.len()..)
                    .unwrap_or_default()
            }
        },
        None,
        Some(options),
    )
}

// These languages do not have parsers in the daemon. Handle just a line
// returning a bare name, optionally wrapped by an existing pair of parens.
// Skip contexts that could put the line in a multiline literal or comment.
fn simple_return_operand(r: &Request) -> bool {
    let spaces = [' ', '\t'];
    let Some((before, line)) = r.prefix.rsplit_once('\n') else {
        return false;
    };
    if before.trim_end().ends_with('\\') {
        return false;
    }
    match r.language.as_str() {
        "python" if !before.contains("\"\"\"") && !before.contains("'''") => {}
        "javascript" | "typescript" if !before.contains("/*") && !before.contains('`') => {}
        _ => return false,
    }
    let Some(value) = line.trim_matches(spaces).strip_prefix("return") else {
        return false;
    };
    if !value.starts_with(spaces) {
        return false;
    }
    let value = value.trim_start_matches(spaces);
    let right = r.suffix.trim_start_matches(spaces);
    let name = match value.strip_prefix('(') {
        Some(inner) if right.starts_with(')') => inner.trim_start_matches(spaces),
        None if right.is_empty() || right.starts_with([';', '\r', '\n']) => value,
        _ => return false,
    };
    name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
        && name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric())
}

/// Delay a soft preview cutoff only for an operator that follows a real
/// operand. A string, comment or macro can contain the same characters.
pub fn needs_operand(r: &Request, text: &str, cancel: &dyn Fn() -> bool) -> bool {
    let spaces = [' ', '\t'];
    if !matches!(text.trim_matches(spaces), "+" | "-" | "*" | "/" | "%")
        || !(text.starts_with(spaces) || r.prefix.ends_with(spaces))
    {
        return false;
    }
    let end = r.prefix.trim_end_matches(spaces).len();
    if end == 0 || cancel() {
        return false;
    }
    if r.language != "rust" {
        return simple_return_operand(r);
    }
    let Some(tree) = rust_tree(&r.prefix, &r.suffix, cancel) else {
        return false;
    };
    let Some(operand) = tree
        .root_node()
        .named_descendant_for_byte_range(end - 1, end)
    else {
        return false;
    };
    operand.end_byte() == end
        && matches!(
            operand.kind(),
            "identifier" | "integer_literal" | "float_literal"
        )
        && operand.parent().is_some_and(|node| {
            !node.has_error()
                && matches!(
                    node.kind(),
                    "block" | "binary_expression" | "return_expression" | "expression_statement"
                )
        })
}

fn collect_names<'a>(r: &'a Request, cancel: &dyn Fn() -> bool) -> Option<BTreeSet<&'a str>> {
    if comment_marker(&r.language).is_none() {
        return Some(BTreeSet::new());
    }
    let mut identifiers: BTreeSet<_> = r.symbols.split_whitespace().take(SYMBOL_LIMIT).collect();
    let qualifier = identifier_edges(r)
        .and_then(|(left, _)| r.prefix.strip_suffix(left))
        .and_then(|head| head.strip_suffix("::"))
        .and_then(|path| path.rsplit(|c| c != ':' && separator(c)).next())
        .map(|path| path.strip_prefix("crate::").unwrap_or(path));
    if r.language == "rust" && (identifiers.len() < SYMBOL_LIMIT || qualifier.is_some()) {
        let tree = rust_tree(&r.prefix, "", cancel)?;
        declarations(
            tree.root_node(),
            &r.prefix,
            qualifier,
            &mut identifiers,
            &mut 128,
            4,
        );
    }
    // A list of one-letter arguments in the symbol header can cause a
    // small FIM model to echo the next name without an intervening operator.
    // Omit only plain parameters already visible in the enclosing signature.
    // The original provider symbols remain part of the replay key.
    if r.language == "rust"
        && identifiers.iter().any(|name| name.len() == 1)
        && r.prefix.contains("fn")
        && r.suffix.contains('}')
    {
        let tree = rust_tree(&r.prefix, &r.suffix, cancel)?;
        let caret = r.prefix.len();
        // Inspect the expression immediately before the caret. Including
        // the following delimiter in the range can skip a nested closure.
        let at = tree
            .root_node()
            .named_descendant_for_byte_range(caret - 1, caret);
        let expression =
            |node: tree_sitter::Node<'_>| matches!(node.kind(), "identifier" | "binary_expression");
        let parameters = std::iter::successors(at, |node| node.parent())
            .take(12)
            .find(|node| !expression(*node))
            .filter(|block| {
                block.kind() == "block"
                    && block.end_byte() > caret
                    && block.named_child_count() <= 1
                    && block.named_child(0).is_none_or(expression)
            })
            .and_then(|block| block.parent())
            .filter(|parent| parent.kind() == "function_item")
            .and_then(|function| function.child_by_field_name("parameters"))
            .filter(|params| !params.has_error() && params.named_child_count() <= 128);
        if let Some(params) = parameters {
            let mut cursor = params.walk();
            for parameter in params.named_children(&mut cursor) {
                if let Some(name) = parameter
                    .child_by_field_name("pattern")
                    .filter(|p| p.kind() == "identifier" && p.byte_range().len() == 1)
                    .and_then(|p| p.utf8_text(r.prefix.as_bytes()).ok())
                {
                    identifiers.remove(name);
                }
            }
        }
    }
    Some(identifiers)
}

fn format_prompt(r: &Request, identifiers: BTreeSet<&str>) -> String {
    if identifiers.is_empty() {
        return r.prefix.clone();
    }
    let Some(comment) = comment_marker(&r.language) else {
        return r.prefix.clone();
    };
    format!(
        "{comment} Symbols: {}\n{}",
        identifiers.into_iter().collect::<Vec<_>>().join(", "),
        r.prefix
    )
}

fn comment_marker(language: &str) -> Option<&'static str> {
    match language {
        "python" | "ruby" | "shellscript" => Some("#"),
        "rust" | "javascript" | "javascriptreact" | "typescript" | "typescriptreact" | "go"
        | "cpp" | "c" | "java" => Some("//"),
        _ => None,
    }
}

// Treat non-ASCII neighbors conservatively so we never split a Unicode identifier.
fn separator(c: char) -> bool {
    c.is_ascii() && !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
}

fn identifier_edges(r: &Request) -> Option<(&str, &str)> {
    if r.symbols.split_whitespace().nth(SYMBOL_LIMIT).is_some() {
        return None;
    }
    let left = r.prefix.rsplit(separator).next()?;
    if !(4..=63).contains(&left.len()) || !left.is_ascii() || left.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    Some((left, r.suffix.split(separator).next()?))
}

// An unfinished Rust function often parses as an ERROR node with no
// reliable block boundaries. Only try a second parse when an earlier
// binding could match. Consult the suffix for scope, never for new names.
fn local_bindings<'a>(
    r: &'a Request,
    (left, right): (&str, &str),
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<&'a str>> {
    let before = r.prefix.strip_suffix(left)?;
    if r.language != "rust"
        || before.ends_with('.')
        || before.ends_with("::")
        || !r.suffix.contains('}')
        || !before.contains("fn")
        || !before.contains(left)
        || cancel()
    {
        return None;
    }
    let tree = rust_tree(&r.prefix, &r.suffix, cancel)?;
    let end = r.prefix.len() + right.len();
    let token = tree
        .root_node()
        .named_descendant_for_byte_range(before.len(), end)?;
    if token.kind() != "identifier" || token.start_byte() != before.len() || token.end_byte() != end
    {
        return None;
    }
    let mut node = token.parent()?;
    match node.kind() {
        "block"
        | "arguments"
        | "binary_expression"
        | "expression_statement"
        | "return_expression" => {}
        "let_declaration" if node.child_by_field_name("value") == Some(token) => {}
        _ => return None,
    }
    for _ in 0..12 {
        if node.kind() == "block" {
            let function = node.parent()?;
            if function.kind() != "function_item"
                || node.has_error()
                || node.named_child_count() > 128
            {
                return None;
            }
            let parameters = function.child_by_field_name("parameters")?;
            if parameters.has_error() || parameters.named_child_count() > 128 {
                return None;
            }
            // Only plain bindings in the enclosing function. Parameter
            // types, receivers, destructuring and adjacent functions do
            // not contribute names. Locals and arguments compete together.
            let mut args = parameters.walk();
            let mut body = node.walk();
            let patterns = parameters
                .named_children(&mut args)
                .filter(|item| item.kind() == "parameter")
                .chain(
                    node.named_children(&mut body)
                        .take_while(|item| item.end_byte() <= before.len())
                        .filter(|item| item.kind() == "let_declaration"),
                )
                .filter_map(|item| item.child_by_field_name("pattern"));
            let mut names = Vec::new();
            for pattern in patterns {
                let text = pattern.utf8_text(r.prefix.as_bytes()).ok()?;
                if pattern.kind() == "identifier" {
                    names.push(text);
                } else if text.contains(left) {
                    // A skipped destructuring may also bind this prefix.
                    return None;
                }
            }
            return Some(names);
        }
        // These expressions can introduce nearer bindings without a
        // nested block between the identifier and the function body.
        if matches!(
            node.kind(),
            "closure_expression" | "match_arm" | "let_chain"
        ) {
            return None;
        }
        node = node.parent()?;
    }
    None
}

fn missing_middle<'a>(
    r: &'a Request,
    (left, right): (&str, &str),
    identifiers: &BTreeSet<&'a str>,
    cancel: &dyn Fn() -> bool,
) -> Option<&'a str> {
    let locals = local_bindings(r, (left, right), cancel).unwrap_or_default();
    let mut candidate = None;
    for name in identifiers.iter().copied().chain(locals) {
        let Some(middle) = name
            .strip_prefix(left)
            .and_then(|rest| rest.strip_suffix(right))
        else {
            continue;
        };
        if middle.is_empty()
            || name.len() > 64
            || !name.is_ascii()
            || name.contains(separator)
            || candidate.is_some_and(|prior| prior != middle)
        {
            return None;
        }
        candidate = Some(middle);
    }
    candidate
}

/// A full request can still complete a name while the model is unavailable.
/// Check the text at the caret before spending time on Rust parsing.
pub fn fallback_name(r: &Request, cancel: &dyn Fn() -> bool) -> Option<String> {
    if (r.language != "rust" && r.symbols.is_empty()) || cancel() {
        return None;
    }
    let edges = identifier_edges(r)?;
    let identifiers = collect_names(r, cancel)?;
    let middle = missing_middle(r, edges, &identifiers, cancel)?;
    (!cancel()).then(|| middle.to_owned())
}

/// Stop at a complete copy of the right context, or the longest overlap
/// when the host supplied more text than the remembered continuation.
pub fn history_cut(value: &str, suffix: &str) -> usize {
    // Punctuation and closing delimiters can also occur inside a phrase.
    // Prefer the exact ending when the same suffix appears more than once.
    if let Some(head) = value.strip_suffix(suffix) {
        return head.len();
    }
    if let Some(cut) = value.find(suffix) {
        return cut;
    }
    let start = value.len().saturating_sub(suffix.len());
    value
        .char_indices()
        .find_map(|(i, _)| (i >= start && suffix.starts_with(&value[i..])).then_some(i))
        .unwrap_or(value.len())
}

#[test]
fn history_preserves_right_context() {
    for (value, suffix, expected) in [
        ("日本語です。", "です。続き", "日本語"),
        ("確認済み。共有します。", "。", "確認済み。共有します"),
        ("Done. Next.", ".", "Done. Next"),
        ("f(g())", ")", "f(g()"),
        ("日本語です。", "日本語です。続き", ""),
        ("return add(x);", ");\n}", "return add(x"),
        ("line one\nline two", "\n", "line one"),
        ("✈️行き", "行き先", "✈️"),
        ("mississippi", "ississippi.", "m"),
        ("aaaa", "aaab", "a"),
        ("また明日", "明後日", "また明日"),
        ("plain", "", "plain"),
    ] {
        assert_eq!(&value[..history_cut(value, suffix)], expected);
    }
}

/// Reuse a previous continuation only for a non-trivial matching line prefix.
pub fn repeat(prefix: &str, suffix: &str) -> String {
    repeat_line(prefix, suffix, false, false)
}

pub fn repeat_for(r: &Request) -> String {
    repeat_line(&r.prefix, &r.suffix, r.language == "text", false)
}

pub enum Preview {
    Local(String),
    Prompt(String),
}

/// Prefer a repeated line with a unique insertion, then a unique name.
/// Preserve the prefix context on a miss so inference can reuse it.
pub fn prepare_preview(r: &Request, cancel: &dyn Fn() -> bool) -> Option<Preview> {
    let line = repeat_line(&r.prefix, &r.suffix, r.language == "text", true);
    if !line.is_empty() {
        return Some(Preview::Local(line));
    }
    let identifiers = collect_names(r, cancel)?;
    if let Some(middle) =
        identifier_edges(r).and_then(|edges| missing_middle(r, edges, &identifiers, cancel))
    {
        return Some(Preview::Local(middle.to_owned()));
    }
    Some(Preview::Prompt(format_prompt(r, identifiers)))
}

fn repeat_line(prefix: &str, suffix: &str, prose: bool, unique: bool) -> String {
    let Some((before, last)) = prefix.rsplit_once('\n') else {
        return String::new();
    };
    let key = last.trim_start();
    if key.chars().count() < 4 {
        return String::new();
    }
    let end = suffix.lines().next().unwrap_or_default();
    let mut candidates = before.lines().rev().filter_map(|line| {
        let tail = line.trim_start().strip_prefix(key)?;
        // Code requires an exact line ending. In prose the host can
        // include a following sentence beyond the repeated phrase.
        let text = if prose && !end.is_empty() {
            let cut = history_cut(tail, end);
            if cut == tail.len() {
                return None;
            }
            &tail[..cut]
        } else {
            tail.strip_suffix(end)?
        };
        Some(text)
    });
    if unique {
        if let Some(first) = candidates.next() {
            if first.len() <= 512
                && !first.trim().is_empty()
                && candidates.all(|text| text == first)
            {
                return first.to_owned();
            }
        }
        return String::new();
    }
    candidates
        .find(|text| !text.is_empty() && text.len() <= 512)
        .unwrap_or_default()
        .to_owned()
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

#[test]
fn rust_context_covers_methods_without_collecting_local_code() {
    let r = Request {
        prefix: "mod util { trait Job { fn run(&self); } impl Task { fn start() { fn private() {} } } }\nfn entry() {}\n".into(),
        language: "rust".into(),
        symbols: "run external".into(),
        ..Default::default()
    };
    assert_eq!(
        enrich(&r),
        format!(
            "// Symbols: Job, entry, external, run, start, util\n{}",
            r.prefix
        )
    );
}

#[test]
fn provider_symbols_take_priority_then_nearest_declarations() {
    let mut r = Request {
        prefix: (0..200).map(|i| format!("fn a{i}() {{}}\n")).collect(),
        language: "rust".into(),
        ..Default::default()
    };
    for n in [32, 31] {
        r.symbols = (0..n).map(|i| format!("z{i} ")).collect();
        let prompt = enrich(&r);
        let header = prompt.lines().next().unwrap();
        assert_eq!(header.split(", ").count(), 32);
        assert!(header.contains("z30"));
        assert_eq!(header.contains("a199"), n == 31);
    }
}

#[test]
fn interrupt_rust_parse_without_reusing_partial_symbols() {
    let r = Request {
        prefix: (0..1000).map(|i| format!("fn task{i}() {{}}\n")).collect(),
        language: "rust".into(),
        ..Request::default()
    };
    let checks = std::cell::Cell::new(0);
    let interrupted = enrich_cancellable(&r, &|| {
        checks.set(checks.get() + 1);
        checks.get() >= 2
    });
    assert!(interrupted.is_none());
    assert_eq!(checks.get(), 2);
    let live = enrich_cancellable(&r, &|| false).unwrap();
    assert!(live.lines().next().unwrap().contains("task999"));
    assert!(live.ends_with(&r.prefix));
}

#[test]
fn repeated_prose_preserves_the_next_sentence_and_requires_overlap() {
    let mut r = Request {
        prefix: "資料を送ります。\n資料を送".into(),
        suffix: "。次の文です。".into(),
        language: "text".into(),
        ..Request::default()
    };
    assert_eq!(repeat_for(&r), "ります");
    r.suffix = " unrelated".into();
    assert_eq!(repeat_for(&r), "");
    r.prefix = "println!(x);\nprint".into();
    r.language = "rust".into();
    r.suffix = "; }".into();
    assert_eq!(repeat_for(&r), "");
}

#[test]
fn rust_imports_supply_only_visible_names_and_aliases() {
    let mut r = Request {
        language: "rust".into(),
        prefix: concat!(
            "use std::{collections::{HashMap, BTreeMap as IndexTable}, io::*, fmt::Debug as _};\n",
            "pub use crate::jobs::render_state;\n",
            "fn other() { use private::LocalOnly; }\n",
            "fn main() { let table = Hash",
        )
        .into(),
        suffix: "::new(); }".into(),
        ..Default::default()
    };
    let prompt = enrich(&r);
    let header = prompt.lines().next().unwrap();
    for expected in ["HashMap", "IndexTable", "render_state"] {
        assert!(header.contains(expected), "{header}");
    }
    for hidden in [
        "BTreeMap",
        "Debug",
        "LocalOnly",
        "jobs",
        "collections",
        "std",
        "*",
        ", _,",
    ] {
        assert!(!header.contains(hidden), "{header}");
    }
    assert!(
        matches!(prepare_preview(&r, &|| false), Some(Preview::Local(insert)) if insert == "Map")
    );
    r.prefix.insert_str(0, "use std::collections::HashSet;\n");
    assert!(matches!(
        prepare_preview(&r, &|| false),
        Some(Preview::Prompt(_))
    ));
    r.prefix = "use mylib::Table as IndexTable;\nfn run() { let table = Inde".into();
    assert!(
        matches!(prepare_preview(&r, &|| false), Some(Preview::Local(insert)) if insert == "xTable")
    );
}

#[test]
fn react_language_modes_keep_the_same_symbol_context_as_script_files() {
    for language in [
        "javascript",
        "javascriptreact",
        "typescript",
        "typescriptreact",
    ] {
        let r = Request {
            language: language.into(),
            prefix: "const card = <UserProf".into(),
            suffix: "Card />".into(),
            symbols: "UserProfileCard UserProfileList".into(),
            ..Default::default()
        };
        assert!(enrich(&r).starts_with("// Symbols: UserProfileCard, UserProfileList\n"));
        assert_eq!(fallback_name(&r, &|| false).as_deref(), Some("ile"));
        assert!(
            matches!(prepare_preview(&r, &|| false), Some(Preview::Local(name)) if name == "ile")
        );
    }
}

#[test]
fn rust_enum_variants_require_a_matching_qualifier_and_an_unambiguous_suffix() {
    let mut r = Request {
        language: "rust".into(),
        prefix: "enum State { Running, Runner, Paused { until: u64 } } fn main() { State::Runn"
            .into(),
        ..Default::default()
    };
    assert!(fallback_name(&r, &|| false).is_none());
    r.suffix = "g; }".into();
    assert_eq!(fallback_name(&r, &|| false).as_deref(), Some("in"));
    r.prefix = r.prefix.replace("State::Runn", "Other::Runn");
    assert!(!enrich(&r).lines().next().unwrap().contains("Running"));
    r.prefix = r.prefix.replace("Other::Runn", "State::Paus");
    r.suffix = " { until: 1 }; }".into();
    assert_eq!(fallback_name(&r, &|| false).as_deref(), Some("ed"));
    r.symbols = (0..32).map(|i| format!("Paus{i} ")).collect();
    assert_eq!(fallback_name(&r, &|| false).as_deref(), Some("ed"));
    r.prefix = format!(
        "enum State {{ Paused, {} }} fn main() {{ State::Paus",
        (0..32).map(|i| format!("Else{i}, ")).collect::<String>()
    );
    assert!(fallback_name(&r, &|| false).is_none());
}

#[test]
fn local_binding_completion_never_enriches_the_prompt_or_uses_future_names() {
    let source = "fn run() { { let render_scene = 1; } let mut render_state = 2; ";
    for (left, right, expected) in [
        ("rend", " }", Some("er_state")),
        ("consume(rend", "_state); }", Some("er")),
        ("rend", "; let render_other = 0; }", Some("er_state")),
        ("let rend", " = 3; }", None),
        ("let action = || consume(rend", "); }", None),
        ("State::rend", " }", None),
        ("let text = \"rend", "\"; }", None),
        ("// rend", "\n}", None),
        ("rend", "", None),
    ] {
        let r = Request {
            language: "rust".into(),
            prefix: format!("{source}{left}"),
            suffix: right.into(),
            ..Default::default()
        };
        assert_eq!(fallback_name(&r, &|| false).as_deref(), expected, "{left}");
        let prompt = enrich(&r);
        let header = prompt.strip_suffix(&r.prefix).unwrap();
        assert!(!header.contains("render_state") && !header.contains("render_scene"));
    }
}

#[test]
fn parameter_preview_respects_scope_and_ambiguity() {
    let function = "fn run(mut render_state: i32, count: usize) { ";
    for (before, after, expected) in [
        ("rend", " }", Some("er_state")),
        ("consume(rend", "_state); }", Some("er")),
        ("let copy = rend", "_state; }", Some("er")),
        ("count + rend", "_state }", Some("er")),
        ("let render_scene = 0; rend", " }", None),
        ("let render_scene = 0; rend", "_state }", Some("er")),
        ("object.rend", " }", None),
        ("let f = || rend", " }", None),
        ("// rend", "\n}", None),
        ("} fn other() { rend", " }", None),
        ("} fn other(render_id: i32) { rend", " }", Some("er_id")),
        ("} fn other((render_x, _): (i32, i32)) { rend", " }", None),
        ("} fn other(x: render_type) { rend", " }", None),
    ] {
        let r = Request {
            language: "rust".into(),
            prefix: format!("{function}{before}"),
            suffix: after.into(),
            ..Default::default()
        };
        assert_eq!(
            fallback_name(&r, &|| false).as_deref(),
            expected,
            "{before}"
        );
        let preview = match prepare_preview(&r, &|| false).unwrap() {
            Preview::Local(text) => Some(text),
            Preview::Prompt(_) => None,
        };
        assert_eq!(preview.as_deref(), expected, "{before}");
        let prompt = enrich(&r);
        assert!(!prompt
            .strip_suffix(&r.prefix)
            .unwrap()
            .contains("render_state"));
    }
}

#[test]
fn parameter_preview_does_not_cross_binding_scopes() {
    for (before, after, expected) in [
        ("let render_state = 2; rend", " }", Some("er_state")),
        ("let (render_id, _) = pair; rend", " }", None),
        ("let (x, y) = pair; rend", " }", Some("er_state")),
        (
            "} fn next(render_state: i32, (render_id, _): (i32, i32)) { rend",
            " }",
            None,
        ),
        (
            "match x { Some(render_id) => consume(rend",
            "), _ => () } }",
            None,
        ),
        (
            "match x { Some(render_id) if rend",
            " == 1 => true, _ => false } }",
            None,
        ),
        ("if let Some(render_id) = opt && rend", " != 0 {} }", None),
        ("let f = |render_id| rend", " + 1; }", None),
        ("{ let render_id = 1; rend", " } }", None),
        ("fn nested(render_id: i32) { rend", " } }", Some("er_id")),
        ("foo!(rend", "); }", None),
        ("rend", "!(); }", None),
        (
            "} impl Job { fn run(&self, render_id: i32) { rend",
            " } }",
            Some("er_id"),
        ),
        (
            "} impl Job { fn run(&self, render_id: i32) { self.rend",
            " } }",
            None,
        ),
    ] {
        let r = Request {
            language: "rust".into(),
            prefix: format!("fn outer(render_state: i32) {{ {before}"),
            suffix: after.into(),
            ..Default::default()
        };
        assert_eq!(
            fallback_name(&r, &|| false).as_deref(),
            expected,
            "{before}"
        );
        let preview = match prepare_preview(&r, &|| false).unwrap() {
            Preview::Local(text) => Some(text),
            Preview::Prompt(_) => None,
        };
        assert_eq!(preview.as_deref(), expected, "{before}");
    }
}

#[test]
fn rust_model_header_skips_only_single_letter_parameters_in_the_enclosing_signature() {
    let mut request = Request {
        language: "rust".into(),
        prefix: "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
        suffix: "\n}\n".into(),
        symbols: "a b".into(),
        ..Default::default()
    };
    let whole = enrich(&request);
    assert_eq!(whole, request.prefix);
    for typed in ["a", "a ", "a +", "a + ", "a + b"] {
        request.prefix = format!("{whole}{typed}");
        assert_eq!(enrich(&request), request.prefix, "{typed}");
    }
    request.prefix = format!("{whole}a");
    assert_eq!(request.symbols, "a b");
    request.symbols = "x b a add".into();
    assert!(enrich(&request).starts_with("// Symbols: add, x\n"));
    for prefix in [
        "fn previous(a: i32) {}\nfn current() {\n    ",
        "fn run((a, b): (i32, i32)) {\n    ",
        "fn run(a: i32) { let f = |x| x",
        "fn run(a: i32) { foo!(a",
        "fn run(a: i32) { let a = 7; a",
        "fn run(a: i32) { { a",
        "fn run(a: i32) { output.",
    ] {
        request.prefix = prefix.into();
        request.suffix = if prefix.contains("foo!") {
            "); }"
        } else {
            "; }"
        }
        .into();
        assert!(enrich(&request).starts_with("// Symbols: a, "), "{prefix}");
    }
    request.language = "python".into();
    request.prefix = "def add(a, b):\n    a".into();
    assert!(enrich(&request).starts_with("# Symbols: a, "));
}

#[test]
fn soft_preview_waits_only_for_a_rust_operand_on_the_same_line() {
    let check = |prefix: &str, text: &str, suffix: &str| {
        let r = Request {
            language: "rust".into(),
            prefix: prefix.into(),
            suffix: suffix.into(),
            ..Default::default()
        };
        assert!(!needs_operand(&r, text, &|| true));
        needs_operand(&r, text, &|| false)
    };
    for op in ["+", "-", "*", "/", "%"] {
        assert!(check("fn f() { x", &format!(" {op}"), " }"));
        assert!(check("fn f() { x ", op, " }"));
        assert!(check("fn f() { 1\t", op, " }"));
        assert!(check("fn f() { a + x", &format!(" {op} "), " }"));
        assert!(!check("fn f() { x", &format!(" {op} y"), " }"));
    }
    for text in ["", "a +", "\n +", " +\n", "path::*", "x++", " //", " /*"] {
        assert!(!check("fn f() { x", text, " }"));
    }
    for (prefix, suffix) in [
        ("fn f() { // x", "\n    x }"),
        ("fn f() { /* x", " */ x }"),
        ("fn f() { println!(\"{x}", " = {}\", x); }"),
        ("fn f() { r#\"x", "\"# }"),
        ("fn f() { m!(x", ") }"),
        ("fn f() { x\n  ", " }"),
        ("fn f() { x", "yz }"),
    ] {
        assert!(!check(prefix, " +", suffix), "{prefix}");
    }
}

#[test]
fn preview_waits_for_simple_return_values_but_not_comments_or_literals() {
    let check = |language: &str, prefix: &str, suffix: &str| {
        let r = Request {
            language: language.into(),
            prefix: prefix.into(),
            suffix: suffix.into(),
            ..Default::default()
        };
        assert!(!needs_operand(&r, " +", &|| true));
        needs_operand(&r, " +", &|| false)
    };
    for language in ["javascript", "typescript", "python"] {
        assert!(check(language, "\n    return value_1", "\n"));
        assert!(check(language, "\r\n\treturn (x", ");\r\n"));
        assert!(!check(language, "\n    return (x", "\n"));
        assert!(!check(language, "\n    return x", "yz;"));
        assert!(!check(language, "\n    returnValue", "\n"));
        assert!(!check(language, "\n    return 'x", "'\n"));
        assert!(!check(language, "\n    return x // x", "\n"));
        assert!(!check(language, "\n    return x # x", "\n"));
        assert!(!check(language, "\\\n    return x", "\n"));
    }
    assert!(!check("typescript", "/*\n    return x", "\n*/"));
    assert!(!check("javascript", "const s = `\n    return x", "\n`;"));
    assert!(!check("python", "s = '''\n    return x", "\n'''"));
    assert!(!check("text", "\n    return x", "\n"));
}
