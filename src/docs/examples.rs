use super::{Finding, Report, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Fixture {
    version: u32,
    commands: BTreeMap<String, Help>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Help {
    subcommands: BTreeMap<String, Help>,
    flags: BTreeSet<String>,
    options: BTreeSet<String>,
    renamed: BTreeMap<String, String>,
}

fn command_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphanumeric())
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn flag_name(word: &str) -> bool {
    word.strip_prefix("--").is_some_and(command_name)
        || (word.len() == 2 && word.starts_with('-') && word.as_bytes()[1].is_ascii_alphabetic())
}

impl Help {
    fn accepts(&self, name: &str) -> bool {
        self.flags.contains(name) || self.options.contains(name)
    }

    fn validate(&self, name: &str) -> Result<()> {
        if !command_name(name) {
            return Err(format!("Invalid command name: {name:?}").into());
        }
        if !self.flags.is_disjoint(&self.options)
            || self
                .flags
                .iter()
                .chain(&self.options)
                .any(|f| !flag_name(f))
        {
            return Err(format!("{name}: expected distinct flag and option names").into());
        }
        for (old, new) in &self.renamed {
            if !flag_name(old) || self.accepts(old) || !self.accepts(new) {
                return Err(format!("{name}: invalid rename from {old:?} to {new:?}").into());
            }
        }
        for (child, help) in &self.subcommands {
            help.validate(child)?;
        }
        Ok(())
    }

    fn compare(&self, path: &str, program: &str, args: &[(usize, String)]) -> Option<Finding> {
        let mut help = self;
        let mut command = program.to_owned();
        let mut args = args.iter();
        while let Some((line, word)) = args.next() {
            if word == "--" {
                break;
            }
            if word.starts_with('-') {
                let flag = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
                if !flag_name(flag) {
                    continue;
                }
                // Stop at the first mismatch: a stale option may consume the next word.
                if !help.accepts(flag) {
                    return Some(help.mismatch(path, *line, &command, flag));
                }
                if help.options.contains(flag) && !word.contains('=') {
                    args.next(); // A quoted value can itself look like a flag.
                }
                continue;
            }
            if help.subcommands.is_empty() {
                continue; // Positional arguments of a leaf command.
            }
            if !command_name(word) {
                break; // A placeholder or variable is not evidence of a stale command.
            }
            let Some(child) = help.subcommands.get(word) else {
                return Some(help.mismatch(path, *line, &command, word));
            };
            help = child;
            command.push(' ');
            command.push_str(word);
        }
        None
    }

    fn mismatch(&self, path: &str, line: usize, command: &str, word: &str) -> Finding {
        let (kind, expected, suggestion) = if let Some(new) = self.renamed.get(word) {
            (
                "renamed-flag",
                format!("{command} now uses {new}."),
                format!("Replace {word} with {new}."),
            )
        } else if word.starts_with('-') {
            let accepted = self
                .flags
                .iter()
                .chain(&self.options)
                .cloned()
                .collect::<Vec<_>>();
            let expected = if accepted.is_empty() {
                format!("{command} lists no flags or options.")
            } else {
                format!("{command} accepts: {}.", accepted.join(", "))
            };
            (
                "unknown-flag",
                expected,
                format!("Remove {word} or use an option listed for {command}."),
            )
        } else {
            let names = self.subcommands.keys().cloned().collect::<Vec<_>>();
            (
                "unknown-command",
                format!("{command} lists these subcommands: {}.", names.join(", ")),
                format!("Replace {word:?} with a documented subcommand of {command}."),
            )
        };
        Finding {
            path: path.into(),
            line,
            kind,
            evidence: word.into(),
            expected,
            suggestion,
            acceptance: format!(
                "The example uses only commands and flags listed in the committed help for {command}."
            ),
            uncertainty: "The fixture may be stale. Values and required arguments are not validated.",
        }
    }
}

impl Fixture {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let fixture: Fixture = serde_json::from_slice(bytes)?;
        if fixture.version != 1 || fixture.commands.is_empty() {
            return Err("Expected help fixture version 1 with at least one command".into());
        }
        for (name, help) in &fixture.commands {
            help.validate(name)?;
        }
        Ok(fixture)
    }

    pub fn check(&self, path: &str, first: usize, code: &str, report: &mut Report) {
        let mut words = Vec::new();
        let mut skip = false;
        for (offset, line) in code.lines().enumerate() {
            let line = line.trim_start();
            let line = line.strip_prefix("$ ").unwrap_or(line);
            let continuation = line.strip_suffix(" \\");
            let line = continuation.unwrap_or(line);
            // This is a static subset, not a shell. Avoid guessing which command
            // owns an option in a pipeline, substitution or compound example.
            if line.contains(['|', '&', ';', '`']) || line.contains("$(") {
                skip = true;
            } else if let Some(parts) = shlex::split(line) {
                words.extend(parts.into_iter().map(|word| (first + offset, word)));
            } else {
                skip = true;
            }
            if continuation.is_some() {
                continue;
            }
            if !skip
                && let Some(((_, program), args)) = words.split_first()
                && let Some(help) = self.commands.get(program)
            {
                report.examples += 1;
                if let Some(finding) = help.compare(path, program, args) {
                    report.findings.push(finding);
                }
            }
            words.clear();
            skip = false;
        }
    }
}

#[test]
fn committed_help_matches_izanami_cli() {
    use clap::CommandFactory;

    fn check(command: &clap::Command, help: &Help) {
        let name = command.get_name();
        if name == "help" {
            return; // Clap generates the help viewer recursively.
        }
        let mut flags = BTreeSet::new();
        let mut options = BTreeSet::new();
        for arg in command.get_arguments() {
            let names = if arg.get_action().takes_values() {
                &mut options
            } else {
                &mut flags
            };
            if let Some(short) = arg.get_short() {
                names.insert(format!("-{short}"));
            }
            if let Some(long) = arg.get_long() {
                names.insert(format!("--{long}"));
            }
        }
        assert_eq!(help.flags, flags, "{name} flags");
        assert_eq!(help.options, options, "{name} options");
        assert_eq!(
            help.subcommands.len(),
            command.get_subcommands().count(),
            "{name} subcommands"
        );
        for child in command.get_subcommands() {
            check(child, &help.subcommands[child.get_name()]);
        }
    }

    let fixture = Fixture::load(include_bytes!("../../.izanami/help.json")).unwrap();
    let mut cli = crate::Command::command();
    cli.build();
    check(&cli, &fixture.commands[cli.get_name()]);
}
