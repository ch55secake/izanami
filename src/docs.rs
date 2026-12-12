mod examples;
mod links;

use crate::Result;
use crate::repository::{self, Blobs};
use clap::Args;
use examples::Fixture;
use links::{Document, Index};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options as Markdown, Parser, Tag, TagEnd};
use serde::Serialize;

const HELP: &str = ".izanami/help.json";

#[derive(Args)]
pub struct Options {
    repository: String,
    /// Require a help fixture at HEAD (default: use .izanami/help.json if present)
    #[arg(long)]
    fixture: Option<String>,
    /// Exit unsuccessfully on drift or incomplete analysis
    #[arg(long)]
    check: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct Finding {
    path: String,
    line: usize,
    kind: &'static str,
    evidence: String,
    expected: String,
    suggestion: String,
    acceptance: String,
    uncertainty: &'static str,
}

#[derive(Default, Serialize)]
struct Report {
    revision: String,
    fixture: Option<String>,
    documents: usize,
    references: usize,
    examples: usize,
    diagnostics: Vec<String>,
    findings: Vec<Finding>,
}

fn parse(path: &str, text: &str, fixture: Option<&Fixture>, report: &mut Report) -> Document {
    let newlines: Vec<_> = text.match_indices('\n').map(|(i, _)| i).collect();
    let line = |offset| 1 + newlines.partition_point(|&i| i < offset);
    let options = Markdown::ENABLE_TABLES
        | Markdown::ENABLE_STRIKETHROUGH
        | Markdown::ENABLE_HEADING_ATTRIBUTES
        | Markdown::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut events = Parser::new_ext(text, options).into_offset_iter();
    let mut document = Document::default();
    let mut slugger = github_slugger::Slugger::default();
    let mut heading = None;
    let mut shell = None;
    while let Some((event, span)) = events.next() {
        match event {
            Event::Start(Tag::Heading { id, .. }) => {
                heading = Some(String::new());
                if let Some(id) = id {
                    document.anchors.insert(id.into_string());
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(title) = heading.take() {
                    document.anchors.insert(slugger.slug(title.trim()));
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => document.html(&html),
            Event::Start(Tag::Link {
                link_type: LinkType::Email | LinkType::Autolink,
                ..
            }) => {}
            Event::Start(Tag::Link { dest_url, id, .. } | Tag::Image { dest_url, id, .. }) => {
                // Point at the editable definition for shared reference links.
                let offset = events
                    .reference_definitions()
                    .get(&id)
                    .map_or(span.start, |def| def.span.start);
                document.link(path, line(offset), &dest_url);
            }
            Event::Code(code) => {
                if let Some(title) = &mut heading {
                    title.push_str(&code);
                } else if let Some(fixture) = fixture {
                    fixture.check(path, line(span.start), &code, report);
                }
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if fixture.is_some()
                    && matches!(info.trim(), "sh" | "bash" | "shell" | "zsh" | "console") =>
            {
                shell = Some((line(span.start) + 1, String::new()));
            }
            Event::Text(s) => {
                if let Some(title) = &mut heading {
                    title.push_str(&s);
                } else if let Some((_, code)) = &mut shell {
                    code.push_str(&s);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let (Some(fixture), Some((first, code))) = (fixture, shell.take()) {
                    fixture.check(path, first, &code, report);
                }
            }
            _ => {}
        }
    }
    document
}

fn analyze(options: &Options) -> Result<Report> {
    let (root, _) = repository::root_paths(&options.repository)?;
    let revision = repository::revision(&root)?;
    let files = repository::tree(&root, &revision)?;
    let mut blobs = Blobs::open(&root)?;
    let mut report = Report {
        revision,
        ..Report::default()
    };
    let name = options.fixture.as_deref().unwrap_or(HELP);
    let fixture = match files.iter().find(|file| file.path == name.as_bytes()) {
        Some(file) if file.regular => {
            report.fixture = Some(name.into());
            Some(Fixture::load(&blobs.read(&file.id)?).map_err(|e| format!("{name}: {e}"))?)
        }
        None if options.fixture.is_none() => None,
        _ => return Err(format!("Expected a committed help fixture at {name:?}").into()),
    };
    let mut index = Index::default();
    for file in files {
        let Ok(path) = String::from_utf8(file.path) else {
            report
                .diagnostics
                .push(format!("Non-UTF-8 path for Git object {}", file.id));
            continue;
        };
        index.add(&path, file.regular);
        if !file.regular || !links::markdown(&path) {
            continue;
        }
        let Ok(text) = String::from_utf8(blobs.read(&file.id)?) else {
            report
                .diagnostics
                .push(format!("{path}: Markdown is not UTF-8"));
            continue;
        };
        let document = parse(&path, &text, fixture.as_ref(), &mut report);
        index.documents.insert(path, document);
        report.documents += 1;
    }
    index.check(&mut report);
    report
        .findings
        .sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Ok(report)
}

impl Report {
    fn print(&self) {
        println!("Revision {}", self.revision);
        println!(
            "Markdown files: {}, local references: {}",
            self.documents, self.references
        );
        if let Some(name) = &self.fixture {
            println!("CLI examples: {} (help: {name})", self.examples);
        } else {
            println!("Links only: no {HELP} at this revision.");
        }
        for diagnostic in &self.diagnostics {
            println!("Incomplete: {diagnostic}");
        }
        println!("Findings: {}", self.findings.len());
        for f in &self.findings {
            println!("\n{:?}:{}  {}: {:?}", f.path, f.line, f.kind, f.evidence);
            println!("  Expected: {}\n  Suggestion: {}", f.expected, f.suggestion);
            println!(
                "  Acceptance: {}\n  Uncertainty: {}",
                f.acceptance, f.uncertainty
            );
        }
    }
}

pub fn run(options: Options) -> Result<()> {
    let report = analyze(&options)?;
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.print();
    }
    if options.check && (!report.findings.is_empty() || !report.diagnostics.is_empty()) {
        return Err("Documentation drift or incomplete analysis; see report".into());
    }
    Ok(())
}
