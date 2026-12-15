use serde::{Deserialize, Serialize};

use crate::git::Git;
use crate::Result;

/// The kind of ref shown as a label next to a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
    Stash,
}

/// A branch, tag or HEAD label attached to a commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
    pub is_head: bool,
}

/// One commit as shown in the history list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitInfo {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub summary: String,
    pub refs: Vec<RefLabel>,
}

impl CommitInfo {
    /// The abbreviated commit hash.
    ///
    /// # Arguments
    /// * `len` - number of hex characters to keep
    ///
    /// # Returns
    /// The first `len` characters of the hash.
    pub fn short_id(&self, len: usize) -> &str {
        &self.id[..len.min(self.id.len())]
    }

    /// Whether this commit has more than one parent.
    ///
    /// # Returns
    /// `true` for merge commits.
    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

/// Which commits the history query starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogScope {
    AllRefs,
    CurrentBranch,
}

/// Options for loading history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogOptions {
    pub scope: LogScope,
    pub limit: Option<usize>,
    pub skip: usize,
    pub first_parent: bool,
    pub include_remotes: bool,
    pub include_stashes: bool,
    pub path: Option<String>,
    pub search: Option<String>,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self {
            scope: LogScope::AllRefs,
            limit: Some(500),
            skip: 0,
            first_parent: false,
            include_remotes: true,
            include_stashes: false,
            path: None,
            search: None,
        }
    }
}

const FIELD: char = '\u{1f}';
const RECORD: char = '\u{1e}';

/// Loads commits in topological order.
///
/// # Arguments
/// * `git` - runner for the repository
/// * `opts` - which commits to load and how many
///
/// # Returns
/// Commits newest first, or an empty list for a repository with no commits.
pub fn load_log(git: &Git, opts: &LogOptions) -> Result<Vec<CommitInfo>> {
    load_log_with_fields(git, opts, "%an", "%ae", "%at")
}

/// Loads the graph and subjects, with optional message, author or hash matching.
pub fn load_log_index(git: &Git, opts: &LogOptions) -> Result<Vec<CommitInfo>> {
    let Some(search) = opts.search.as_deref().filter(|search| !search.is_empty()) else {
        return load_log_with_fields(git, opts, "", "", "");
    };
    let needle = search.to_lowercase();
    let hash_search = (4..=64).contains(&search.len()) && search.bytes().all(|b| b.is_ascii_hexdigit());
    let mut query = LogOptions { limit: None, skip: 0, ..opts.clone() };
    let message_matches = load_log_with_fields(git, &query, "", "", "")?.into_iter().map(|commit| commit.id).collect::<std::collections::HashSet<_>>();
    query.search = None;
    let commits = load_log_with_fields(git, &query, "%an", "%ae", "")?;
    Ok(commits
        .into_iter()
        .filter(|commit| {
            (hash_search && commit.id.starts_with(&needle))
                || message_matches.contains(&commit.id)
                || commit.author.to_lowercase().contains(&needle)
                || commit.email.to_lowercase().contains(&needle)
        })
        .skip(opts.skip)
        .take(opts.limit.unwrap_or(usize::MAX))
        .map(|mut commit| {
            commit.author = String::new();
            commit.email = String::new();
            commit
        })
        .collect())
}

#[derive(Clone, Debug)]
pub struct CommitRowDetails {
    pub author: String,
    pub email: String,
    pub time: i64,
}

/// Loads the author and date for a window of commit IDs from the graph index.
pub fn load_log_rows(git: &Git, ids: &[String]) -> Result<Vec<(String, CommitRowDetails)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let format = format!("--format=%H{FIELD}{FIELD}%an{FIELD}%ae{FIELD}%at{RECORD}");
    let input = ids.join("\n") + "\n";
    let out = git.run_with_input(["log", "--no-walk=unsorted", "--stdin", "--no-patch", "--no-decorate", "--no-notes", &format], input.as_bytes())?;
    Ok(parse_log(&out).into_iter().map(|c| (c.id, CommitRowDetails { author: c.author, email: c.email, time: c.time })).collect())
}

fn load_log_with_fields(git: &Git, opts: &LogOptions, author: &str, email: &str, time: &str) -> Result<Vec<CommitInfo>> {
    if !git.succeeds(["rev-parse", "--verify", "-q", "HEAD"]) && opts.scope == LogScope::CurrentBranch {
        return Ok(Vec::new());
    }
    let mut args: Vec<String> = vec![
        "log".into(),
        "--topo-order".into(),
        "--date-order".into(),
        "--decorate=full".into(),
        format!("--format=%H{FIELD}%P{FIELD}{author}{FIELD}{email}{FIELD}{time}{FIELD}%s{FIELD}%D{RECORD}"),
        format!("--skip={}", opts.skip),
    ];
    if let Some(limit) = opts.limit {
        args.push(format!("--max-count={limit}"));
    }
    if opts.first_parent {
        args.push("--first-parent".into());
    }
    if let Some(search) = opts.search.as_deref().filter(|s| !s.is_empty()) {
        args.push("-i".into());
        args.push(format!("--grep={search}"));
    }
    match opts.scope {
        LogScope::AllRefs => {
            if !opts.include_stashes {
                args.push("--exclude=refs/stash".into());
            }
            if opts.include_remotes {
                args.push("--exclude=refs/cairn/*".into());
                args.push("--all".into());
            } else {
                args.push("--branches".into());
                args.push("--tags".into());
                args.push("HEAD".into());
            }
        }
        LogScope::CurrentBranch => {
            args.push("HEAD".into());
            if git.succeeds(["rev-parse", "--verify", "-q", "@{upstream}"]) {
                args.push("@{upstream}".into());
            }
        }
    }
    if let Some(path) = &opts.path {
        args.push("--".into());
        args.push(path.clone());
    }
    let out = match git.run(&args) {
        Ok(out) => out,
        Err(_) if !git.succeeds(["rev-parse", "--verify", "-q", "HEAD"]) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(parse_log(&out))
}

/// What to look for in a commit search. Empty fields are ignored; filled ones must all match.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitQuery {
    pub message: String,
    pub author: String,
    pub path: String,
    pub code: String,
    pub code_regex: bool,
    pub since: String,
    pub until: String,
    pub branch: Option<String>,
    pub limit: usize,
}

impl CommitQuery {
    /// Whether nothing was asked for.
    ///
    /// # Returns
    /// `true` when every field is empty.
    pub fn is_empty(&self) -> bool {
        [&self.message, &self.author, &self.path, &self.code, &self.since, &self.until].iter().all(|s| s.trim().is_empty())
    }
}

/// Searches every branch, or one, for commits by message, author, changed path, added or
/// removed code, and date.
///
/// # Arguments
/// * `git` - runner for the repository
/// * `q` - what to look for
///
/// # Returns
/// Matching commits, newest first.
pub fn search(git: &Git, q: &CommitQuery) -> Result<Vec<CommitInfo>> {
    if q.is_empty() || !git.succeeds(["rev-parse", "--verify", "-q", "HEAD"]) {
        return Ok(Vec::new());
    }
    let mut args: Vec<String> = vec![
        "log".into(),
        "--date-order".into(),
        "--decorate=full".into(),
        "-i".into(),
        format!("--format=%H{FIELD}%P{FIELD}%an{FIELD}%ae{FIELD}%at{FIELD}%s{FIELD}%D{RECORD}"),
        format!("--max-count={}", if q.limit == 0 { 300 } else { q.limit }),
    ];
    if !q.message.trim().is_empty() {
        args.push(format!("--grep={}", q.message.trim()));
    }
    if !q.author.trim().is_empty() {
        args.push(format!("--author={}", q.author.trim()));
    }
    if !q.code.is_empty() {
        args.push(if q.code_regex { format!("-G{}", q.code) } else { format!("-S{}", q.code) });
    }
    if !q.since.trim().is_empty() {
        args.push(format!("--since={}", q.since.trim()));
    }
    if !q.until.trim().is_empty() {
        args.push(format!("--until={}", q.until.trim()));
    }
    match &q.branch {
        Some(b) => args.push(b.clone()),
        None => {
            args.push("--exclude=refs/stash".into());
            args.push("--exclude=refs/cairn/*".into());
            args.push("--all".into());
        }
    }
    if !q.path.trim().is_empty() {
        args.push("--".into());
        let p = q.path.trim();
        args.push(match (p.contains(['*', '?', '[']), p.contains('/')) {
            (true, false) => format!(":(glob)**/{p}"),
            (true, true) => format!(":(glob){p}"),
            _ => p.to_string(),
        });
    }
    Ok(parse_log(&git.run(&args)?))
}

/// Parses the record format produced by [`load_log`].
///
/// # Arguments
/// * `out` - raw `git log` output
///
/// # Returns
/// The parsed commits in output order.
pub fn parse_log(out: &str) -> Vec<CommitInfo> {
    out.split(RECORD)
        .map(|r| r.trim_start_matches(['\n', '\r']))
        .filter(|r| !r.is_empty())
        .filter_map(|record| {
            let mut f = record.split(FIELD);
            let id = f.next()?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let parents = f
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let author = f.next().unwrap_or_default().to_string();
            let email = f.next().unwrap_or_default().to_string();
            let time = f.next().unwrap_or_default().trim().parse().unwrap_or(0);
            let summary = f.next().unwrap_or_default().to_string();
            let refs = parse_decorations(f.next().unwrap_or_default().trim());
            Some(CommitInfo { id, parents, author, email, time, summary, refs })
        })
        .collect()
}

/// Parses `%D` decoration text such as `HEAD -> main, origin/main, tag: v1`.
///
/// # Arguments
/// * `text` - the decoration string
///
/// # Returns
/// Labels in display order, the checked-out branch first.
pub fn parse_decorations(text: &str) -> Vec<RefLabel> {
    let mut labels = Vec::new();
    for part in text.split(", ").map(str::trim).filter(|p| !p.is_empty()) {
        let (part, is_head) = match part.strip_prefix("HEAD -> ") {
            Some(rest) => (rest, true),
            None => (part, false),
        };
        if part == "HEAD" {
            labels.push(RefLabel { name: "HEAD".into(), kind: RefKind::Head, is_head: true });
        } else if let Some(tag) = part.strip_prefix("tag: ") {
            let name = tag.strip_prefix("refs/tags/").unwrap_or(tag);
            labels.push(RefLabel { name: name.to_string(), kind: RefKind::Tag, is_head: false });
        } else if part == "refs/stash" {
            labels.push(RefLabel { name: "stash".into(), kind: RefKind::Stash, is_head: false });
        } else if let Some(name) = part.strip_prefix("refs/heads/") {
            labels.push(RefLabel { name: name.to_string(), kind: RefKind::LocalBranch, is_head });
        } else if let Some(name) = part.strip_prefix("refs/remotes/") {
            if !name.ends_with("/HEAD") {
                labels.push(RefLabel { name: name.to_string(), kind: RefKind::RemoteBranch, is_head: false });
            }
        } else {
            labels.push(RefLabel { name: part.to_string(), kind: RefKind::LocalBranch, is_head });
        }
    }
    labels.sort_by_key(|l| (!l.is_head, l.kind != RefKind::LocalBranch));
    labels
}

/// Full details of a single commit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitDetails {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub author_time: i64,
    pub committer: String,
    pub commit_time: i64,
    pub summary: String,
    pub body: String,
    pub files: Vec<ChangedFile>,
    pub signature: SignatureStatus,
}

/// Whether a commit carries a valid signature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureStatus {
    #[default]
    None,
    Good,
    Bad,
    Unknown,
}

/// A file touched by a commit, with line counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: char,
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

/// Loads message, files and stats for one commit.
///
/// # Arguments
/// * `git` - runner for the repository
/// * `id` - commit hash or revision
///
/// # Returns
/// The commit's details.
pub fn commit_details(git: &Git, id: &str) -> Result<CommitDetails> {
    let header = git.run([
        "show",
        "-s",
        &format!("--format=%H{FIELD}%P{FIELD}%an{FIELD}%ae{FIELD}%at{FIELD}%cn{FIELD}%ct{FIELD}%G?{FIELD}%s{FIELD}%b"),
        id,
    ])?;
    let mut f = header.splitn(10, FIELD);
    let mut d = CommitDetails {
        id: f.next().unwrap_or_default().trim().to_string(),
        parents: f.next().unwrap_or_default().split_whitespace().map(str::to_string).collect(),
        author: f.next().unwrap_or_default().to_string(),
        email: f.next().unwrap_or_default().to_string(),
        author_time: f.next().unwrap_or_default().trim().parse().unwrap_or(0),
        committer: f.next().unwrap_or_default().to_string(),
        commit_time: f.next().unwrap_or_default().trim().parse().unwrap_or(0),
        ..Default::default()
    };
    d.signature = match f.next().unwrap_or_default().trim() {
        "G" => SignatureStatus::Good,
        "B" | "R" => SignatureStatus::Bad,
        "N" | "" => SignatureStatus::None,
        _ => SignatureStatus::Unknown,
    };
    d.summary = f.next().unwrap_or_default().to_string();
    d.body = f.next().unwrap_or_default().trim().to_string();
    d.files = commit_files(git, id, d.parents.first().map(String::as_str))?;
    Ok(d)
}

/// The most changed files a commit can have for its lines to be counted. Counting makes git read
/// every version of every file, which takes minutes in a commit that moves gigabytes of assets.
const MAX_COUNTED_FILES: usize = 2000;

/// Lists files changed by a commit against its first parent.
///
/// # Arguments
/// * `git` - runner for the repository
/// * `id` - commit hash
/// * `parent` - first parent, or `None` for a root commit
///
/// # Returns
/// Changed files with status letters, and line counts unless the commit changes more than
/// `MAX_COUNTED_FILES` files.
pub fn commit_files(git: &Git, id: &str, parent: Option<&str>) -> Result<Vec<ChangedFile>> {
    let range: Vec<String> = match parent {
        Some(p) => vec![p.to_string(), id.to_string()],
        None => vec!["--root".into(), id.to_string()],
    };
    let mut status_args: Vec<String> = vec!["diff-tree".into(), "-r".into(), "-M".into(), "--name-status".into(), "-z".into()];
    status_args.extend(range.iter().cloned());
    let mut numstat_args: Vec<String> = vec!["diff-tree".into(), "-r".into(), "-M".into(), "--numstat".into(), "-z".into()];
    numstat_args.extend(range);

    let mut files = parse_name_status_z(&git.run(&status_args)?);
    if files.len() > MAX_COUNTED_FILES {
        return Ok(files);
    }
    let counts: std::collections::HashMap<String, (Option<u32>, Option<u32>)> = parse_numstat_z(&git.run(&numstat_args)?).into_iter().map(|(path, a, r)| (path, (a, r))).collect();
    for file in &mut files {
        if let Some((a, r)) = counts.get(&file.path) {
            file.added = *a;
            file.removed = *r;
        }
    }
    Ok(files)
}

/// One commit that changed a file, as listed in the file's history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersion {
    pub id: String,
    pub parent: Option<String>,
    pub author: String,
    pub time: i64,
    pub summary: String,
    pub path: String,
    pub old_path: Option<String>,
    pub status: char,
}

/// Lists every commit that changed a file, following it through renames.
///
/// # Arguments
/// * `git` - runner for the repository
/// * `path` - the file's current path relative to the repository root
/// * `limit` - the most commits to return
///
/// # Returns
/// Commits newest first, each with the file's path in that commit.
pub fn file_history(git: &Git, path: &str, limit: usize) -> Result<Vec<FileVersion>> {
    let out = git.run([
        "log".to_string(),
        "--follow".into(),
        "-M".into(),
        "--name-status".into(),
        format!("--max-count={limit}"),
        format!("--format={RECORD}%H{FIELD}%P{FIELD}%an{FIELD}%at{FIELD}%s"),
        "--".into(),
        path.to_string(),
    ])?;
    Ok(parse_file_history(&out))
}

fn parse_file_history(out: &str) -> Vec<FileVersion> {
    out.split(RECORD)
        .filter(|r| !r.trim().is_empty())
        .filter_map(|record| {
            let mut lines = record.lines();
            let header = lines.next()?;
            let mut f = header.split(FIELD);
            let id = f.next()?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let parent = f.next().unwrap_or_default().split_whitespace().next().map(str::to_string);
            let author = f.next().unwrap_or_default().to_string();
            let time = f.next().unwrap_or_default().trim().parse().unwrap_or(0);
            let summary = f.next().unwrap_or_default().to_string();
            let change = lines.map(str::trim_end).find(|l| l.contains('\t'))?;
            let cols: Vec<&str> = change.split('\t').collect();
            let status = cols[0].chars().next().unwrap_or('M');
            let (path, old_path) = match cols.as_slice() {
                [_, old, new, ..] => (new.to_string(), Some(old.to_string())),
                [_, p] => (p.to_string(), None),
                _ => return None,
            };
            Some(FileVersion { id, parent, author, time, summary, path, old_path, status })
        })
        .collect()
}

fn parse_name_status_z(out: &str) -> Vec<ChangedFile> {
    let mut parts = out.split('\0').filter(|s| !s.is_empty()).peekable();
    let mut files = Vec::new();
    while let Some(code) = parts.next() {
        let status = code.chars().next().unwrap_or('M');
        if status.is_ascii_hexdigit() && code.len() >= 40 {
            continue;
        }
        if status == 'R' || status == 'C' {
            let old = parts.next().unwrap_or_default().to_string();
            let new = parts.next().unwrap_or_default().to_string();
            files.push(ChangedFile { path: new, old_path: Some(old), status, added: None, removed: None });
        } else {
            let path = parts.next().unwrap_or_default().to_string();
            files.push(ChangedFile { path, old_path: None, status, added: None, removed: None });
        }
    }
    files
}

fn parse_numstat_z(out: &str) -> Vec<(String, Option<u32>, Option<u32>)> {
    let mut result = Vec::new();
    let mut parts = out.split('\0').filter(|s| !s.is_empty());
    while let Some(entry) = parts.next() {
        let entry = entry.trim_start_matches('\n');
        let mut cols = entry.splitn(3, '\t');
        let (Some(a), Some(r)) = (cols.next(), cols.next()) else { continue };
        if a.len() >= 40 && r.is_empty() {
            continue;
        }
        let path = match cols.next() {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => {
                let _old = parts.next();
                parts.next().unwrap_or_default().to_string()
            }
        };
        result.push((path, a.parse().ok(), r.parse().ok()));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_and_decorations() {
        let out = format!(
            "aaa{FIELD}bbb ccc{FIELD}Ann{FIELD}a@x{FIELD}1700000000{FIELD}Merge things{FIELD}HEAD -> refs/heads/main, refs/remotes/origin/main, refs/remotes/origin/HEAD, tag: refs/tags/v1{RECORD}\nbbb{FIELD}{FIELD}Bob{FIELD}b@x{FIELD}1690000000{FIELD}init{FIELD}{RECORD}"
        );
        let log = parse_log(&out);
        assert_eq!(log.len(), 2);
        assert!(log[0].is_merge());
        assert_eq!(log[0].refs[0], RefLabel { name: "main".into(), kind: RefKind::LocalBranch, is_head: true });
        assert_eq!(log[0].refs[1].kind, RefKind::RemoteBranch);
        assert_eq!(log[0].refs[2].kind, RefKind::Tag);
        assert!(log[1].parents.is_empty());
    }

    #[test]
    fn counts_lines_only_in_commits_of_a_reasonable_size() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(dir.path());
        git.run(["init", "-q"]).unwrap();
        git.run(["config", "user.email", "ann@example.com"]).unwrap();
        git.run(["config", "user.name", "Ann"]).unwrap();
        std::fs::write(dir.path().join("small.txt"), "one\ntwo\n").unwrap();
        git.run(["add", "."]).unwrap();
        git.run(["commit", "-qm", "Small"]).unwrap();
        let small = commit_details(&git, "HEAD").unwrap();
        assert_eq!(small.files.len(), 1);
        assert_eq!((small.files[0].added, small.files[0].removed), (Some(2), Some(0)));
        for i in 0..=MAX_COUNTED_FILES {
            std::fs::write(dir.path().join(format!("{i}.txt")), format!("{i}\n")).unwrap();
        }
        git.run(["add", "."]).unwrap();
        git.run(["commit", "-qm", "Huge"]).unwrap();
        let huge = commit_details(&git, "HEAD").unwrap();
        assert_eq!(huge.files.len(), MAX_COUNTED_FILES + 1);
        assert!(huge.files.iter().all(|f| f.added.is_none() && f.removed.is_none()));
    }

    #[test]
    fn searches_by_code_author_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(dir.path());
        git.run(["init", "-q"]).unwrap();
        git.run(["config", "user.email", "ann@example.com"]).unwrap();
        git.run(["config", "user.name", "Ann"]).unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "fn start() {}\n").unwrap();
        git.run(["add", "."]).unwrap();
        git.run(["commit", "-qm", "Add start"]).unwrap();
        std::fs::write(dir.path().join("notes.md"), "hello\n").unwrap();
        git.run(["add", "."]).unwrap();
        git.run(["-c", "user.name=Bob", "-c", "user.email=bob@example.com", "commit", "-qm", "Write notes"]).unwrap();
        let find = |q: CommitQuery| search(&git, &q).unwrap().into_iter().map(|c| c.summary).collect::<Vec<_>>();
        assert_eq!(find(CommitQuery { code: "start()".into(), ..Default::default() }), vec!["Add start"]);
        assert_eq!(find(CommitQuery { author: "bob".into(), ..Default::default() }), vec!["Write notes"]);
        assert_eq!(find(CommitQuery { path: "*.rs".into(), ..Default::default() }), vec!["Add start"]);
        assert_eq!(find(CommitQuery { message: "NOTES".into(), ..Default::default() }), vec!["Write notes"]);
        assert!(find(CommitQuery::default()).is_empty());
    }

    #[test]
    fn indexes_history_by_hash_and_loads_only_requested_rows() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(dir.path());
        git.run(["init", "-q"]).unwrap();
        git.run(["config", "user.name", "Ann"]).unwrap();
        git.run(["config", "user.email", "ann@example.com"]).unwrap();
        git.run(["commit", "--allow-empty", "-qm", "First commit"]).unwrap();
        let first = git.run(["rev-parse", "HEAD"]).unwrap().trim().to_string();
        let prefix = first[..10].to_ascii_uppercase();
        git.run(["-c", "user.name=Bob", "-c", "user.email=bob@example.com", "commit", "--allow-empty", "-qm", "Second commit", "-m", &prefix]).unwrap();
        let opts = LogOptions { scope: LogScope::CurrentBranch, limit: None, ..Default::default() };
        let index = load_log_index(&git, &opts).unwrap();
        assert_eq!(index.len(), 2);
        assert_eq!(index[0].summary, "Second commit");
        assert_eq!(index[0].parents, std::slice::from_ref(&first));
        assert!(index.iter().all(|commit| commit.author.is_empty() && commit.time == 0));
        let hash_matches = load_log_index(&git, &LogOptions { search: Some(first.clone()), ..opts.clone() }).unwrap();
        assert_eq!(hash_matches.len(), 1);
        assert_eq!(hash_matches[0].id, first);
        let prefix_matches = load_log_index(&git, &LogOptions { search: Some(prefix), ..opts.clone() }).unwrap();
        assert_eq!(prefix_matches, index);
        let by_author = |query: &str| load_log_index(&git, &LogOptions { search: Some(query.into()), ..opts.clone() }).unwrap();
        assert_eq!(by_author("ANN"), index[1..]);
        assert_eq!(by_author("BOB@EXAMPLE.COM"), index[..1]);
        assert_eq!(by_author("@example.com"), index);
        let rows = load_log_rows(&git, std::slice::from_ref(&first)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, first);
        assert_eq!(rows[0].1.author, "Ann");
        assert_eq!(rows[0].1.email, "ann@example.com");
        assert!(rows[0].1.time > 0);
    }

    #[test]
    fn parses_file_history_with_renames() {
        let out = format!(
            "{RECORD}ccc{FIELD}bbb{FIELD}Ann{FIELD}1700000200{FIELD}Move it\n\nR092\tsrc/old.rs\tsrc/new.rs\n{RECORD}bbb{FIELD}{FIELD}Bob{FIELD}1700000100{FIELD}Add it\n\nA\tsrc/old.rs\n"
        );
        let h = parse_file_history(&out);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].status, 'R');
        assert_eq!(h[0].path, "src/new.rs");
        assert_eq!(h[0].old_path.as_deref(), Some("src/old.rs"));
        assert_eq!(h[0].parent.as_deref(), Some("bbb"));
        assert_eq!(h[1].status, 'A');
        assert!(h[1].parent.is_none());
    }
}
