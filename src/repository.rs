use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

fn command(repo: &str) -> Command {
    let mut git = Command::new("git");
    git.arg("-C").arg(repo).env("GIT_NO_LAZY_FETCH", "1");
    git
}

pub fn git(repo: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let result = command(repo).args(args).output()?;
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        ));
    }
    Ok(result.stdout)
}

pub fn revision(repo: &str) -> io::Result<String> {
    let bytes = git(repo, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    Ok(String::from_utf8_lossy(&bytes).trim().into())
}

// One read-only process for the whole scan, including historical versions.
pub struct Blobs {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Blobs {
    pub fn open(repo: &str) -> io::Result<Self> {
        let mut child = command(repo)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = BufReader::new(child.stdout.take().unwrap());
        Ok(Self { child, output })
    }

    pub fn read(&mut self, id: &str) -> io::Result<Vec<u8>> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{id}")?;
        let mut header = String::new();
        self.output.read_line(&mut header)?;
        let size: usize = header
            .trim()
            .split(' ')
            .nth(2)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::other(format!("Missing Git blob {id}")))?;
        let mut bytes = vec![0; size];
        self.output.read_exact(&mut bytes)?;
        self.output.read_exact(&mut [0])?; // trailing newline
        Ok(bytes)
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

pub struct Edit {
    pub commit: String,
    pub day: u64,
    pub before: String,
    pub after: String,
}

pub fn history(repo: &str, revision: &str) -> io::Result<HashMap<Vec<u8>, Vec<Edit>>> {
    let log = git(
        repo,
        &[
            "log",
            "--since-as-filter=90 days ago",
            "--full-history",
            "--topo-order",
            "--no-merges",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--raw",
            "--no-abbrev",
            "-z",
            "--format=%H %ct",
            revision,
            "--",
            ":(top)*.rs",
            ":(top)*.go",
        ],
    )?;
    let mut files: HashMap<Vec<u8>, Vec<Edit>> = HashMap::new();
    let mut added = std::collections::HashSet::new();
    let mut fields = log.split(|&b| b == 0);
    let mut commit = "";
    let mut day = 0;
    let invalid = || io::Error::other("Invalid Git log record");
    while let Some(field) = fields.next() {
        let header = str::from_utf8(field).map_err(|_| invalid())?.trim();
        if header.is_empty() {
            continue;
        }
        if !header.starts_with(':') {
            let (hash, time) = header.split_once(' ').ok_or_else(invalid)?;
            commit = hash;
            day = time.parse::<u64>().map_err(|_| invalid())? / 86400;
            continue;
        }
        let path = fields.next().ok_or_else(invalid)?;
        let mut parts = header.split(' ');
        let before = parts.nth(2).ok_or_else(invalid)?;
        let after = parts.next().ok_or_else(invalid)?;
        // Stop at an addition rather than inheriting edits from a previously
        // deleted file at this path. Renames deliberately start a new history.
        let status = parts.next();
        if status == Some("A") {
            added.insert(path);
        } else if status == Some("M") && !added.contains(path) {
            files.entry(path.to_vec()).or_default().push(Edit {
                commit: commit.to_owned(),
                day,
                before: before.to_owned(),
                after: after.to_owned(),
            });
        }
    }
    Ok(files)
}
