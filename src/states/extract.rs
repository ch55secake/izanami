use super::{Field, Machine, Write};
use crate::source;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

fn children(node: Node) -> Vec<Node> {
    node.named_children(&mut node.walk())
        .filter(|n| !n.is_extra())
        .collect()
}

fn field<'a>(node: Node, key: &str, text: &'a str) -> Option<&'a str> {
    node.child_by_field_name(key).map(|n| &text[n.byte_range()])
}

fn single(node: Node) -> Option<Node> {
    let parts = children(node);
    if let [only] = parts.as_slice() {
        Some(*only)
    } else {
        None
    }
}

type States = BTreeMap<String, usize>;

// Only top-level, same-file declarations participate. In particular, two
// different modules' `State` types must never share a list of variants.
pub(super) fn machines(path: &str, text: &str, root: Node) -> Vec<Machine> {
    let mut types = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    let mut methods = Vec::new();
    let mut structs = Vec::new();
    let items = children(root);
    for &item in &items {
        if source::test_attribute(item, text) {
            continue;
        }
        let mut declare = |name, states: States| {
            if types.insert(name, states).is_some() {
                ambiguous.insert(name);
            }
        };
        match item.kind() {
            "enum_item" => {
                let name = field(item, "name", text).unwrap();
                let mut states = States::new();
                for variant in children(item.child_by_field_name("body").unwrap()) {
                    if let Some(v) = field(variant, "name", text) {
                        states.insert(v.into(), variant.start_position().row + 1);
                    }
                }
                declare(name, states);
            }
            "struct_item" => {
                let name = field(item, "name", text).unwrap();
                declare(name, States::new());
                if let Some(body) = item.child_by_field_name("body") {
                    structs.push((name, body));
                }
            }
            "type_declaration" => {
                for spec in children(item) {
                    if spec.kind() != "type_spec" {
                        continue;
                    }
                    let name = field(spec, "name", text).unwrap();
                    let ty = spec.child_by_field_name("type").unwrap();
                    declare(name, States::new());
                    if ty.kind() == "struct_type"
                        && let Some(body) = single(ty)
                    {
                        structs.push((name, body));
                    }
                }
            }
            "impl_item" => {
                if let Some(body) = item.child_by_field_name("body") {
                    let owner = field(item, "type", text).unwrap();
                    for method in children(body) {
                        if method.kind() == "function_item" && !source::test_attribute(method, text)
                        {
                            methods.push((owner, "self", method));
                        }
                    }
                }
            }
            "method_declaration" => {
                if let Some(param) = item.child_by_field_name("receiver").and_then(single)
                    && let Some(name) = field(param, "name", text)
                    && let Some(owner) = field(param, "type", text)
                {
                    methods.push((owner.trim_start_matches('*').trim(), name, item));
                }
            }
            _ => {}
        }
    }
    for item in items
        .into_iter()
        .filter(|n| n.kind() == "const_declaration")
    {
        // Go repeats the previous typed iota expression within one const block.
        let mut inherited = None;
        for spec in children(item) {
            let value = field(spec, "value", text);
            let ty = if let Some(value) = value {
                let explicit = field(spec, "type", text);
                inherited = explicit.filter(|_| value == "iota");
                explicit
            } else {
                inherited
            };
            if let Some(states) = ty.and_then(|t| types.get_mut(t)) {
                for name in spec.children_by_field_name("name", &mut spec.walk()) {
                    let name = &text[name.byte_range()];
                    if name != "_" {
                        states.insert(name.into(), spec.start_position().row + 1);
                    }
                }
            }
        }
    }
    let mut result = Vec::new();
    for (owner, body) in structs {
        if ambiguous.contains(owner) {
            continue;
        }
        let fields = children(body);
        let mut names = BTreeMap::new();
        for decl in &fields {
            for name in decl.children_by_field_name("name", &mut decl.walk()) {
                *names.entry(&text[name.byte_range()]).or_insert(0) += 1;
            }
        }
        for decl in fields {
            let Some(ty) = field(decl, "type", text) else {
                continue;
            };
            let Some(states) = types
                .get(ty)
                .filter(|s| !s.is_empty() && !ambiguous.contains(ty))
            else {
                continue;
            };
            for ident in decl.children_by_field_name("name", &mut decl.walk()) {
                let name = &text[ident.byte_range()];
                if names[name] != 1 {
                    continue; // Conditional field declarations require build context.
                }
                let mut machine = Machine {
                    field: Field {
                        path: path.into(),
                        owner: owner.into(),
                        field: name.into(),
                    },
                    ty: ty.into(),
                    line: ident.start_position().row + 1,
                    states: states.clone(),
                    writes: vec![],
                };
                for &(target, receiver, method) in &methods {
                    if target == owner {
                        machine.inspect(method, receiver, text);
                    }
                }
                result.push(machine);
            }
        }
    }
    result
}

fn is_field(node: Node, receiver: &str, name: &str, text: &str) -> bool {
    let base = match node.kind() {
        "field_expression" => "value",
        "selector_expression" => "operand",
        _ => return false,
    };
    field(node, base, text) == Some(receiver) && field(node, "field", text) == Some(name)
}

// Multi-target writes and compound updates still affect coverage, but a
// single named destination cannot be read directly from their right side.
fn assignment<'a>(node: Node<'a>, text: &str) -> Option<(Vec<Node<'a>>, Option<Node<'a>>)> {
    let left = match node.kind() {
        "assignment_expression" | "assignment_statement" | "compound_assignment_expr" => {
            node.child_by_field_name("left")?
        }
        "inc_statement" | "dec_statement" => return Some((vec![node.named_child(0)?], None)),
        _ => return None,
    };
    let (targets, value) = if left.kind() == "expression_list" {
        (
            children(left),
            node.child_by_field_name("right").and_then(single),
        )
    } else {
        (vec![left], node.child_by_field_name("right"))
    };
    let simple = targets.len() == 1 && field(node, "operator", text).is_none_or(|op| op == "=");
    Some((targets, value.filter(|_| simple)))
}

impl Machine {
    fn state(&self, mut node: Node, text: &str) -> Option<String> {
        node = match node.kind() {
            "call_expression" if self.field.path.ends_with(".rs") => {
                node.child_by_field_name("function")?
            }
            "struct_expression" => node.child_by_field_name("name")?,
            "tuple_struct_pattern" | "struct_pattern" => node.child_by_field_name("type")?,
            _ => node,
        };
        let name = match node.kind() {
            "identifier" if self.field.path.ends_with(".go") => &text[node.byte_range()],
            "scoped_identifier" | "scoped_type_identifier"
                if field(node, "path", text) == Some(&self.ty) =>
            {
                field(node, "name", text)?
            }
            _ => return None,
        };
        self.states.contains_key(name).then(|| name.into())
    }

    fn guard(
        &self,
        write: Node,
        receiver: &str,
        text: &str,
        barrier: usize,
    ) -> Option<(usize, String)> {
        let matches = |node| is_field(node, receiver, &self.field.field, text);
        let mut branch = write;
        while let Some(node) = branch.parent() {
            if node.start_byte() < barrier {
                return None;
            }
            let pattern = match node.kind() {
                "function_item" | "method_declaration" | "closure_expression" | "func_literal"
                | "loop_expression" | "while_expression" | "for_expression" | "for_statement" => {
                    return None;
                }
                "if_expression" | "if_statement"
                    if node.child_by_field_name("consequence") == Some(branch) =>
                {
                    let condition = node.child_by_field_name("condition")?;
                    match condition.kind() {
                        "binary_expression"
                            if field(condition, "operator", text) == Some("==")
                                && matches(condition.child_by_field_name("left")?) =>
                        {
                            condition.child_by_field_name("right")
                        }
                        "let_condition"
                            if matches(unborrow(condition.child_by_field_name("value")?)?) =>
                        {
                            condition.child_by_field_name("pattern")
                        }
                        _ => None,
                    }
                }
                "match_arm"
                    if node.child_by_field_name("value") == Some(branch)
                        && matches(unborrow(
                            node.parent()?.parent()?.child_by_field_name("value")?,
                        )?) =>
                {
                    Some(single(node.child_by_field_name("pattern")?)?)
                }
                "expression_case"
                    if node
                        .parent()?
                        .child_by_field_name("value")
                        .is_some_and(matches) =>
                {
                    Some(single(node.child_by_field_name("value")?)?)
                }
                _ => None,
            };
            if let Some(pattern) = pattern {
                return Some((node.start_position().row + 1, self.state(pattern, text)?));
            }
            branch = node;
        }
        None
    }

    fn inspect(&mut self, method: Node, receiver: &str, text: &str) {
        let Some(body) = method.child_by_field_name("body") else {
            return;
        };
        let mut barrier = 0;
        let first = self.writes.len();
        let mut ambiguous = false;
        let go = method.kind() == "method_declaration";
        if go {
            // A parameter can hide a package-level constant before the first write.
            for part in ["parameters", "result"] {
                if let Some(list) = method.child_by_field_name(part) {
                    ambiguous |= children(list)
                        .iter()
                        .any(|&param| self.shadows(param, receiver, text));
                }
            }
        }
        source::walk_function(body, |node, _| {
            if go {
                // Fallthrough can enter a case from a different source state.
                ambiguous |= match node.kind() {
                    "fallthrough_statement" => true,
                    "short_var_declaration"
                    | "range_clause"
                    | "var_spec"
                    | "const_spec"
                    | "parameter_declaration" => self.shadows(node, receiver, text),
                    _ => false,
                };
            }
            if node.kind() == "call_expression"
                && let Some(callee) = node.child_by_field_name("function")
                && field(callee, "value", text).or_else(|| field(callee, "operand", text))
                    == Some(receiver)
            {
                barrier = node.end_byte();
            }
            let Some((targets, value)) = assignment(node, text) else {
                return 0;
            };
            if targets
                .iter()
                .any(|n| text[n.byte_range()].trim_start_matches('*').trim() == receiver)
            {
                barrier = node.end_byte();
            }
            if targets
                .iter()
                .any(|&n| is_field(n, receiver, &self.field.field, text))
            {
                let to = value.and_then(|v| self.state(v, text));
                let (guard_line, from) = self.guard(node, receiver, text, barrier).unzip();
                self.writes.push(Write {
                    method: field(method, "name", text).unwrap().into(),
                    line: node.start_position().row + 1,
                    guard_line,
                    from,
                    to,
                });
                // A second write in the same arm cannot reuse its entry state.
                barrier = node.end_byte();
            }
            0
        });
        if ambiguous {
            for write in &mut self.writes[first..] {
                write.from = None;
                write.guard_line = None;
                write.to = None;
            }
        }
    }

    // Without lexical name resolution, a local binding can be a different
    // receiver or value. Keep the write as incomplete evidence for this method.
    fn shadows(&self, node: Node, receiver: &str, text: &str) -> bool {
        let conflicts = |name: Node| {
            let name = &text[name.byte_range()];
            name == receiver || self.states.contains_key(name)
        };
        if let Some(list) = node.child_by_field_name("left") {
            return children(list).into_iter().any(conflicts);
        }
        node.children_by_field_name("name", &mut node.walk())
            .any(conflicts)
    }
}

fn unborrow(node: Node) -> Option<Node> {
    if node.kind() == "reference_expression" {
        node.child_by_field_name("value")
    } else {
        Some(node)
    }
}
