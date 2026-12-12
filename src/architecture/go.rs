use super::{Edge, Graph, Language, Result, Snapshot};
use gomod_rs::Directive;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn graph(snapshot: &mut Snapshot, root: &str) -> Result<Graph> {
    let manifest = String::from_utf8(snapshot.read(root)?)?;
    let directives = gomod_rs::parse_gomod(&manifest).map_err(|e| format!("{root}: {e:?}"))?;
    let modules: Vec<_> = directives
        .iter()
        .filter_map(|item| match item.value {
            Directive::Module { module_path } => Some(module_path),
            _ => None,
        })
        .collect();
    let &[module] = modules.as_slice() else {
        return Err(format!("{root}: expected one module directive").into());
    };
    let prefix = root.strip_suffix("go.mod").unwrap();
    let files: Vec<_> = snapshot
        .files
        .keys()
        .filter(|path| {
            let Some(relative) = path.strip_prefix(prefix) else {
                return false;
            };
            if Language::for_path(relative) != Some(Language::Go)
                || relative.split('/').any(|part| part.starts_with(['.', '_']))
            {
                return false;
            }
            // A nested go.mod owns its own packages, even if their paths appear
            // to be descendants of this module.
            !relative.match_indices('/').any(|(index, _)| {
                snapshot
                    .files
                    .contains_key(&format!("{prefix}{}/go.mod", &relative[..index]))
            })
        })
        .cloned()
        .collect();

    let mut graph = Graph::default();
    let mut packages = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    for path in files {
        let Some((source, tree)) = snapshot.parse(&path, Language::Go, &mut graph)? else {
            continue;
        };
        let from = match path[prefix.len()..].rsplit_once('/') {
            Some((dir, _)) => format!("{module}/{dir}"),
            None => module.to_owned(),
        };
        let mut nodes = vec![tree.root_node()];
        while let Some(node) = nodes.pop() {
            match node.kind() {
                "source_file" | "import_declaration" | "import_spec_list" => {
                    nodes.extend(node.named_children(&mut node.walk()));
                }
                "package_clause" => {
                    let Some(name) = node.named_child(0) else {
                        continue;
                    };
                    let name = &source[name.byte_range()];
                    if packages
                        .insert(from.clone(), name.to_owned())
                        .is_some_and(|other| other != name)
                    {
                        ambiguous.insert(from.clone());
                        graph
                            .diagnostics
                            .insert(format!("{from}: conflicting package names"));
                    }
                    graph.modules.insert(from.clone());
                }
                "import_spec" => {
                    let Some(literal) = node.child_by_field_name("path") else {
                        continue;
                    };
                    let reference = &source[literal.byte_range()];
                    let to = &reference[1..reference.len() - 1];
                    if to.contains('\\') {
                        graph
                            .diagnostics
                            .insert(format!("{path}: unsupported escaped import {reference}"));
                    } else if to == module
                        || to.strip_prefix(module).is_some_and(|s| s.starts_with('/'))
                    {
                        graph.edges.push(Edge {
                            from: from.clone(),
                            to: to.into(),
                            path: path.clone(),
                            line: literal.start_position().row + 1,
                            reference: to.into(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    graph.modules.retain(|m| !ambiguous.contains(m));
    graph.edges.retain(|edge| {
        edge.from != edge.to
            && graph.modules.contains(&edge.from)
            && graph.modules.contains(&edge.to)
    });
    Ok(graph)
}
