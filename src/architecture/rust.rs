use super::{Edge, Graph, Language, Result, Snapshot, source};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

// Follow declarations from the selected crate, not every .rs file nearby.
// A module declaration establishes ownership, not an import edge.
pub(super) fn graph(snapshot: &mut Snapshot, root: &str) -> Result<Graph> {
    let mut graph = Graph::default();
    let mut declared = BTreeSet::new();
    let prefix = root
        .rsplit_once('/')
        .map_or("", |(dir, _)| &root[..=dir.len()]);
    let mut files = vec![("crate".to_string(), root.to_string())];
    while let Some((module, path)) = files.pop() {
        let Some((source, tree)) = snapshot.parse(&path, Language::Rust, &mut graph)? else {
            continue;
        };
        let mut scopes = vec![(module, tree.root_node())];
        while let Some((module, body)) = scopes.pop() {
            graph.modules.insert(module.clone());
            let children = collect(body, &module, &path, &source, &mut graph.edges);
            for (name, declarations) in children {
                let child = format!("{module}::{name}");
                declared.insert(child.clone());
                let [node] = declarations.as_slice() else {
                    graph
                        .diagnostics
                        .insert(format!("{path}: ambiguous declarations for {child}"));
                    continue;
                };
                let stem = format!("{prefix}{}", child["crate::".len()..].replace("::", "/"));
                let flat = format!("{stem}.rs");
                if Language::for_path(&flat).is_none() {
                    continue;
                }
                if custom_path(*node, &source) {
                    graph
                        .diagnostics
                        .insert(format!("{path}: unsupported path attribute for {child}"));
                    continue;
                }
                if let Some(body) = node.child_by_field_name("body") {
                    scopes.push((child, body));
                    continue;
                }
                let nested = format!("{stem}/mod.rs");
                match (
                    snapshot.files.contains_key(&flat),
                    snapshot.files.contains_key(&nested),
                ) {
                    (true, false) => files.push((child, flat)),
                    (false, true) => files.push((child, nested)),
                    _ => {
                        graph
                            .diagnostics
                            .insert(format!("{path}: missing or ambiguous file for {child}"));
                    }
                }
            }
        }
    }
    // Resolve after walking every file so declaration order cannot change a
    // result. An unavailable child must not turn into an edge to its parent.
    graph.edges.retain_mut(|edge| {
        let Some(target) = resolve(&edge.from, &edge.reference, &declared) else {
            return false;
        };
        edge.to = target;
        edge.to != edge.from && graph.modules.contains(&edge.to)
    });
    Ok(graph)
}

fn custom_path(node: Node, source: &str) -> bool {
    std::iter::successors(node.prev_named_sibling(), |n| n.prev_named_sibling())
        .take_while(|n| n.is_extra() || n.kind() == "attribute_item")
        .any(|n| {
            n.kind() == "attribute_item"
                && source[n.byte_range()]
                    .split_whitespace()
                    .collect::<String>()
                    .contains("path=")
        })
}

fn collect<'a>(
    body: Node<'a>,
    module: &str,
    path: &str,
    text: &'a str,
    edges: &mut Vec<Edge>,
) -> BTreeMap<&'a str, Vec<Node<'a>>> {
    let mut children = BTreeMap::<_, Vec<_>>::new();
    let mut nodes = vec![body];
    let mut emit = |node: Node, parts: Vec<&str>| {
        if !parts.is_empty() {
            edges.push(Edge {
                from: module.into(),
                to: String::new(),
                path: path.into(),
                line: node.start_position().row + 1,
                reference: parts.join("::"),
            });
        }
    };
    while let Some(node) = nodes.pop() {
        if node.is_extra()
            || matches!(
                node.kind(),
                "attribute_item"
                    | "inner_attribute_item"
                    | "token_tree"
                    | "macro_definition"
                    | "visibility_modifier"
            )
        {
            continue;
        }
        if matches!(
            node.kind(),
            "mod_item" | "impl_item" | "function_item" | "use_declaration"
        ) && source::test_attribute(node, text)
        {
            continue;
        }
        match node.kind() {
            "mod_item" => {
                if let Some(name) = node.child_by_field_name("name") {
                    children
                        .entry(text[name.byte_range()].trim_start_matches("r#"))
                        .or_default()
                        .push(node);
                }
            }
            "use_declaration" => {
                if let Some(argument) = node.child_by_field_name("argument") {
                    imports(argument, text, &mut emit);
                }
            }
            "scoped_identifier" | "scoped_type_identifier" => {
                if let Some(parts) = segments(node, text)
                    && matches!(parts[0], "crate" | "self" | "super")
                {
                    emit(node, parts);
                }
            }
            _ => nodes.extend(node.named_children(&mut node.walk())),
        }
    }
    children
}

fn segments<'a>(mut node: Node, source: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = Vec::new();
    while matches!(node.kind(), "scoped_identifier" | "scoped_type_identifier") {
        let name = node.child_by_field_name("name")?;
        parts.push(source[name.byte_range()].trim_start_matches("r#"));
        node = node.child_by_field_name("path")?;
    }
    if !matches!(node.kind(), "crate" | "self" | "super" | "identifier") {
        return None;
    }
    parts.push(source[node.byte_range()].trim_start_matches("r#"));
    parts.reverse();
    Some(parts)
}

// Expand use trees structurally, including `use crate::{a::X as Y, b::*}`.
fn imports(node: Node, text: &str, emit: &mut impl FnMut(Node, Vec<&str>)) {
    let mut pending = vec![(node, Vec::new())];
    while let Some((node, mut prefix)) = pending.pop() {
        match node.kind() {
            "use_list" => {
                for item in node.named_children(&mut node.walk()) {
                    pending.push((item, prefix.clone()));
                }
            }
            "scoped_use_list" => {
                if let Some(path) = node
                    .child_by_field_name("path")
                    .and_then(|p| segments(p, text))
                    && let Some(list) = node.child_by_field_name("list")
                {
                    prefix.extend(path);
                    pending.push((list, prefix));
                }
            }
            "use_as_clause" => {
                if let Some(path) = node.child_by_field_name("path") {
                    pending.push((path, prefix));
                }
            }
            "use_wildcard" => {
                if let Some(path) = node.named_child(0).and_then(|p| segments(p, text)) {
                    prefix.extend(path);
                }
                prefix.push("*");
                emit(node, prefix);
            }
            _ => {
                if let Some(path) = segments(node, text) {
                    prefix.extend(path);
                    emit(node, prefix);
                }
            }
        }
    }
}

fn resolve(from: &str, reference: &str, declared: &BTreeSet<String>) -> Option<String> {
    let mut parts = reference.split("::").peekable();
    let mut target = match *parts.peek()? {
        "crate" => {
            parts.next();
            "crate".to_owned()
        }
        "self" => {
            parts.next();
            from.to_owned()
        }
        "super" => {
            let mut base = from;
            while parts.peek() == Some(&"super") {
                parts.next();
                base = base.rsplit_once("::")?.0;
            }
            base.to_owned()
        }
        // A bare use is local only when the first name is a declared child.
        _ => from.to_owned(),
    };
    for part in parts {
        let child = format!("{target}::{part}");
        if !declared.contains(&child) {
            break;
        }
        target = child;
    }
    Some(target)
}
