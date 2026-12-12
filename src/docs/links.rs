use super::{Finding, Report};
use percent_encoding::percent_decode_str;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn markdown(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
    })
}

#[derive(Default)]
pub(super) struct Document {
    pub anchors: BTreeSet<String>,
    // Check each reference definition once, even when it is used many times.
    links: BTreeMap<(usize, String), (String, String)>,
}

impl Document {
    pub fn html(&mut self, html: &str) {
        // Common explicit anchors, e.g. <a name="installation"></a>.
        for word in html.split_ascii_whitespace() {
            if let Some(value) = word
                .strip_prefix("id=")
                .or_else(|| word.strip_prefix("name="))
            {
                let value = value.split('>').next().unwrap().trim_matches(['"', '\'']);
                self.anchors.insert(value.to_owned());
            }
        }
    }

    pub fn link(&mut self, path: &str, line: usize, url: &str) {
        let (href, fragment) = url.split_once('#').unwrap_or((url, ""));
        let href = href.split_once('?').map_or(href, |(path, _)| path);
        if (href.is_empty() && fragment.is_empty())
            || href.starts_with("//")
            || href.split('/').next().unwrap().contains(':')
        {
            return;
        }
        let (Ok(href), Ok(fragment)) = (
            percent_decode_str(href).decode_utf8(),
            percent_decode_str(fragment).decode_utf8(),
        ) else {
            return;
        };
        let mut parts: Vec<_> = path.split('/').collect();
        if href.starts_with('/') {
            parts.clear();
        } else if !href.is_empty() {
            parts.pop();
        }
        for part in href.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return; // Outside this Git root.
                    }
                }
                _ => parts.push(part),
            }
        }
        self.links
            .insert((line, url.into()), (parts.join("/"), fragment.into_owned()));
    }
}

#[derive(Default)]
pub(super) struct Index {
    paths: BTreeSet<String>,
    opaque: BTreeSet<String>,
    pub documents: BTreeMap<String, Document>,
}

impl Index {
    pub fn add(&mut self, path: &str, regular: bool) {
        self.paths.insert(path.into());
        for (i, _) in path.match_indices('/') {
            self.paths.insert(path[..i].into());
        }
        if !regular {
            self.opaque.insert(path.into());
        }
    }

    pub fn check(&self, report: &mut Report) {
        for (path, doc) in &self.documents {
            for ((line, url), (target, fragment)) in &doc.links {
                if target
                    .match_indices('/')
                    .any(|(i, _)| self.opaque.contains(&target[..i]))
                {
                    continue; // Never descend through a symlink or submodule.
                }
                report.references += 1;
                if !target.is_empty() && !self.paths.contains(target) {
                    report.findings.push(Finding {
                        path: path.clone(),
                        line: *line,
                        kind: "missing-path",
                        evidence: url.clone(),
                        expected: format!("A tracked file or directory at {target:?}."),
                        suggestion: format!(
                            "Correct the link relative to {path:?} or restore {target:?}."
                        ),
                        acceptance: "The destination resolves inside the committed Git tree."
                            .into(),
                        uncertainty: "Published sites may generate or rewrite paths.",
                    });
                } else if !fragment.is_empty()
                    && let Some(dest) = self.documents.get(target)
                    && !dest.anchors.contains(fragment)
                {
                    report.findings.push(Finding {
                        path: path.clone(),
                        line: *line,
                        kind: "missing-anchor",
                        evidence: url.clone(),
                        expected: format!("An anchor #{fragment} in {target:?}."),
                        suggestion: format!("Update the fragment to match a heading or add an explicit anchor in {target:?}."),
                        acceptance: "The fragment resolves to a heading or named anchor in the linked document.".into(),
                        uncertainty: "Heading IDs follow GitHub conventions; custom renderers can differ.",
                    });
                }
            }
        }
    }
}
