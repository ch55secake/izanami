use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub enum Language {
    Rust,
    Go,
}

impl Language {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Go => "go",
        }
    }

    pub fn for_path(path: &str) -> Option<Self> {
        if path.split('/').any(|part| {
            matches!(
                part,
                "vendor" | "generated" | "tests" | "testdata" | "target"
            )
        }) {
            return None;
        }
        let name = path.rsplit('/').next()?;
        if name == "tests.rs"
            || [
                "_tests.rs",
                "_test.rs",
                "_test.go",
                ".pb.go",
                ".gen.go",
                ".generated.rs",
            ]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        {
            return None;
        }
        match name.rsplit_once('.')?.1 {
            "rs" => Some(Self::Rust),
            "go" => Some(Self::Go),
            _ => None,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct Function {
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub parameters: usize,
    #[serde(flatten)]
    pub metrics: Metrics,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Metrics {
    pub cognitive: usize,
    pub cyclomatic: usize,
    pub branches: usize,
    pub nesting: usize,
    pub deepest_line: Option<usize>,
    pub scope: Option<Scope>,
    pub code_lines: usize,
}

#[derive(Deserialize, Serialize)]
pub struct Scope {
    pub kind: String,
    pub start: usize,
    pub end: usize,
}

// Point reviewers at the nearest independently reviewable piece of a
// dispatcher or callback, rather than suggesting a rewrite of the dispatcher.
fn review_scope(node: Node, source: &str) -> Scope {
    let mut parent = node.parent();
    while let Some(scope) = parent {
        let kind = match scope.kind() {
            "match_arm" => "match arm",
            "expression_case" | "type_case" | "communication_case" | "default_case" => "case",
            "closure_expression" | "func_literal" => "callback",
            _ if is_function(scope) => break,
            _ => {
                parent = scope.parent();
                continue;
            }
        };
        let start = scope.start_position().row + 1;
        // A Go case can include the newline before the next case.
        return Scope {
            kind: kind.into(),
            start,
            end: start + source[scope.byte_range()].trim_end().lines().count() - 1,
        };
    }
    Scope {
        kind: "control flow".into(),
        start: node.start_position().row + 1,
        end: node.end_position().row + 1,
    }
}

fn is_function(node: Node) -> bool {
    matches!(
        node.kind(),
        "function_item" | "function_declaration" | "method_declaration"
    )
}

pub(crate) fn test_attribute(node: Node, source: &str) -> bool {
    let mut previous = node.prev_named_sibling();
    while let Some(attr) = previous {
        match attr.kind() {
            "attribute_item" => {
                let text = source[attr.byte_range()]
                    .split_whitespace()
                    .collect::<String>();
                if text == "#[cfg(test)]" || text == "#[test]" || text.ends_with("::test]") {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        previous = attr.prev_named_sibling();
    }
    false
}

fn qualified_name(node: Node, source: &str) -> Option<String> {
    let text = |n: Node| &source[n.byte_range()];
    let name = text(node.child_by_field_name("name")?);
    if let Some(receiver) = node.child_by_field_name("receiver") {
        let ty = receiver.named_child(0)?.child_by_field_name("type")?;
        return Some(format!("({}).{name}", text(ty)));
    }
    let mut parts = vec![name.to_owned()];
    let mut parent = node.parent();
    while let Some(scope) = parent {
        if test_attribute(scope, source) {
            return None;
        }
        match scope.kind() {
            "impl_item" => {
                let ty = text(scope.child_by_field_name("type")?);
                parts.push(match scope.child_by_field_name("trait") {
                    Some(tr) => format!("<{ty} as {}>", text(tr)),
                    None => ty.to_owned(),
                });
            }
            "trait_item" | "mod_item" | "function_item" => {
                parts.push(text(scope.child_by_field_name("name")?).to_owned());
            }
            _ => {}
        }
        parent = scope.parent();
    }
    parts.reverse();
    Some(parts.join("::"))
}

fn parameters(node: Node) -> usize {
    let Some(list) = node.child_by_field_name("parameters") else {
        return 0;
    };
    list.named_children(&mut list.walk())
        .map(|param| match param.kind() {
            "parameter_declaration" => param
                .children_by_field_name("name", &mut param.walk())
                .count()
                .max(1),
            "variadic_parameter_declaration" | "parameter" | "variadic_parameter" => 1,
            _ => 0,
        })
        .sum()
}

fn measure(node: Node, source: &str, depth: usize, metrics: &mut Metrics) -> usize {
    let kind = node.kind();
    let alternative = matches!(kind, "block" | "if_expression" | "if_statement")
        && node.parent().is_some_and(|parent| {
            parent.kind() == "else_clause"
                || (parent.kind() == "if_statement"
                    && parent.child_by_field_name("alternative") == Some(node))
        });
    let mut nested = depth;
    match kind {
        "if_expression"
        | "if_statement"
        | "for_expression"
        | "while_expression"
        | "loop_expression"
        | "for_statement"
        | "match_expression"
        | "expression_switch_statement"
        | "type_switch_statement"
        | "select_statement" => {
            let dispatch = matches!(
                kind,
                "match_expression"
                    | "expression_switch_statement"
                    | "type_switch_statement"
                    | "select_statement"
            );
            if !dispatch {
                metrics.branches += 1;
                metrics.cyclomatic += 1;
            }
            // An else-if extends a chain rather than adding a level of nesting.
            if alternative && matches!(kind, "if_expression" | "if_statement") {
                metrics.cognitive += 1;
            } else {
                nested += 1;
                metrics.cognitive += nested;
            }
            if nested > metrics.nesting {
                metrics.nesting = nested;
                metrics.deepest_line = Some(node.start_position().row + 1);
                metrics.scope = Some(review_scope(node, source));
            }
        }
        "match_arm" | "expression_case" | "type_case" | "communication_case" | "default_case" => {
            metrics.branches += 1;
            let first_arm = kind == "match_arm"
                && !std::iter::successors(node.prev_named_sibling(), |s| s.prev_named_sibling())
                    .any(|s| s.kind() == "match_arm");
            if kind != "default_case" && !first_arm {
                metrics.cyclomatic += 1;
            }
        }
        "block" if alternative => metrics.cognitive += 1,
        "let_declaration" if node.child_by_field_name("alternative").is_some() => {
            metrics.branches += 1;
            metrics.cyclomatic += 1;
            metrics.cognitive += 1;
        }
        "binary_expression" => {
            let op = |n: Node| {
                n.child_by_field_name("operator")
                    .map(|op| &source[op.byte_range()])
            };
            let operator = op(node);
            if matches!(operator, Some("&&" | "||")) {
                metrics.cyclomatic += 1;
                if node.parent().and_then(op) != operator {
                    metrics.cognitive += 1;
                }
            }
        }
        _ => {}
    }
    nested
}

// Named inner functions are measured separately. Anonymous closures remain
// part of the enclosing function. Keep the walk iterative even for deep trees.
// Returns true if we skipped any named inner functions.
pub(crate) fn walk_function(node: Node, mut visit: impl FnMut(Node, usize) -> usize) -> bool {
    let mut cursor = node.walk();
    let mut depths = vec![0];
    let mut has_nested = false;
    loop {
        let current = cursor.node();
        if current != node && is_function(current) {
            has_nested = true;
        } else if !current.is_extra() {
            let depth = visit(current, *depths.last().unwrap());
            if cursor.goto_first_child() {
                depths.push(depth);
                continue;
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return has_nested;
            }
            depths.pop();
        }
    }
}

pub(crate) fn generated(source: &str) -> bool {
    source.lines().take(12).any(|line| {
        let line = line.to_ascii_lowercase();
        let line = line.trim_start();
        (line.starts_with("//") || line.starts_with("/*") || line.starts_with('*'))
            && (line.contains("@generated")
                || (line.contains("generated") && line.contains("do not edit")))
    })
}

pub(crate) fn syntax(
    parser: &mut Parser,
    language: Language,
    source: &str,
) -> Option<tree_sitter::Tree> {
    let grammar = match language {
        Language::Rust => tree_sitter_rust::LANGUAGE,
        Language::Go => tree_sitter_go::LANGUAGE,
    };
    parser
        .set_language(&grammar.into())
        .expect("compatible grammar");
    let tree = parser.parse(source, None)?;
    (!tree.root_node().has_error()).then_some(tree)
}

pub(crate) fn functions(
    parser: &mut Parser,
    language: Language,
    bytes: &[u8],
    mut visit: impl FnMut(Node, String, &str),
) -> Option<()> {
    let source = str::from_utf8(bytes).ok()?;
    if generated(source) {
        return Some(());
    }
    let tree = syntax(parser, language, source)?;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_function(node)
            && node.child_by_field_name("body").is_some()
            && !test_attribute(node, source)
            && let Some(name) = qualified_name(node, source)
        {
            visit(node, name, source);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Some(());
            }
        }
    }
}

#[derive(Clone, Copy)]
pub enum Pass<'a> {
    Measurements,
    MeasurementsAndHashes,
    AllHashes,
    SelectedHashes(&'a [&'a str]),
}

#[derive(Default, Deserialize, Serialize)]
pub struct Summary {
    pub measurements: Option<Vec<Function>>,
    fingerprints: HashMap<String, Option<[u8; 32]>>,
}

impl Summary {
    pub fn hashes(&self, names: &[&str]) -> Vec<Option<[u8; 32]>> {
        names
            .iter()
            .map(|name| self.fingerprints.get(*name).copied().flatten())
            .collect()
    }
}

pub fn summarize(
    parser: &mut Parser,
    language: Language,
    bytes: &[u8],
    pass: Pass,
) -> Option<Summary> {
    let measure_current = matches!(pass, Pass::Measurements | Pass::MeasurementsAndHashes);
    let mut summary = Summary {
        measurements: measure_current.then(Vec::new),
        ..Summary::default()
    };
    functions(parser, language, bytes, |node, name, source| {
        if let Pass::SelectedHashes(names) = pass
            && !names.contains(&name.as_str())
        {
            return;
        }
        let mut hash = (!matches!(pass, Pass::Measurements)).then(blake3::Hasher::new);
        let mut metrics = Metrics {
            cyclomatic: 1,
            ..Metrics::default()
        };
        let mut last_line = 0;
        walk_function(node, |current, depth| {
            if current.child_count() == 0 {
                if let Some(hash) = &mut hash {
                    // Delimit leaf tokens so layout and comments don't count as edits.
                    let token = &source.as_bytes()[current.byte_range()];
                    hash.update(&(token.len() as u64).to_le_bytes());
                    hash.update(token);
                }
                if measure_current {
                    let line = current.start_position().row + 1;
                    if line > last_line {
                        metrics.code_lines += 1;
                        last_line = line;
                    }
                }
            }
            if measure_current {
                measure(current, source, depth, &mut metrics)
            } else {
                0
            }
        });
        if let Some(hash) = hash {
            summary
                .fingerprints
                .entry(name.clone())
                // A repeated qualified name is ambiguous, e.g. conditional Rust impls.
                .and_modify(|value| *value = None)
                .or_insert_with(|| Some(hash.finalize().into()));
        }
        if let Some(rows) = &mut summary.measurements {
            rows.push(Function {
                name,
                start: node.start_position().row + 1,
                end: node.end_position().row + 1,
                parameters: parameters(node),
                metrics,
            });
        }
    })?;
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(parser: &mut Parser, language: Language, code: &[u8]) -> Option<Vec<Function>> {
        summarize(parser, language, code, Pass::Measurements)?.measurements
    }

    #[test]
    fn rust_qualifies_methods_and_keeps_nested_functions_separate() {
        let code = br#"
            mod store {
                impl Load for Cache {
                    fn get(&self, key: Key) {
                        fn helper() { loop { break; } }
                        if ready && valid && cached {
                            match key {
                                Key::A => helper(),
                                // an arm comment
                                Key::B => return,
                            }
                        } else if retry { helper() } else { return }
                    }
                }
            }
            #[cfg(test)]
            mod checks { fn sample() {} }
            #[test]
            fn check() {}
        "#;
        let functions = parse(&mut Parser::new(), Language::Rust, code).unwrap();
        assert_eq!(functions.len(), 2);
        let get = &functions[0];
        assert_eq!(get.name, "store::<Cache as Load>::get");
        assert_eq!((get.start, get.end, get.parameters), (4, 13, 1));
        assert_eq!(get.metrics.cognitive, 6);
        assert_eq!(get.metrics.cyclomatic, 6);
        assert_eq!(get.metrics.nesting, 2);
        assert_eq!(get.metrics.branches, 4);
        assert_eq!(functions[1].metrics.cognitive, 1);
    }

    #[test]
    fn go_groups_dispatch_and_counts_nested_decisions() {
        let code = br#"package ui
func (m *Model) Update(a, b int, rest ...int) {
    switch a {
    case 1: if b > 0 { for b > 0 { b-- } }
    case 2: return
    default: return
    }
}
"#;
        let functions = parse(&mut Parser::new(), Language::Go, code).unwrap();
        let update = &functions[0];
        assert_eq!(update.name, "(*Model).Update");
        assert_eq!(update.parameters, 3);
        let m = &update.metrics;
        assert_eq!((m.cognitive, m.cyclomatic, m.branches), (6, 5, 5));
        assert_eq!((m.nesting, m.deepest_line, m.code_lines), (3, Some(4), 7));
        assert_eq!(m.scope.as_ref().unwrap().kind, "case");
        assert_eq!(m.scope.as_ref().unwrap().end, 4);
    }

    #[test]
    fn comments_and_layout_do_not_count_as_edits_but_literals_do() {
        let hash = |s: &str| {
            summarize(
                &mut Parser::new(),
                Language::Rust,
                s.as_bytes(),
                Pass::SelectedHashes(&["read"]),
            )
            .unwrap()
            .hashes(&["read"])[0]
        };
        let original = hash("fn read(){ call(\"a b\"); }");
        assert!(original.is_some());
        assert_eq!(
            original,
            hash("fn read() { // comment\n call( \"a b\" ); }")
        );
        assert_ne!(original, hash("fn read(){ call(\"ab\"); }"));
        assert_eq!(None, hash("fn read() {} fn read() {}"));
    }
}
