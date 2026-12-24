mod agent;
mod agents;
mod autoprune;
mod collide;
mod color;
mod doctor;
mod explain;
mod merge_cache;
mod native;
mod pricing;
mod print;
mod run;
mod safe;
mod throwaway;
mod transcripts;

use clap::{CommandFactory, Parser, Subcommand};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::ops::{branch, merge, revert, review, setup, undo, work, worktree, worktree_gc};
use spruce_vcs_core::pr::Gh;
use spruce_vcs_core::{
    NewCheck, Options, Out, Outcome, Repo, journal, journal_gc, journal_prune, journal_store, journal_stream,
    lockmerge, mark_follow, marks, records, remote_read, search, sparse, usage, why,
};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The process's own directory: the only place the CLI asks for it.
fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// How the CLI opens repositories: identity and journal push policy from git and spruce config; relative paths
/// from the current directory; steps it records itself attributed to the agent that runs it, if any.
pub fn options() -> Options {
    let agent = std::env::var_os("CLAUDECODE").is_some().then(|| "claude-code".to_string());
    let o = Options { cwd: Some(cwd()), agent, ..Options::from_config() };
    if safe::asked() { o.safe() } else { o }
}

pub fn open_repo() -> Result<Repo> {
    safe::seen(Repo::open(&cwd(), options()))
}

pub fn open_at(dir: &Path) -> Result<Repo> {
    safe::seen(Repo::open(dir, Options { cwd: Some(dir.to_path_buf()), ..options() }))
}

/// Text of a file, or of stdin for `-`.
pub fn read_text(path: &Path) -> Result<String> {
    if path == Path::new("-") {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(std::fs::read_to_string(path)?)
    }
}

/// `--file F` / `--desc-file F`: read here (stdin included), passed to the core as text.
fn text_arg(f: Option<PathBuf>) -> Result<Option<String>> {
    f.map(|f| read_text(&f)).transpose()
}

/// `--output-file F`: what a program printed is not always text.
fn output_arg(path: &Path) -> Result<String> {
    let mut bytes = vec![];
    match path == Path::new("-") {
        true => std::io::stdin().read_to_end(&mut bytes)?,
        false => std::fs::File::open(path)?.read_to_end(&mut bytes)?,
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Parser)]
#[command(name = "spruce", version = env!("SPRUCE_VERSION"), about = "Branch-as-task version control for agents, on top of plain git")]
struct Cli {
    /// Machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,
    /// Colour the human output: auto (in a terminal, unless NO_COLOR is set), always, never
    #[arg(long, global = true, value_enum, default_value_t = color::When::Auto)]
    color: color::When,
    /// Safe mode: refuse to store or publish secrets, unknown binary files and oversized files (also: safe = true in
    /// .spruce/config.toml or <git dir>/spruce/config.toml, SPRUCE_SAFE=1)
    #[arg(long, global = true)]
    safe: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Look for what safe mode forbids
    Safe {
        #[command(subcommand)]
        cmd: safe::SafeCmd,
    },
    /// Set up spruce in a directory; seeds main on the remote if it is empty
    #[command(visible_alias = "setup")]
    Init {
        path: Option<PathBuf>,
        /// Any git URL (GitHub, GitLab, ssh, a local path)
        #[arg(long)]
        remote: Option<String>,
        /// Create a bare repository at PATH and use it as the remote
        #[arg(long, value_name = "PATH")]
        create_remote: Option<PathBuf>,
        /// Keep main as a local branch (no remote needed; with one, task branches still go there)
        #[arg(long)]
        local_main: bool,
        /// Do not set up the lock-file merge driver (.gitattributes lines and git config)
        #[arg(long)]
        no_lock_driver: bool,
    },
    /// Clone a repository and leave it detached at main
    Clone {
        url: String,
        dest: Option<PathBuf>,
        /// Only these directories (relative to the root; top-level files come too): a sparse checkout of a partial
        /// clone, whose file contents are fetched when needed (repeatable)
        #[arg(long = "path", value_name = "DIR")]
        paths: Vec<String>,
    },
    /// git merge driver for lock files: regenerates them from the merged manifests
    MergeDriver {
        #[command(subcommand)]
        cmd: MergeDriverCmd,
    },
    /// Start a branch (= a task) from the head of main
    Start {
        summary: Vec<String>,
        #[arg(long)]
        name: Option<String>,
        /// Stack it on another open branch: start from its head, follow it, land after it
        #[arg(long, value_name = "BRANCH", conflicts_with = "from_step")]
        on: Option<String>,
        /// Start from the working tree of a journal step: its snapshot is the first checkpoint, on the main
        /// commit that step's branch was based on
        #[arg(long, value_name = "N")]
        from_step: Option<u64>,
        /// Journal session of --from-step (default: the current one)
        #[arg(long, requires = "from_step")]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, requires = "from_step", value_name = "ID")]
        journal_source: Option<String>,
        /// Create a separate worktree for the branch
        #[arg(long)]
        worktree: bool,
        #[arg(long, requires = "worktree")]
        dir: Option<PathBuf>,
        /// The new worktree checks out only these directories (default: the sparse paths of this worktree)
        #[arg(long = "path", value_name = "DIR", requires = "worktree", conflicts_with = "full")]
        paths: Vec<String>,
        /// The new worktree checks out every file, even when this one is sparse
        #[arg(long, requires = "worktree")]
        full: bool,
    },
    /// Undo a merged task (or a commit on main) through a new branch; it is reviewed, finished and landed like any other
    /// task, by a person, or by an agent with `spruce merge --agent` where main allows it. Lands nothing itself
    Revert {
        /// Task branch or commit on main
        target: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Where code came from: the task, the agent step and the prompt behind a line (or every task behind a file)
    Why {
        /// PATH or PATH:LINE
        target: String,
        #[arg(long)]
        line: Option<usize>,
        /// Look at this revision instead of the working tree
        #[arg(long)]
        rev: Option<String>,
    },
    /// The class of a path (cache, local, hidden, source), the path rule that decided it and where the rule comes
    /// from (`[paths] rules` in .spruce/config.toml, an old key, built-in)
    Explain {
        /// A path relative to the current directory; a trailing `/` names a folder that is not there
        path: String,
    },
    /// Worktrees: one per task, for agents working in parallel
    Worktree {
        #[command(subcommand)]
        cmd: Option<WorktreeCmd>,
    },
    /// Run a command in a throwaway worktree at a commit (default: HEAD, committed work only); the worktree is
    /// removed when the command ends, also on Ctrl-C or SIGTERM. The exit code is the command's (127: it cannot
    /// start)
    Run {
        /// The revision to check out (a commit, a branch, a task, `main`)
        #[arg(long)]
        rev: Option<String>,
        /// Check PATH out from REV into the worktree (a file or a folder, relative to the root; repeatable)
        #[arg(long = "take", value_name = "REV:PATH")]
        takes: Vec<String>,
        /// Keep the worktree and print its path
        #[arg(long)]
        keep: bool,
        /// Record how the command ended as the result of the check NAME, at the commit it ran on: a success when it
        /// exits with 0, else a failure (see `spruce check record`). Not with --take: such a tree is no commit
        #[arg(long, value_name = "NAME")]
        check: Option<String>,
        /// The task the result belongs to (default: the one --rev names, else the current one)
        #[arg(long, value_name = "TASK", requires = "check")]
        task: Option<String>,
        /// The command and its arguments
        #[arg(last = true, required = true, value_name = "CMD")]
        command: Vec<String>,
    },
    /// Results of checks (tests, linters, CI jobs) of a task at a commit; `[merge] required_checks` names those a landing
    /// needs
    Check {
        #[command(subcommand)]
        cmd: CheckCmd,
    },
    /// Checkpoint all changes (no staging, no message)
    Commit {
        paths: Vec<String>,
        #[arg(long)]
        push: bool,
        #[arg(long)]
        no_verify: bool,
    },
    /// Show or set the branch description (the future commit message on main)
    Desc {
        text: Vec<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        append: bool,
    },
    /// Publish the branch
    Push {
        #[arg(short, long)]
        force: bool,
        /// Send nothing: show who would get what (branches, commits, records, journals and what is in them)
        #[arg(long)]
        dry_run: bool,
    },
    /// Merge main (and the remote branch) into the current branch
    Pull {
        #[arg(long = "continue")]
        cont: bool,
        #[arg(long, conflicts_with = "cont")]
        abort: bool,
    },
    /// Where you are, who lands here (`landing`: manual, or agent when main has `merge.agent = true`), what is in an
    /// agent's way, and what to do next
    Status,
    /// Uncommitted changes, or with --branch everything the branch contributes
    Diff {
        #[arg(long)]
        branch: bool,
        #[arg(long)]
        stat: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Mark the branch ready to merge
    Ready {
        #[arg(long)]
        off: bool,
    },
    /// Commit, push, set the description and mark ready. Never lands: `spruce merge` does
    Finish {
        #[arg(long)]
        desc: Option<String>,
        #[arg(long, conflicts_with = "desc")]
        desc_file: Option<PathBuf>,
        /// Commit and send nothing: show who would get what, as `push --dry-run` does
        #[arg(long)]
        dry_run: bool,
    },
    /// Squash-merge a branch into main: marked ready at its head, with no change request open there,
    /// `merge.required_approvals` approvals, a success there of each of `merge.required_checks`, and the approvals of
    /// path owners for the protected files it changes (.spruce/owners on main); else exit 9 (`merge_policy`), also with
    /// --dry-run. A person runs it, or with --agent a registered agent
    Merge {
        branch: Option<String>,
        /// Land the open branches it is stacked on first, bottom up
        #[arg(long, conflicts_with = "dry_run")]
        stack: bool,
        /// Land nothing: say whether it would, and show who would get what
        #[arg(long)]
        dry_run: bool,
        #[arg(long, requires = "dry_run")]
        offline: bool,
        /// Land although the merge policy (ready, no open change request, approvals, checks) does not allow it, and keep
        /// REASON (one line) and what was bypassed in the task's record. Nothing else is bypassed: not path owners, a conflict,
        /// a lock, or what safe mode refuses
        #[arg(long = "override", value_name = "REASON")]
        override_reason: Option<String>,
        /// Land as the agent registered with exactly this address: main has `merge.agent = true` in .spruce/config.toml,
        /// and in .spruce/people.toml the entry with role = "agent" and on_behalf_of a person there. The landing names the
        /// agent and that person. No --override; approvals under the agent's, the author's or this clone's identity do
        /// not count, nor does a requested fix they resolved with nothing committed since. spruce runs no checks: run the
        /// project's first, those of `merge.required_checks` with `spruce run --check`
        #[arg(long, value_name = "EMAIL")]
        agent: Option<String>,
        /// The commit the checks passed at: land only if the branch is still there (else `head_moved`, exit 5)
        #[arg(long, value_name = "COMMIT", requires = "agent", conflicts_with = "stack")]
        head: Option<String>,
    },
    /// GitHub pull requests of tasks, through your `gh` login: adopt, open, sync, show, reply, attach, list
    Pr {
        #[command(subcommand)]
        cmd: PrCmd,
    },
    /// The review of a branch, threads on lines included; with --comment add a comment (optionally requesting changes or
    /// approving), or with --at, --reply, --resolve talk about lines of its diff
    Review {
        branch: Option<String>,
        /// What to say
        #[arg(long, short = 'm', value_name = "TEXT")]
        comment: Option<String>,
        /// Mark the branch "changes requested" (it cannot land until an approval, or a push and a new `spruce ready`)
        #[arg(long, conflicts_with = "approve")]
        request_changes: bool,
        /// Approve the branch at its head; ends a change request there, but not the fixes requested in threads
        #[arg(long)]
        approve: bool,
        /// Start a thread on lines of the branch's diff: PATH:LINE or PATH:FIRST-LAST, with --comment
        #[arg(long, value_name = "PATH:LINES", conflicts_with_all = ["request_changes", "approve"])]
        at: Option<String>,
        /// Count the lines of --at in the file as the branch has it (new), or as it was before (old: deleted lines)
        #[arg(long, value_name = "SIDE", requires = "at", default_value = "new", value_parser = ["new", "old"])]
        side: String,
        /// The branch cannot land until the thread is resolved, whatever is pushed or approved meanwhile
        #[arg(long, requires = "at")]
        request_fix: bool,
        /// Answer in a thread, with --comment
        #[arg(long, value_name = "THREAD", conflicts_with_all = ["request_changes", "approve", "at"])]
        reply: Option<String>,
        /// Resolve a thread; --comment is its last reply
        #[arg(long, value_name = "THREAD", conflicts_with_all = ["request_changes", "approve", "at", "reply"])]
        resolve: Option<String>,
        /// Open a resolved thread again
        #[arg(long, value_name = "THREAD", conflicts_with_all = ["request_changes", "approve", "at", "reply", "resolve"])]
        reopen: Option<String>,
        /// Show one thread
        #[arg(long, value_name = "THREAD", conflicts_with_all = ["comment", "request_changes", "approve", "at", "reply", "resolve", "reopen"])]
        thread: Option<String>,
    },
    /// Close branches without merging (they can be reopened)
    Close {
        names: Vec<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Branch listing and management
    Branch {
        #[command(subcommand)]
        cmd: Option<BranchCmd>,
    },
    /// Switch to a branch, or --detach to look at main
    Switch {
        name: Option<String>,
        #[arg(long)]
        detach: bool,
    },
    /// Lock files or directories for the current branch: other branches may not change them until it is merged or
    /// closed
    Lock {
        #[arg(required = true)]
        paths: Vec<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Release locks of the current branch (all of them without paths)
    Unlock {
        paths: Vec<String>,
        /// Break a lock another branch holds
        #[arg(long)]
        force: bool,
    },
    /// List file locks
    Locks,
    /// Where task records (tasks, reviews, marks, locks) are kept, `records = "remote" | "local"` in the config, and
    /// the way back from local ones
    Records {
        #[command(subcommand)]
        cmd: Option<RecordsCmd>,
    },
    /// Marks: named deploy pointers to commits on main (`spruce mark` / `spruce marks` alone lists them)
    #[command(alias = "marks")]
    Mark {
        #[command(subcommand)]
        cmd: Option<MarkCmd>,
    },
    /// Move a task's changes to some paths into a new task: NEW gets them on the same base, NAME keeps the rest
    Split {
        /// The task to split
        branch: String,
        /// Files or directories (pathspecs) whose changes move to the new task
        #[arg(long, required = true, num_args = 1..)]
        paths: Vec<String>,
        /// Name of the new task (default: from the summary)
        #[arg(long)]
        name: Option<String>,
        /// What the new task is
        summary: Vec<String>,
    },
    /// Mark files a pull left conflicted (committed with markers) as resolved; without paths, every file whose
    /// markers are gone. Checkpoints the resolution
    Resolve { paths: Vec<String> },
    /// Inspect and resolve conflicts
    Conflict {
        #[command(subcommand)]
        cmd: ConflictCmd,
    },
    /// Discard changes to paths, or roll the working tree back to a journal step
    Restore {
        paths: Vec<String>,
        #[arg(short, long)]
        source: Option<String>,
        #[arg(long)]
        step: Option<u64>,
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, requires = "step", value_name = "ID")]
        journal_source: Option<String>,
    },
    /// Undo exactly what journal step N (or steps N..M) did, keeping later changes (3-way merge)
    Undo {
        /// Step or inclusive range: 12 or 12..15
        #[arg(long)]
        step: String,
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        /// Show what would change and whether it conflicts; touch nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// The agent journal: every recorded step
    #[command(args_conflicts_with_subcommands = true)]
    Journal {
        #[command(subcommand)]
        cmd: Option<JournalCmd>,
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        /// Only the last N steps
        #[arg(short)]
        n: Option<usize>,
    },
    /// Tokens and estimated cost of agent work, by model, branch and session
    Usage {
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        /// Only usage since: 7d, 12h, 2w, or a date (2026-12-01)
        #[arg(long)]
        since: Option<String>,
    },
    /// Commits on main, newest first: the task each one lands and who landed it
    Log {
        #[arg(short)]
        n: Option<usize>,
    },
    /// Sparse checkout of this worktree: only some directories (relative to the root) are on disk
    Sparse {
        #[command(subcommand)]
        cmd: Option<SparseCmd>,
    },
    /// List files of a revision (default main): of this repository, or with --remote of any git repository without
    /// cloning it. REV: main, a task branch, a mark (marks/prod), a tag, a commit; one argument REV:PATH works too
    Ls {
        /// A git URL, a local path, or a remote of this repository (origin); works outside any repository
        #[arg(long, value_name = "URL|NAME")]
        remote: Option<String>,
        /// Everything below PATH, not just its own entries
        #[arg(short, long)]
        recursive: bool,
        rev: Option<String>,
        path: Option<String>,
    },
    /// Print a file of a revision as raw bytes: of this repository, or with --remote of any git repository without
    /// cloning it. REV:PATH, or PATH alone for main; --json gives the text, or base64 for a binary file
    Cat {
        /// A git URL, a local path, or a remote of this repository (origin); works outside any repository
        #[arg(long, value_name = "URL|NAME")]
        remote: Option<String>,
        /// REV:PATH (main:src/lib.rs, marks/prod:Cargo.toml, a1b2c3d:README.md) or PATH
        spec: String,
    },
    /// Check main: every commit a spruce landing with merged metadata, landed by a person or an external agent
    /// from .spruce/people.toml, or with `spruce merge --agent` by an agent that main allowed right before it; protected
    /// files (.spruce/owners) approved by their owners; signed with the lander's own key when people.toml has their
    /// signing_key (ssh-keygen and gpg verify it); each judged by the policy in force right before it; and every mark: moved only forward, its ref matching its metadata,
    /// on main (exit 1 on violations; those accepted in .spruce/verify.toml on main are reported, not counted). Without these files
    /// on main, <git dir>/spruce/people.toml and verify.toml are read
    Verify,
    /// Full-text search over the agent journal: prompts, replies, tool calls (newest first)
    Search {
        /// Words (all must match) and "quoted phrases"; case-insensitive
        #[arg(required = true)]
        query: Vec<String>,
        /// prompt, message, tool, pr (PR discussions) or all
        #[arg(long = "type", default_value = "all")]
        kind: String,
        /// Only steps that belong to this branch
        #[arg(long)]
        branch: Option<String>,
        /// Only this session (id or prefix)
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        /// At most N results
        #[arg(short, default_value_t = 20)]
        n: usize,
        /// Search tool outputs too (slower: not cached)
        #[arg(long)]
        deep: bool,
    },
    /// Browse the repository, branches, changes and the agent journal in a web browser
    #[command(args_conflicts_with_subcommands = true)]
    Serve {
        #[command(subcommand)]
        cmd: Option<ServeCmd>,
        #[arg(long, default_value_t = 7420)]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// Open the browser
        #[arg(long)]
        open: bool,
        /// Fetch from the remote every N seconds (0 = never)
        #[arg(long, default_value_t = 30)]
        fetch_interval: u64,
        /// Pages only: no review, merge or close actions, no background fetch
        #[arg(long)]
        read_only: bool,
        /// Let visitors from the network read without a login: the code, the agents' prompts and the output of their
        /// commands. They never act. Default: without a login the network sees nothing
        #[arg(long)]
        public_read: bool,
        /// The address of the HTTPS reverse proxy on this machine that passes requests to the viewer. Only through it can
        /// one log in from the network, with the one-time code printed at the start (10 minutes; the login lasts 8 hours).
        /// Default: none, nobody logs in from the network. Local use needs no login
        #[arg(long, value_name = "https://HOST[:PORT]")]
        public_url: Option<String>,
    },
    /// Agent integration
    Agent {
        #[command(subcommand)]
        cmd: AgentCmd,
    },
    /// The operation log: every spruce operation that moved refs, and undo
    Op {
        #[command(subcommand)]
        cmd: Option<OpCmd>,
    },
    /// Check everything the work depends on: git, the spruce programs, agents and their hooks, room and access, merge
    /// drivers, remotes, the signing key, the journal, tracked secrets. Changes and sends nothing. Exit 1: something is
    /// in the way; 6: only the network or a login is
    Doctor {
        /// Put back what spruce installs: old instructions nobody changed, missing hooks and merge drivers. Each file is
        /// backed up first; no process is stopped
        #[arg(long)]
        fix: bool,
        /// One part of the report, for doctor itself
        #[arg(long, hide = true, value_name = "NAME")]
        part: Option<String>,
    },
    /// Print a shell completion script (e.g. `spruce completions zsh > ~/.zfunc/_spruce`)
    Completions { shell: clap_complete::Shell },
}

#[derive(Subcommand)]
enum OpCmd {
    /// Operations, newest first
    Log {
        #[arg(short)]
        n: Option<usize>,
    },
    /// What operation N did to which refs
    Show { n: u64 },
    /// Put back every ref operation N (default: the newest not yet undone) moved; main on the remote is undone by
    /// landing a revert
    Undo {
        n: Option<u64>,
        /// Put local refs back even if they moved since
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum CheckCmd {
    /// Record a result: for CI and other programs that ran the check themselves (`spruce run --check` runs a command and
    /// records how it ended). The last result of a name at a commit counts, the earlier ones stay as history
    Record {
        /// The name of the check, as in `[merge] required_checks`
        name: String,
        /// How it ended
        #[arg(long, value_name = "OUTCOME", value_parser = ["success", "failure"])]
        outcome: String,
        /// The task (default: the current one)
        #[arg(long)]
        task: Option<String>,
        /// The commit that was checked (default: HEAD); its full id is recorded
        #[arg(long, value_name = "REV")]
        commit: Option<String>,
        /// When it ended, RFC 3339 (default: now)
        #[arg(long, value_name = "TIME")]
        completed_at: Option<String>,
        /// Where more can be read (http or https), shared with the result; credentials in it are not stored
        #[arg(long, value_name = "URL")]
        link: Option<String>,
        /// What it printed: redacted, at most the last 16 KiB, kept in this clone only
        #[arg(long, value_name = "TEXT", conflicts_with = "output_file")]
        output: Option<String>,
        /// The same from a file (`-`: stdin)
        #[arg(long, value_name = "FILE")]
        output_file: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum RecordsCmd {
    /// Show what records kept in this clone would put on the remote; with --yes, publish them and share records again
    Publish {
        #[arg(long)]
        yes: bool,
        /// Records changed both here and on the remote: keep ours or theirs
        #[arg(long, value_name = "SIDE", value_parser = ["ours", "theirs"])]
        diverged: Option<String>,
    },
    /// Show which records of this clone the remote does not have; with --yes, delete them and take the remote's
    Discard {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum MarkCmd {
    /// Every mark: target, its title, how far behind main, paused
    List,
    /// One mark and its events, newest first
    Show { name: String },
    /// Create a mark at COMMIT (default: the head of main); it must be on main
    Create {
        name: String,
        #[arg(long, value_name = "COMMIT")]
        at: Option<String>,
        /// Paths the mark cares about (for `mark follow`)
        #[arg(long, num_args = 1..)]
        paths: Vec<String>,
    },
    /// Move a mark forward to COMMIT (default: the head of main); refused when that is not ahead of it, or the mark
    /// is paused
    Move { name: String, commit: Option<String> },
    /// Move a mark back to COMMIT, an ancestor of its target
    Rollback {
        name: String,
        commit: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Keep a mark from moving forward until it is resumed
    Pause {
        name: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Let a paused mark move again
    Resume { name: String },
    /// Add an entry to a mark's log: what was done with it at its current target
    Log {
        name: String,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Delete a mark (both refs)
    Delete { name: String },
    /// Move a mark along main by itself: fetch, run --check on the head of main, move the mark, run --run (the
    /// deploy); a failed deploy rolls the mark back and pauses it. Commands run with `sh -c` in the root of the
    /// working tree; the candidate is in $SPRUCE_COMMIT
    Follow {
        name: String,
        /// The deploy: a shell command run after the mark moved to the candidate
        #[arg(long, value_name = "CMD")]
        run: String,
        /// A shell command run on the candidate before the mark moves; a failure keeps the mark where it is
        #[arg(long, value_name = "CMD")]
        check: Option<String>,
        /// Seconds between iterations
        #[arg(long, value_name = "SECS", default_value_t = 30)]
        interval: u64,
        /// One iteration; the exit code says what happened (0 moved or nothing to do, 1 check failed, 5 paused or
        /// deploy failed)
        #[arg(long)]
        once: bool,
    },
    /// Wait until a mark's target or paused state changes, then print it (exit 3 on timeout)
    Watch {
        name: String,
        /// Give up after SECS (exit 3, `timeout`)
        #[arg(long, value_name = "SECS")]
        timeout: Option<u64>,
        /// Seconds between fetches
        #[arg(long, value_name = "SECS", default_value_t = 5)]
        interval: u64,
        /// Wait for a target other than COMMIT (default: the mark's target now)
        #[arg(long, value_name = "COMMIT")]
        from: Option<String>,
    },
}

#[derive(Subcommand)]
enum BranchCmd {
    List {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        ready: bool,
    },
    Show {
        name: Option<String>,
    },
    Reopen {
        name: String,
    },
    /// Track a branch another program made (writes only spruce metadata; no worktree, no push unless --push)
    Adopt {
        name: String,
        /// Where it started (default: merge base with main)
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        desc: Option<String>,
        #[arg(long, conflicts_with = "desc")]
        desc_file: Option<PathBuf>,
        /// The task's id in the other program
        #[arg(long)]
        external_id: Option<String>,
        #[arg(long)]
        push: bool,
        /// Stacked on this open branch (as `spruce start --on`)
        #[arg(long)]
        on: Option<String>,
    },
    /// Record that another program landed the branch on main as COMMIT
    Merged {
        name: String,
        #[arg(long)]
        commit: String,
        /// Who landed it, `Name <email>` (default: you)
        #[arg(long)]
        by: Option<String>,
    },
    /// Revisions of a task: the heads it was marked ready at (by `finish` / `ready`)
    Revisions {
        name: Option<String>,
    },
    /// What changed between two revisions (default: the last reviewed head, else the previous revision → the
    /// current head), without what came in from main in between
    Interdiff {
        name: Option<String>,
        /// Revision number, `reviewed`, `head` or a commit
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        stat: bool,
    },
    /// Wait until something happens to a branch (default: merged, closed or a review), then print it; exit 3 on
    /// timeout. Polls the remote with `git ls-remote` and fetches only when something changed
    Wait {
        /// The branch (default: the current one)
        name: Option<String>,
        /// What to wait for, comma-separated: merged, closed, review, ready, pushed, main, all
        #[arg(long = "for", value_name = "EVENTS")]
        events: Vec<String>,
        /// Give up after SECS (exit 3, `timeout`)
        #[arg(long, value_name = "SECS")]
        timeout: Option<u64>,
        /// Seconds between polls
        #[arg(long, value_name = "SECS", default_value_t = 5)]
        interval: u64,
        /// Compare with this state (the `state` an earlier wait printed), not with what this clone saw before
        #[arg(long, value_name = "STATE")]
        from: Option<String>,
    },
    /// Print the trailers a landing commit of the branch should carry
    Trailers {
        name: String,
        /// Add Spruce-Merged-By (`Name <email>`)
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Subcommand)]
enum PrCmd {
    /// Make PR N a task (`pr-N`): its head is fetched, adopted and published, its discussion synced
    Adopt {
        number: u64,
        /// The remote the PR is in (default: the task remote, origin)
        #[arg(long)]
        remote: Option<String>,
        /// Task name (default: pr-N)
        #[arg(long)]
        name: Option<String>,
    },
    /// Push the task (to origin, or to your fork when you cannot push there) and open a PR for it; title and body
    /// default to the task description. Only code is pushed, never the journal
    Open {
        /// The task (default: the current branch)
        task: Option<String>,
        /// The remote of the repository the PR goes to (default: origin)
        #[arg(long)]
        remote: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long, conflicts_with = "body")]
        body_file: Option<PathBuf>,
        #[arg(long)]
        draft: bool,
        /// The branch to merge into (default: main)
        #[arg(long)]
        base: Option<String>,
    },
    /// Keep the PR's discussion in the task's records (pr.toml): body, comments, reviews, line comments, events,
    /// CI checks, attachments; only what is new
    Sync {
        /// The task (default: the current branch)
        task: Option<String>,
    },
    /// The PR's discussion in order, attachments listed
    Show {
        /// A task, or a commit landed by one (default: the current branch)
        target: Option<String>,
        /// Write the kept attachments into DIR
        #[arg(long, value_name = "DIR")]
        files: Option<PathBuf>,
    },
    /// Comment on the PR, or with --to reply to a comment (in its thread for a line comment); then sync
    Reply {
        /// The task (default: the current branch)
        task: Option<String>,
        /// GitHub id of the comment answered (`spruce pr show` lists them)
        #[arg(long, value_name = "COMMENT_ID")]
        to: Option<u64>,
        #[arg(long, required_unless_present = "body_file")]
        body: Option<String>,
        #[arg(long, conflicts_with = "body")]
        body_file: Option<PathBuf>,
    },
    /// Keep the discussion of a PR (number or URL) for a commit landed before or outside `spruce pr`
    Attach { commit: String, pr: String },
    /// Open tasks with a PR and its state as last synced
    List,
}

#[derive(Subcommand)]
enum ConflictCmd {
    Status,
    /// Each conflict with where both sides come from: the declaration, and per side the task, its description and
    /// the prompt of the step that wrote the lines
    Explain {
        paths: Vec<String>,
    },
    Take {
        path: String,
        #[arg(long)]
        ours: bool,
        #[arg(long)]
        theirs: bool,
    },
}

#[derive(Subcommand)]
enum JournalCmd {
    /// Steps of a session (default: latest session of this branch)
    List {
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        #[arg(short)]
        n: Option<usize>,
    },
    /// The places journals are kept (`journal.mode`): which one takes new sessions, what is not sent yet
    Sources,
    Sessions {
        /// Only the sessions of this source: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
    },
    Show {
        step: u64,
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
    },
    Diff {
        step: u64,
        #[arg(long)]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        #[arg(long)]
        stat: bool,
    },
    /// Re-import from the agent's session history (Claude Code, Codex, Antigravity, Pi) the steps the journal lacks;
    /// recount token usage
    Resync {
        #[arg(long, conflicts_with = "all")]
        session: Option<String>,
        /// Where the session is: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, conflicts_with = "all", value_name = "ID")]
        journal_source: Option<String>,
        /// Every session whose transcript is known here
        #[arg(long, conflicts_with = "transcript")]
        all: bool,
        #[arg(long)]
        transcript: Option<PathBuf>,
    },
    /// Remove journals of finished work: every branch merged or closed, idle longer than --older-than. What `usage` and
    /// `why` need of them stays
    Prune {
        /// Since the last event, or the end of the last task when that was later: 30d, 12h, 2w (default 30d)
        #[arg(long)]
        older_than: Option<String>,
        /// Only say what would go and why
        #[arg(long)]
        dry_run: bool,
        /// By the limits in the configuration (journal.prune_after and the ones after it), as spruce does in the
        /// background at most once an hour
        #[arg(long, conflicts_with_all = ["older_than", "remote", "journal_source"])]
        auto: bool,
        /// Also delete them on the remote (one atomic push): the project's, or with journal.mode = "remote" the
        /// journal repository
        #[arg(long)]
        remote: bool,
        /// The journal source to prune (default: the active one; `spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
        /// Take this for the present time: RFC 3339 or unix seconds
        #[arg(long, hide = true, value_name = "TIME")]
        now: Option<String>,
    },
    /// Write sessions as one stream to stdout, for `spruce journal import` in another clone. What was sent goes to
    /// stderr (as JSON with --json)
    Export {
        /// A session (ID, a beginning of it, or SOURCE:ID); may be given again
        #[arg(long, value_name = "ID", num_args = 1.., required_unless_present = "prefix")]
        session: Vec<String>,
        /// Every session whose id begins so
        #[arg(long, value_name = "TEXT")]
        prefix: Option<String>,
        /// What the receiver has (the output of its `spruce journal have`): a file, or `-` for stdin. Only what it
        /// lacks is sent
        #[arg(long, value_name = "FILE")]
        have: Option<PathBuf>,
        /// Where the sessions are: normal, local or remote-<hash> (`spruce journal sources`)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
    },
    /// Write what this clone has of these sessions to stdout, for `spruce journal export --have` in another clone. The
    /// list has the ids of all contents in the store, not of these sessions only
    Have {
        /// A session as the other clone names it; may be given again
        #[arg(long, value_name = "ID", num_args = 1.., required_unless_present = "prefix")]
        session: Vec<String>,
        /// Every session whose id begins so
        #[arg(long, value_name = "TEXT")]
        prefix: Option<String>,
        /// The source `import` will store in, when it gets --journal-source
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
    },
    /// Store the sessions of a stream of `spruce journal export` from stdin. Nothing is pushed
    Import {
        /// Store them all in this source: normal, local or remote-<hash> (default: the one each comes from)
        #[arg(long, value_name = "ID")]
        journal_source: Option<String>,
    },
    /// Number of sessions and events, the size of journal objects, and the trajectory metrics of agent Runs
    Stats {
        /// Length of each of the two compared periods, in days
        #[arg(long, default_value_t = 7)]
        days: u32,
        /// The end of the current period (RFC 3339; default: now)
        #[arg(long)]
        now: Option<String>,
    },
    /// Record an event (for agents and programs without built-in hooks). With STEP (a JSON file, or `-` for stdin)
    /// the step is `{session, kind, summary, agent, data, worktree, exclude, branch, time, keep}`
    Record {
        /// A step as JSON: a file, or `-` for stdin
        step: Option<PathBuf>,
        #[arg(long = "type", required_unless_present = "step")]
        kind: Option<String>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long, default_value = "manual")]
        agent: String,
        #[arg(long, default_value = "")]
        summary: String,
        /// JSON payload, or "-" for stdin
        #[arg(long)]
        data: Option<String>,
        #[arg(long)]
        no_snapshot: bool,
        /// Keep the session: `journal prune` never deletes it (later steps carry the mark too)
        #[arg(long)]
        keep: bool,
    },
}

#[derive(Subcommand)]
enum WorktreeCmd {
    /// Worktrees with their branch, status and uncommitted changes
    List,
    /// Start a branch in a new worktree (same as `spruce start --worktree`)
    Add {
        summary: Vec<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Check out only these directories (default: the sparse paths of this worktree)
        #[arg(long = "path", value_name = "DIR", conflicts_with = "full")]
        paths: Vec<String>,
        /// Check out every file, even when this worktree is sparse
        #[arg(long)]
        full: bool,
    },
    /// Remove a worktree (the branch is kept); refuses with uncommitted or unpushed work unless --force
    Remove {
        /// Branch name or path; default: the current worktree
        target: Option<String>,
        #[arg(long)]
        force: bool,
        /// Refuse when a file in it (outside target, node_modules and worktree.copy) changed after TIME (RFC 3339
        /// or unix seconds); holds with --force too
        #[arg(long, value_name = "TIME")]
        if_touched: Option<String>,
        /// Refuse when its HEAD is not SHA; holds with --force too
        #[arg(long, value_name = "SHA")]
        if_head: Option<String>,
    },
    /// Make a worktree ready to build and test again (its language's rule: uv sync, node_modules, bundle install,
    /// target/ ...)
    Prepare {
        /// Default: the current worktree
        path: Option<PathBuf>,
        /// Rule to apply instead of the configured or detected ones: uv, pip, node, bundler, go, cargo (repeatable)
        #[arg(long)]
        rule: Vec<String>,
    },
    /// Remove clean worktrees spruce made for merged or closed tasks; --dry-run also says why the others stay
    Prune {
        #[arg(long)]
        dry_run: bool,
        /// The background prune: only tasks that ended worktree.prune_after ago, no fetch
        #[arg(long, hide = true)]
        auto: bool,
        /// Unix seconds to take for now (tests)
        #[arg(long, hide = true)]
        now: Option<i64>,
    },
}

#[derive(Subcommand)]
enum SparseCmd {
    /// The directories checked out (cone mode; top-level files are always there)
    List,
    /// Check out only these directories; refused (exit 4) when uncommitted changes would be left outside them
    Set {
        #[arg(required = true, value_name = "DIR")]
        paths: Vec<String>,
    },
    /// Check out these directories too
    Add {
        #[arg(required = true, value_name = "DIR")]
        paths: Vec<String>,
    },
    /// Check out every file again
    Disable,
}

#[derive(Subcommand)]
enum MergeDriverCmd {
    /// Run by git as `merge-driver lock %O %A %B %P`: merge lock file P (the result goes to A); exit 1 on a conflict
    Lock { base: PathBuf, ours: PathBuf, theirs: PathBuf, path: String },
    /// Run by git as `merge-driver code %O %A %B %P`: merge source file P by declarations where a line merge
    /// conflicts (the result goes to A); exit 1 on a conflict
    Code { base: PathBuf, ours: PathBuf, theirs: PathBuf, path: String },
    /// Point this repository's git config at the drivers and add .gitattributes lines for every known lock file
    /// and source file
    Install {
        /// Only the git config (when .gitattributes already has the lines)
        #[arg(long)]
        no_attributes: bool,
    },
}

#[derive(Subcommand)]
enum ServeCmd {
    /// Stop the viewer running for this repository
    Stop,
    /// Show whether a viewer is running for this repository
    Status,
    /// Access from a phone: the pages of the selected repositories, through a blindrelay service that cannot read them.
    /// Off until you turn it on; it opens no port. Without a subcommand: `status`
    Relay {
        #[command(subcommand)]
        cmd: Option<RelayCmd>,
    },
}

#[derive(Subcommand)]
enum RelayCmd {
    /// Whether access is on, the connection to the service, and the selected repositories
    Status,
    /// Turn access on. The service is `[relay] service` in your personal settings (~/.config/spruce/config.toml); the
    /// settings of a repository have no say
    Enable,
    /// Turn access off: close the connection and take back the codes that wait. Paired devices are kept, revoked ones
    /// stay revoked
    Disable,
    /// Let paired devices open repositories. A device sees one only while its viewer (`spruce serve`) runs, and nobody
    /// acts in one that was started with --read-only
    Add {
        /// Default: this repository
        paths: Vec<PathBuf>,
    },
    /// Close repositories to all devices; old links to them stop working
    Remove {
        /// A path, or the id that `status` shows. Default: this repository
        #[arg(value_name = "PATH|ID")]
        which: Vec<String>,
    },
    /// Make a code for one device, as text and as a QR code. It works once, for 10 minutes, and is shown only here
    Pair {
        /// What the device may do: `read` pages, or also `act` as you do: comment, approve, merge, close
        #[arg(long, default_value = "read", value_parser = ["read", "act"])]
        allow: String,
        /// Draw the QR code even when the output is not a terminal
        #[arg(long)]
        qr: bool,
    },
    /// The paired devices and what each may do
    Devices,
    /// Take the access of one device away; its open pages stop working at once
    Revoke {
        /// The id that `devices` shows
        id: String,
    },
}

#[derive(Subcommand)]
enum AgentCmd {
    /// Install journal hooks and the skill for an agent (claude, codex, antigravity, pi, cursor, gemini)
    Install {
        agent: String,
        /// Write .claude/settings.local.json instead of settings.json (claude only)
        #[arg(long, conflicts_with = "global")]
        local: bool,
        /// Install into the user's config (~/.claude or $CLAUDE_CONFIG_DIR, $CODEX_HOME or ~/.codex, ~/.gemini/config
        /// for antigravity, $PI_CODING_AGENT_DIR or ~/.pi/agent, ~/.cursor, ~/.gemini); acts only in spruce repos
        #[arg(long)]
        global: bool,
        /// Call this binary by absolute path from hooks
        #[arg(long)]
        absolute: bool,
    },
    /// Remove spruce hooks and the skill
    Uninstall {
        agent: String,
        #[arg(long, conflicts_with = "global")]
        local: bool,
        #[arg(long)]
        global: bool,
    },
    /// Start a branch in a new worktree and launch the agent there with the task. It stops at `spruce finish`, or lands
    /// its verified work itself where main allows it (`spruce status`, `landing`)
    Run {
        task: Vec<String>,
        #[arg(long)]
        name: Option<String>,
        /// Only create the worktree; print its path
        #[arg(long)]
        no_launch: bool,
        /// Run the agent headless in the background ([agent].headless), output to `<worktree git dir>/spruce/agent.log`
        #[arg(long)]
        detach: bool,
        /// The prompt for the agent (the task words name the branch)
        #[arg(long)]
        prompt_file: Option<PathBuf>,
        /// The worktree checks out only these directories (default: the sparse paths of this worktree)
        #[arg(long = "path", value_name = "DIR", conflicts_with = "full")]
        paths: Vec<String>,
        /// The worktree checks out every file, even when this one is sparse
        #[arg(long)]
        full: bool,
        /// Extra arguments for the agent command
        #[arg(last = true)]
        extra: Vec<String>,
    },
    /// Hook entry point (reads the agent's hook JSON on stdin; claude, codex, antigravity, pi, cursor, gemini)
    Hook { agent: String },
    /// Import the agent transcript into the journal and push it (run by hooks)
    #[command(hide = true)]
    Flush {
        #[arg(long)]
        session: String,
        #[arg(long)]
        transcript: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        delay: u64,
    },
}

fn run(cmd: Cmd) -> Result<Out> {
    match cmd {
        Cmd::Init { path, remote, create_remote, local_main, no_lock_driver } => {
            let dir = path.map(|p| cwd().join(p)).unwrap_or_else(cwd);
            let config = format!("{}\n{}", spruce_vcs_core::config::DEFAULT_CONFIG.trim_end(), run::CONFIG_SECTION);
            let mut o = options();
            if local_main {
                o.main = Some(spruce_vcs_core::Main::Local("main".into()));
            }
            let mut out = setup::init(dir.clone(), remote, create_remote.map(|p| cwd().join(p)), &config, o)?;
            if !no_lock_driver {
                let repo = open_at(&dir)?;
                lock_driver_config(&repo.git_dir)?;
                // a new repository got the .gitattributes lines in its first commit; an existing one gets them now
                let added = lockmerge::write_attributes(&repo.root)?;
                out.data["lock_driver"] = serde_json::json!({ "configured": true, "attributes_added": added });
                if !added.is_empty() {
                    out = out.next("spruce start \"Merge lock files with spruce\" && spruce commit  # .gitattributes");
                }
            }
            Ok(out)
        }
        Cmd::Clone { url, dest, paths } => {
            let dest = cwd().join(dest.unwrap_or_else(|| setup::clone_dir_name(&url)));
            let mut out = setup::clone_paths(url, dest.clone(), &paths, options())?;
            let repo = open_at(&dest)?;
            if lockmerge::wanted(&repo.root) {
                lock_driver_config(&repo.git_dir)?;
                out.data["lock_driver"] = serde_json::json!({ "configured": true });
            }
            Ok(out)
        }
        Cmd::MergeDriver { cmd: MergeDriverCmd::Install { .. } } if git_dir_here(true).is_some() => {
            // a bare repository (programs merging with `git merge-tree`): git config only, no work tree for
            // .gitattributes
            let git_dir = git_dir_here(true).unwrap_or_default();
            lock_driver_config(&git_dir)?;
            let human = "bare repository: lock-file and structural merge drivers configured in git config; no \
                         .gitattributes written (there is no work tree)\ngive git the attributes from a tree: `git \
                         -c attr.tree=<tree> merge-tree --write-tree A B` (or `git --attr-source=<tree> merge-tree \
                         ...`)";
            Ok(Out::new(
                human.to_string(),
                serde_json::json!({ "configured": true, "attributes_added": [], "bare": true }),
            ))
        }
        Cmd::MergeDriver { cmd: MergeDriverCmd::Install { no_attributes } } => {
            let repo = open_repo()?;
            lock_driver_config(&repo.git_dir)?;
            let added = if no_attributes { vec![] } else { lockmerge::write_attributes(&repo.root)? };
            let human = if added.is_empty() {
                "lock-file and structural merge drivers configured".to_string()
            } else {
                format!(
                    "lock-file and structural merge drivers configured; .gitattributes gained:\n  {}\ncommit it",
                    added.join("\n  ")
                )
            };
            Ok(Out::new(human, serde_json::json!({ "configured": true, "attributes_added": added, "bare": false })))
        }
        Cmd::Completions { shell } => Ok(completions(shell)),
        Cmd::Safe { cmd } => safe::cmd(open_repo(), &cmd),
        Cmd::Ls { remote, recursive, rev, path } => {
            let (rev, path) = match (rev, path) {
                (Some(spec), None) if spec.contains(':') => {
                    let (r, p) = remote_read::split_spec(&spec);
                    (r.map(String::from), p.to_string())
                }
                (rev, path) => (rev, path.unwrap_or_default()),
            };
            with_source(remote, |src| remote_read::ls_cmd(src, rev.as_deref(), &path, recursive))
        }
        Cmd::Cat { remote, spec } => {
            let (rev, path) = remote_read::split_spec(&spec);
            with_source(remote, |src| remote_read::cat_cmd(src, rev, path))
        }
        Cmd::Agent { cmd: AgentCmd::Install { agent, local, global, absolute } } => {
            agent::install(agent, local, global, absolute)
        }
        Cmd::Agent { cmd: AgentCmd::Uninstall { agent, local, global } } => agent::uninstall(agent, local, global),
        Cmd::Serve { cmd: Some(ServeCmd::Relay { cmd }), .. } => relay(cmd.unwrap_or(RelayCmd::Status)),
        cmd => run_in(&open_repo()?, cmd),
    }
}

/// It is about this user and not about one repository: only `add` and `remove` without a path look for one.
fn relay(cmd: RelayCmd) -> Result<Out> {
    use spruce_vcs_web::relay::{self, Allow, Qr};
    match cmd {
        RelayCmd::Status => relay::status(),
        RelayCmd::Enable => relay::enable(),
        RelayCmd::Disable => relay::disable(),
        RelayCmd::Add { paths } if paths.is_empty() => relay::add(&[open_repo()?]),
        RelayCmd::Add { paths } => {
            relay::add(&paths.iter().map(|p| open_at(&cwd().join(p))).collect::<Result<Vec<_>>>()?)
        }
        RelayCmd::Remove { which } if which.is_empty() => {
            relay::remove(&[relay::place(&open_repo()?).to_string_lossy().into_owned()])
        }
        RelayCmd::Remove { which } => relay::remove(&which),
        RelayCmd::Pair { allow, qr } => {
            let when = *COLOR.get().unwrap_or(&color::When::Auto);
            let json = JSON.load(std::sync::atomic::Ordering::Relaxed);
            let terminal = std::io::IsTerminal::is_terminal(&std::io::stdout());
            let qr = match (qr || terminal) && !json {
                false => Qr::No,
                true if color::stdout(when) => Qr::Coloured,
                true => Qr::Plain,
            };
            relay::pair(Allow::parse(&allow).unwrap_or_default(), qr)
        }
        RelayCmd::Devices => relay::devices(),
        RelayCmd::Revoke { id } => relay::revoke(&id),
    }
}

/// Where `--remote` reads are cached: `$SPRUCE_CACHE_DIR`, else `$XDG_CACHE_HOME/spruce`, else
/// `~/Library/Caches/spruce` on macOS and `~/.cache/spruce` elsewhere; then `remote/`.
fn remote_cache_root() -> PathBuf {
    cache_root().join("remote")
}

/// The folder for what spruce keeps of this user and can do without.
fn cache_root() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = || var("HOME").unwrap_or_else(std::env::temp_dir);
    var("SPRUCE_CACHE_DIR").or_else(|| var("XDG_CACHE_HOME").map(|d| d.join("spruce"))).unwrap_or_else(|| {
        if cfg!(target_os = "macos") { home().join("Library/Caches/spruce") } else { home().join(".cache/spruce") }
    })
}

/// What `ls` and `cat` read: with `--remote`, its cache (a repository here is only asked for the remote's URL);
/// else this repository.
fn with_source<T>(remote: Option<String>, f: impl FnOnce(&remote_read::Source) -> Result<T>) -> Result<T> {
    match remote {
        Some(arg) => {
            let repo = open_repo().ok();
            let url = remote_read::remote_url(repo.as_ref(), &arg, &cwd());
            let env = repo.map(|r| r.opts.git_env.clone()).unwrap_or_default();
            f(&remote_read::Source::Remote(remote_read::Remote::open(&remote_cache_root(), &url, env)?))
        }
        None => f(&remote_read::Source::Repo(&open_repo()?)),
    }
}

/// `spruce cat` without `--json`: the file's bytes on stdout, as they are.
fn cat_raw(remote: Option<String>, spec: &str) -> Result<()> {
    use std::io::Write;
    let (rev, path) = remote_read::split_spec(spec);
    let file = with_source(remote, |src| src.cat(rev, path))?;
    let mut out = std::io::stdout().lock();
    match out.write_all(&file.data).and_then(|_| out.flush()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

/// git config for the lock-file and structural merge drivers in `git_dir`, running this spruce binary.
fn lock_driver_config(git_dir: &Path) -> Result<()> {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("spruce"));
    lockmerge::configure_git_dir(git_dir, &exe)
}

/// The git dir git finds from here (`GIT_DIR` or the current directory), bare or not, without opening a work tree;
/// with `bare_only`, only when the repository is bare.
/// The work tree and the common git dir of the repository here, from one `git rev-parse`; `None` in a bare
/// repository or outside any.
fn work_tree_here() -> Option<(PathBuf, PathBuf)> {
    // in a bare repository `--show-toplevel` fails after the first two lines are out
    let out = std::process::Command::new(spruce_vcs_core::git::program())
        .args(["rev-parse", "--is-bare-repository", "--path-format=absolute", "--git-common-dir", "--show-toplevel"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines();
    if lines.next()? != "false" {
        return None;
    }
    let common = lines.next().filter(|d| !d.is_empty())?;
    let top = lines.next().filter(|d| !d.is_empty())?;
    out.status.success().then(|| (PathBuf::from(top), PathBuf::from(common)))
}

fn git_dir_here(bare_only: bool) -> Option<PathBuf> {
    let out = std::process::Command::new(spruce_vcs_core::git::program())
        .args(["rev-parse", "--is-bare-repository", "--absolute-git-dir"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines();
    let bare = lines.next()? == "true";
    let dir = lines.next().filter(|d| !d.is_empty())?;
    (bare || !bare_only).then(|| PathBuf::from(dir))
}

/// The name a command is recorded under in the operation log; `None`: it moves no refs (or records itself).
fn op_name(cmd: &Cmd) -> Option<&'static str> {
    Some(match cmd {
        Cmd::Start { .. } => "start",
        Cmd::Revert { .. } => "revert",
        Cmd::Worktree { cmd: Some(WorktreeCmd::Add { .. }) } => "start",
        Cmd::Worktree { cmd: Some(WorktreeCmd::Remove { .. }) } => "worktree remove",
        // the background prune records its own changes only (`worktree_gc::prune`)
        Cmd::Worktree { cmd: Some(WorktreeCmd::Prune { dry_run: false, auto: false, .. }) } => "worktree prune",
        Cmd::Commit { .. } => "commit",
        Cmd::Desc { text, file, .. } if !text.is_empty() || file.is_some() => "desc",
        Cmd::Push { dry_run: false, .. } => "push",
        Cmd::Pull { .. } => "pull",
        Cmd::Resolve { .. } => "resolve",
        Cmd::Split { .. } => "split",
        Cmd::Lock { .. } => "lock",
        Cmd::Unlock { .. } => "unlock",
        Cmd::Ready { .. } => "ready",
        Cmd::Finish { dry_run: false, .. } => "finish",
        Cmd::Merge { dry_run: false, .. } => "merge",
        Cmd::Review { comment, request_changes, approve, resolve, reopen, .. }
            if comment.is_some() || *request_changes || *approve || resolve.is_some() || reopen.is_some() =>
        {
            "review"
        }
        Cmd::Close { .. } => "close",
        Cmd::Branch { cmd: Some(BranchCmd::Reopen { .. }) } => "reopen",
        Cmd::Branch { cmd: Some(BranchCmd::Adopt { .. }) } => "adopt",
        Cmd::Branch { cmd: Some(BranchCmd::Merged { .. }) } => "merged",
        Cmd::Switch { .. } => "switch",
        Cmd::Mark { cmd: Some(MarkCmd::Create { .. }) } => "mark create",
        Cmd::Mark { cmd: Some(MarkCmd::Move { .. }) } => "mark move",
        Cmd::Mark { cmd: Some(MarkCmd::Rollback { .. }) } => "mark rollback",
        Cmd::Mark { cmd: Some(MarkCmd::Pause { .. }) } => "mark pause",
        Cmd::Mark { cmd: Some(MarkCmd::Resume { .. }) } => "mark resume",
        Cmd::Mark { cmd: Some(MarkCmd::Log { .. }) } => "mark log",
        Cmd::Mark { cmd: Some(MarkCmd::Delete { .. }) } => "mark delete",
        Cmd::Agent { cmd: AgentCmd::Run { .. } } => "start",
        _ => return None,
    })
}

/// A person or an agent reads what the command says: it is not run by a program for itself, and it is not about the
/// installation (see [`doctor::remind`]).
fn tells_people(cmd: &Cmd) -> bool {
    !matches!(
        cmd,
        Cmd::MergeDriver { .. }
            | Cmd::Completions { .. }
            | Cmd::Doctor { .. }
            | Cmd::Agent { cmd: AgentCmd::Hook { .. } | AgentCmd::Flush { .. } }
            | Cmd::Agent { cmd: AgentCmd::Install { .. } | AgentCmd::Uninstall { .. } }
            | Cmd::Worktree { cmd: Some(WorktreeCmd::Prune { auto: true, .. }) }
            | Cmd::Journal {
                cmd: Some(
                    JournalCmd::Export { .. }
                        | JournalCmd::Have { .. }
                        | JournalCmd::Import { .. }
                        | JournalCmd::Record { .. }
                ),
                ..
            }
    )
}

/// The command shows what a push would send: the steps that wait are not written by it, or the push would send more.
fn previews(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Push { dry_run: true, .. } | Cmd::Finish { dry_run: true, .. } | Cmd::Merge { dry_run: true, .. }
    )
}

/// The command prints what files hold, as asked: everything else is masked while safe mode is on.
fn prints_contents(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Cat { .. }
            | Cmd::Diff { .. }
            | Cmd::Completions { .. }
            | Cmd::Branch { cmd: Some(BranchCmd::Interdiff { .. }) }
            | Cmd::Journal { cmd: Some(JournalCmd::Diff { .. }), .. }
            // (its code is a secret on purpose)
            | Cmd::Serve { cmd: Some(ServeCmd::Relay { cmd: Some(RelayCmd::Pair { .. }) }), .. }
    )
}

fn run_in(repo: &Repo, cmd: Cmd) -> Result<Out> {
    // these look for finished worktrees and journals to remove, in the background (d-0017)
    let prune = matches!(cmd, Cmd::Status | Cmd::Start { .. } | Cmd::Commit { .. });
    let mut out = match op_name(&cmd) {
        Some(name) => {
            let args: Vec<String> = std::env::args().skip(1).collect();
            repo.op(name, &args, || run_cmd(repo, cmd))
        }
        None => run_cmd(repo, cmd),
    };
    if prune {
        autoprune::kick(repo);
    }
    for w in repo.take_journal_warnings() {
        safe::say(&format!("warning: {w}"));
    }
    // who can read what this command sent, when others can
    for line in repo.take_publication_notices() {
        safe::say(&line);
    }
    if let (Ok(out), Some(p)) = (&mut out, repo.last_publication())
        && let Some(data) = out.data.as_object_mut()
    {
        data.entry("publication").or_insert(p);
    }
    out
}

/// A command succeeded: the journal steps that wait are written now, whatever the command was. This never fails it, and
/// nothing is sent anywhere.
fn write_waiting() {
    if !spruce_vcs_core::journal_spool::anything_waits(&cwd()) {
        return;
    }
    let Ok(repo) = open_repo() else { return };
    repo.journal_replay();
    for w in repo.take_journal_warnings() {
        safe::say(&format!("warning: {w}"));
    }
}

/// `journal export` and `journal have`: the stream on stdout, what was sent on stderr.
fn journal_stream_out(cmd: JournalCmd, json: bool) -> Result<()> {
    use std::io::IsTerminal;
    let repo = open_repo()?;
    let mut to = std::io::stdout().lock();
    match cmd {
        JournalCmd::Export { session, prefix, have, journal_source } => {
            if to.is_terminal() {
                let why = "the stream is not for a terminal: send it to a file or to `spruce journal import`";
                return Err(spruce_vcs_core::Error::new(spruce_vcs_core::error::USAGE, "terminal", why));
            }
            let have = match have {
                Some(f) if f == Path::new("-") => Some(journal_stream::Have::read(&mut std::io::stdin().lock())?),
                Some(f) => {
                    let file = std::fs::File::open(&f).map_err(|e| {
                        let why = format!("cannot read {}: {e}", f.display());
                        spruce_vcs_core::Error::new(spruce_vcs_core::error::USAGE, "journal_have", why)
                    })?;
                    Some(journal_stream::Have::read(&mut { file })?)
                }
                None => None,
            };
            let mut what = journal_stream::Select::default();
            (what.sessions, what.prefix, what.source) = (session, prefix, journal_source);
            let sent = repo.journal_export(&what, have.as_ref(), &mut to)?;
            if json {
                eprintln!("{}", spruce_vcs_core::output::ok_json(&Out::new("", serde_json::to_value(&sent)?)));
            } else {
                safe::say(&sent.human());
            }
            Ok(())
        }
        JournalCmd::Have { session, prefix, journal_source } => {
            let mut what = journal_stream::Select::default();
            (what.sessions, what.prefix) = (session, prefix);
            repo.journal_have(&what, journal_source.as_deref(), &mut to)
        }
        _ => unreachable!("only these two"),
    }
}

/// `--journal-source ID` with `--session S`: the session as `ID:S` (`ID:` without one: the newest there).
fn of_source(source: Option<String>, session: Option<String>) -> Option<String> {
    journal_store::qualify(source.as_deref(), session.as_deref())
}

fn run_cmd(repo: &Repo, cmd: Cmd) -> Result<Out> {
    let abs = |p: Option<PathBuf>| p.map(|p| cwd().join(p));
    match cmd {
        Cmd::Init { .. }
        | Cmd::Clone { .. }
        | Cmd::Completions { .. }
        | Cmd::Safe { .. }
        | Cmd::MergeDriver { .. }
        | Cmd::Ls { .. }
        | Cmd::Cat { .. } => {
            unreachable!("handled in run")
        }
        Cmd::Run { .. } | Cmd::Doctor { .. } => {
            unreachable!("handled in main")
        }
        Cmd::Start { summary, name, on, from_step, session, journal_source, worktree, dir, paths, full } => {
            let session = of_source(journal_source, session);
            let origin = match (on, from_step) {
                (Some(p), _) => branch::Origin::On(p),
                (None, Some(step)) => branch::Origin::Step { session, step },
                (None, None) => branch::Origin::Main,
            };
            let place = if worktree { branch::Place::Worktree(abs(dir)) } else { branch::Place::Here };
            branch::start_with(repo, &summary.join(" "), name, place, origin, sparse::Checkout::from_args(paths, full))
        }
        Cmd::Revert { target, name } => revert::revert(repo, target, name),
        Cmd::Why { target, line, rev } => why::cmd(repo, target, line, rev),
        Cmd::Explain { path } => spruce_vcs_core::ops::paths::explain(repo, &path),
        Cmd::Worktree { cmd } => match cmd.unwrap_or(WorktreeCmd::List) {
            WorktreeCmd::List => worktree::list(repo),
            WorktreeCmd::Add { summary, name, dir, paths, full } => branch::start_with(
                repo,
                &summary.join(" "),
                name,
                branch::Place::Worktree(abs(dir)),
                branch::Origin::Main,
                sparse::Checkout::from_args(paths, full),
            ),
            WorktreeCmd::Remove { target, force, if_touched, if_head } => {
                worktree_gc::remove(repo, target, force, worktree_gc::RemoveIf { touched: if_touched, head: if_head })
            }
            WorktreeCmd::Prune { dry_run, auto, now } => {
                worktree_gc::prune(repo, worktree_gc::PruneOpts { dry_run, auto, now })
            }
            WorktreeCmd::Prepare { path, rule } => worktree::prepare_cmd(repo, abs(path), rule),
        },
        Cmd::Commit { paths, push, no_verify } => work::commit(repo, paths, push, no_verify),
        Cmd::Desc { text, file, append } => branch::desc(repo, text, text_arg(file)?, append),
        Cmd::Push { force, dry_run: true } => work::push_preview(repo, force),
        Cmd::Push { force, .. } => work::push(repo, force),
        Cmd::Pull { cont, abort } => work::pull(repo, cont, abort),
        Cmd::Status => work::status(repo),
        Cmd::Diff { branch, stat, args } => work::diff(repo, branch, stat, args),
        Cmd::Ready { off } => branch::ready(repo, off),
        Cmd::Finish { desc, desc_file, dry_run } => {
            let desc = desc.or(text_arg(desc_file)?);
            if dry_run { branch::finish_preview(repo, desc) } else { branch::finish(repo, desc) }
        }
        Cmd::Merge { branch, stack: true, override_reason, agent, .. } => {
            let name = match branch {
                Some(b) => b,
                None => repo.require_branch()?,
            };
            merge::merge_stack_completing(repo, name, override_reason, agent.as_deref(), Some(&Gh::from_env()))
        }
        Cmd::Merge { branch, dry_run, offline, override_reason, agent, head, .. } => {
            let name = match branch {
                Some(b) => b,
                None => repo.require_branch()?,
            };
            let gh = Some(Gh::from_env());
            let opts = merge::MergeOpts { dry_run, offline, override_reason, head, gh, ..Default::default() };
            merge::merge_as(repo, name, &opts, agent.as_deref())
        }
        Cmd::Pr { cmd } => pr_cmd(repo, cmd),
        Cmd::Review {
            branch,
            comment,
            request_changes,
            approve,
            at,
            side,
            request_fix,
            reply,
            resolve,
            reopen,
            thread,
        } => {
            let side = spruce_vcs_core::Side::parse(&side).unwrap_or_default();
            let on = review::OnLines { at, side, request_fix, reply, resolve, reopen, thread };
            let lines = [&on.at, &on.reply, &on.resolve, &on.reopen, &on.thread].iter().any(|o| o.is_some());
            match lines {
                true => review::on_lines(repo, branch, comment, on),
                false => review::review(repo, branch, comment, request_changes, approve),
            }
        }
        Cmd::Check { cmd } => {
            let CheckCmd::Record { name, outcome, task, commit, completed_at, link, output, output_file } = cmd;
            let outcome = if outcome == "success" { Outcome::Success } else { Outcome::Failure };
            let output = output.or(output_file.map(|f| output_arg(&f)).transpose()?);
            let new = NewCheck { task, commit, completed_at, link, output, ..NewCheck::new(name, outcome) };
            let done = repo.record_check(&new)?;
            Ok(Out::new(done.human(), serde_json::json!({ "check": done.json() })))
        }
        Cmd::Close { names, reason } => branch::close(repo, names, reason),
        Cmd::Branch { cmd } => match cmd.unwrap_or(BranchCmd::List { all: false, ready: false }) {
            BranchCmd::List { all, ready } => branch::list(repo, all, ready),
            BranchCmd::Show { name } => branch::show(repo, name),
            BranchCmd::Reopen { name } => branch::reopen(repo, name),
            BranchCmd::Adopt { name, base, desc, desc_file, external_id, push, on } => {
                let description = desc.or(text_arg(desc_file)?).unwrap_or_default();
                branch::adopt(repo, spruce_vcs_core::Adopt { name, base, description, external_id, push, parent: on })
            }
            BranchCmd::Merged { name, commit, by } => branch::merged(repo, &name, &commit, by),
            BranchCmd::Revisions { name } => {
                let name = match name {
                    Some(n) => n,
                    None => repo.require_branch()?,
                };
                spruce_vcs_core::revisions::revisions_cmd(repo, name)
            }
            BranchCmd::Interdiff { name, from, to, stat } => {
                let name = match name {
                    Some(n) => n,
                    None => repo.require_branch()?,
                };
                spruce_vcs_core::revisions::interdiff_cmd(repo, name, from, to, stat)
            }
            BranchCmd::Wait { name, events, timeout, interval, from } => {
                use spruce_vcs_core::branch_wait::{Event, wait_cmd};
                let secs = std::time::Duration::from_secs;
                let want = Event::parse_list(&events)?;
                wait_cmd(repo, name, &want, timeout.map(secs), secs(interval.max(1)), from.as_deref())
            }
            BranchCmd::Trailers { name, by } => {
                let mut m = repo.branch(&name)?;
                if let Some(h) = repo.remote_head(&name).or_else(|| repo.local_head(&name)) {
                    m.head = h;
                }
                m.ready_head = None; // the head as it is now is what gets landed
                m.merged_by = by;
                let t = spruce_vcs_core::trailers(&m);
                Ok(Out::new(t.clone(), serde_json::json!({ "branch": name, "trailers": t })))
            }
        },
        Cmd::Switch { name, detach } => branch::switch(repo, name, detach),
        Cmd::Resolve { paths } => work::resolve(repo, paths),
        Cmd::Lock { paths, reason } => spruce_vcs_core::locks::lock_cmd(repo, paths, reason),
        Cmd::Sparse { cmd } => match cmd.unwrap_or(SparseCmd::List) {
            SparseCmd::List => sparse::list_cmd(repo),
            SparseCmd::Set { paths } => sparse::set_cmd(repo, paths, false),
            SparseCmd::Add { paths } => sparse::set_cmd(repo, paths, true),
            SparseCmd::Disable => sparse::disable_cmd(repo),
        },
        Cmd::Unlock { paths, force } => spruce_vcs_core::locks::unlock_cmd(repo, paths, force),
        Cmd::Locks => spruce_vcs_core::locks::list_cmd(repo),
        Cmd::Records { cmd } => match cmd {
            None => records::show_cmd(repo),
            Some(RecordsCmd::Publish { yes, diverged }) => records::publish_cmd(repo, yes, diverged.as_deref()),
            Some(RecordsCmd::Discard { yes }) => records::discard_cmd(repo, yes),
        },
        Cmd::Mark { cmd } => match cmd.unwrap_or(MarkCmd::List) {
            MarkCmd::List => marks::list_cmd(repo),
            MarkCmd::Show { name } => marks::show_cmd(repo, &name),
            MarkCmd::Create { name, at, paths } => marks::create_cmd(repo, &name, at.as_deref(), &paths),
            MarkCmd::Move { name, commit } => marks::move_cmd(repo, &name, commit.as_deref()),
            MarkCmd::Rollback { name, commit, reason } => marks::rollback_cmd(repo, &name, &commit, reason.as_deref()),
            MarkCmd::Pause { name, reason } => marks::pause_cmd(repo, &name, reason.as_deref()),
            MarkCmd::Resume { name } => marks::resume_cmd(repo, &name),
            MarkCmd::Log { name, text } => marks::log_cmd(repo, &name, &text.join(" ")),
            MarkCmd::Delete { name } => marks::delete_cmd(repo, &name),
            MarkCmd::Follow { name, run, check, interval, once } => {
                let o = mark_follow::FollowOpts {
                    name,
                    run,
                    check,
                    interval: std::time::Duration::from_secs(interval.max(1)),
                    once,
                };
                let mut sink = print::FollowSink { json: JSON.load(std::sync::atomic::Ordering::Relaxed) };
                mark_follow::follow_cmd(repo, &o, &mut sink)
            }
            MarkCmd::Watch { name, timeout, interval, from } => {
                let secs = std::time::Duration::from_secs;
                mark_follow::watch_cmd(repo, &name, timeout.map(secs), secs(interval.max(1)), from.as_deref())
            }
        },
        Cmd::Split { branch, paths, name, summary } => {
            spruce_vcs_core::ops::split::split(repo, branch, paths, name, summary.join(" "))
        }
        Cmd::Conflict { cmd } => match cmd {
            ConflictCmd::Status => work::conflict_status(repo),
            ConflictCmd::Explain { paths } => explain::cmd(repo, paths),
            ConflictCmd::Take { path, ours, theirs } => work::conflict_take(repo, path, ours, theirs),
        },
        Cmd::Restore { paths, source, step, session, journal_source } => match step {
            Some(_) if source.is_some() => Err(spruce_vcs_core::Error::new(
                spruce_vcs_core::error::USAGE,
                "usage",
                "give --source or --step, not both",
            )),
            Some(n) => journal::restore_step(repo, n, of_source(journal_source, session), &paths),
            None => work::restore_paths(repo, paths, source),
        },
        Cmd::Undo { step, session, journal_source, dry_run } => {
            undo::undo(repo, step, of_source(journal_source, session), dry_run)
        }
        Cmd::Journal { cmd, session, journal_source, n } => {
            match cmd.unwrap_or(JournalCmd::List { session, journal_source, n }) {
                JournalCmd::List { session, journal_source, n } => {
                    journal::list_cmd(repo, of_source(journal_source, session), n)
                }
                JournalCmd::Sources => journal_store::sources_cmd(repo),
                JournalCmd::Sessions { journal_source } => journal::sessions_of_cmd(repo, journal_source.as_deref()),
                JournalCmd::Show { step, session, journal_source } => {
                    journal::show_cmd(repo, step, of_source(journal_source, session))
                }
                JournalCmd::Diff { step, session, journal_source, stat } => {
                    journal::diff_cmd(repo, step, of_source(journal_source, session), stat)
                }
                JournalCmd::Resync { session, journal_source, transcript, all } => {
                    transcripts::resync_cmd(repo, of_source(journal_source, session), abs(transcript), all)
                }
                JournalCmd::Prune { older_than, dry_run, auto, remote, journal_source, now } => {
                    let now = now.map(|t| worktree_gc::parse_time(&t)).transpose()?.map(|ns| (ns / 1_000_000) as i64);
                    if auto {
                        return journal_gc::auto_cmd(repo, journal_gc::AutoOpts { dry_run, now });
                    }
                    let now = now.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                    journal_prune::prune_source_at(repo, journal_source.as_deref(), older_than, dry_run, remote, now)
                }
                JournalCmd::Export { .. } | JournalCmd::Have { .. } => {
                    unreachable!("handled in main")
                }
                JournalCmd::Import { journal_source } => {
                    let mut opts = journal_stream::ImportOpts::default();
                    opts.source = journal_source;
                    journal_stream::import_cmd(repo, &mut std::io::stdin().lock(), &opts)
                }
                JournalCmd::Stats { days, now } => match now {
                    None => journal_prune::stats_cmd_at(repo, days, chrono::Utc::now().timestamp_millis()),
                    Some(t) => match chrono::DateTime::parse_from_rfc3339(&t) {
                        Ok(t) => journal_prune::stats_cmd_at(repo, days, t.timestamp_millis()),
                        Err(_) => Err(spruce_vcs_core::error::Error::new(
                            spruce_vcs_core::error::USAGE,
                            "bad_time",
                            format!("bad time '{t}' (example: 2026-12-20T10:00:00Z)"),
                        )),
                    },
                },
                JournalCmd::Record { step: Some(f), session, .. } => {
                    let mut step: spruce_vcs_core::Step = serde_json::from_str(&read_text(&f)?)?;
                    if let Some(s) = session.or_else(|| std::env::var("SPRUCE_SESSION").ok()) {
                        step.session = s;
                    }
                    step.worktree = step.worktree.map(|w| cwd().join(w));
                    journal::outcome_out(repo, repo.journal_step(step)?)
                }
                JournalCmd::Record { step: None, kind, session, agent, summary, data, no_snapshot, keep } => {
                    let kind = kind.unwrap_or_default();
                    let session = session.or_else(|| std::env::var("SPRUCE_SESSION").ok());
                    let data = match data.as_deref() {
                        None => serde_json::Value::Null,
                        Some("-") => serde_json::from_str(&read_text(Path::new("-"))?)?,
                        Some(s) => serde_json::from_str(s)?,
                    };
                    let mut r = journal::Rec::new(&kind, &summary, data);
                    r.snapshot = !no_snapshot;
                    r.keep = keep;
                    journal::record_cmd(repo, session, agent, r)
                }
            }
        }
        Cmd::Op { cmd } => match cmd.unwrap_or(OpCmd::Log { n: None }) {
            OpCmd::Log { n } => spruce_vcs_core::oplog::log_cmd(repo, n),
            OpCmd::Show { n } => spruce_vcs_core::oplog::show_cmd(repo, n),
            OpCmd::Undo { n, force } => spruce_vcs_core::oplog::undo_with(repo, n, force, Some(&Gh::from_env())),
        },
        Cmd::Log { n } => spruce_vcs_core::ops::history::log(repo, n),
        Cmd::Verify => spruce_vcs_core::ops::history::verify(repo),
        Cmd::Usage { branch, session, journal_source, since } => {
            usage::cmd(repo, &pricing::of(repo), branch, of_source(journal_source, session), since)
        }
        Cmd::Search { query, kind, branch, session, journal_source, n, deep } => {
            let session = of_source(journal_source, session);
            let color = color::stdout(*COLOR.get().unwrap_or(&color::When::Auto));
            let o = search::Opts { kind: search::Kind::parse(&kind)?, branch, session, deep, limit: n };
            search::cmd(repo, query, o, color)
        }
        Cmd::Serve { cmd: Some(ServeCmd::Stop), .. } => spruce_vcs_web::stop(repo),
        Cmd::Serve { cmd: Some(ServeCmd::Status), .. } => spruce_vcs_web::status(repo),
        Cmd::Serve { cmd: Some(ServeCmd::Relay { .. }), .. } => unreachable!("handled in run"),
        Cmd::Serve { cmd: None, port, bind, open, fetch_interval, read_only, public_read, public_url } => {
            // with --json, the address goes out as soon as the server listens (it then serves until stopped)
            let json = JSON.load(std::sync::atomic::Ordering::Relaxed);
            let ready: Option<spruce_vcs_web::Ready> = json.then(|| {
                Box::new(|v: &serde_json::Value| {
                    use std::io::Write;
                    let mut line = serde_json::json!({ "ok": true });
                    if let (Some(o), Some(extra)) = (line.as_object_mut(), v.as_object()) {
                        o.extend(extra.clone());
                    }
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                }) as spruce_vcs_web::Ready
            });
            if !read_only {
                autoprune::every_while_serving(repo.root.clone());
            }
            spruce_vcs_web::serve(
                repo,
                spruce_vcs_web::ServeOpts {
                    port,
                    bind,
                    open,
                    fetch_interval,
                    pricing: pricing::of,
                    read_only,
                    public_read,
                    public_url,
                    ready,
                },
            )
        }
        Cmd::Agent { cmd } => match cmd {
            AgentCmd::Run { task, name, no_launch, detach, prompt_file, paths, full, extra } => run::agent_run(
                repo,
                task,
                run::RunOpts {
                    name,
                    no_launch,
                    detach,
                    prompt_file: abs(prompt_file),
                    extra,
                    checkout: sparse::Checkout::from_args(paths, full),
                },
            ),
            AgentCmd::Install { .. } | AgentCmd::Uninstall { .. } => unreachable!("handled in run"),
            AgentCmd::Hook { .. } | AgentCmd::Flush { .. } => unreachable!("handled in main"),
        },
    }
}

fn pr_cmd(repo: &Repo, cmd: PrCmd) -> Result<Out> {
    use spruce_vcs_core::pr::cmd as pr;
    let gh = Gh::from_env();
    match cmd {
        PrCmd::Adopt { number, remote, name } => pr::adopt_cmd(repo, &gh, number, remote, name),
        PrCmd::Open { task, remote, title, body, body_file, draft, base } => {
            let body = body.or(text_arg(body_file)?);
            pr::open_cmd(repo, &gh, task, &spruce_vcs_core::pr::OpenPr { remote, title, body, base, draft })
        }
        PrCmd::Sync { task } => pr::sync_cmd(repo, &gh, task),
        PrCmd::Show { target, files } => pr::show_cmd(repo, target, files.map(|f| cwd().join(f)).as_deref()),
        PrCmd::Reply { task, to, body, body_file } => {
            let body = body.or(text_arg(body_file)?).unwrap_or_default();
            pr::reply_cmd(repo, &gh, task, to, &body)
        }
        PrCmd::Attach { commit, pr: n } => pr::attach_cmd(repo, &gh, &commit, &n),
        PrCmd::List => pr::list_cmd(repo),
    }
}

/// A command line clap does not take. It quotes the arguments: masked in safe mode, also when only the config here
/// turns it on.
fn usage_error(e: clap::Error, args: &[std::ffi::OsString]) -> ! {
    let asked = args.iter().any(|a| a == "--safe") || safe::on();
    if !e.use_stderr() || !(asked || open_repo().is_err_and(|e| safe::is_policy(&e)) || safe::on()) {
        e.exit()
    }
    let text = spruce_vcs_core::safe::scrub(&e.render().to_string());
    eprint!("{text}");
    std::process::exit(e.exit_code());
}

fn completions(shell: clap_complete::Shell) -> Out {
    let mut buf = vec![];
    clap_complete::generate(shell, &mut Cli::command(), "spruce", &mut buf);
    let script = String::from_utf8_lossy(&buf).into_owned();
    Out::new(script.clone(), serde_json::json!({ "shell": shell.to_string(), "script": script }))
}

/// `spruce merge-driver lock`: run by git; a note on stderr, the exit code says clean (0) or conflict (1).
/// With a work tree (`git merge`, `spruce merge`/`pull`) it opens the repository, so its inner merge-tree runs there
/// and reads the work tree's .gitattributes as the outer merge did. git may also run it from `git merge-tree` in a
/// bare repository (or with no work tree): then it works on the git dir alone, attributes from `GIT_ATTR_SOURCE` or
/// `attr.tree`.
fn lock_driver(base: &Path, ours: &Path, theirs: &Path, path: &str) -> i32 {
    let env: Vec<(String, String)> = std::env::vars().collect();
    let bare = git_dir_here(true).is_some();
    let merged = match (!bare).then(open_repo).and_then(|r| r.ok()) {
        Some(repo) => lockmerge::merge(Some(&repo), base, ours, theirs, path, &env),
        None => lockmerge::merge_at(git_dir_here(false).as_deref(), base, ours, theirs, path, &env),
    };
    match merged {
        Ok(r) => {
            let how = match (&r.tool, &r.note) {
                (Some(t), _) => format!("regenerated with `{t}`"),
                (None, Some(n)) => format!("{} merge ({n})", r.how),
                (None, None) => format!("{} merge", r.how),
            };
            if r.how != "trivial" {
                safe::say(&format!("{path}: {how}"));
            }
            if r.clean() { 0 } else { 1 }
        }
        Err(e) => {
            safe::say(&format!("{path}: {}", e.message));
            2
        }
    }
}

/// `spruce merge-driver code`: run by git; the merged file goes to `ours`; a note on stderr; exit 0 clean, 1
/// conflict. Files merged by declarations are listed in `$SPRUCE_STRUCTURAL_LOG` when spruce set it.
fn code_driver(base: &Path, ours: &Path, theirs: &Path, path: &str) -> i32 {
    if lockmerge::is_lock_file(path) {
        return lock_driver(base, ours, theirs, path);
    }
    let read = |p: &Path| std::fs::read(p);
    let (Ok(b), Ok(o), Ok(t)) = (read(base), read(ours), read(theirs)) else {
        safe::say(&format!("{path}: cannot read the merge inputs"));
        return 2;
    };
    // the worktree git runs the driver in, from its files (else `git rev-parse` when the config is needed); a
    // result of the same inputs merged before comes from the cache there
    let dirs = spruce_vcs_core::gitfiles::worktree_dirs(Path::new("."), &[]);
    let cache = dirs.as_ref().and_then(|(top, common)| merge_cache::Cache::new(top, common, path, [&b, &o, &t]));
    let r = match cache.as_ref().and_then(merge_cache::Cache::get) {
        Some(r) => r,
        None => {
            // `merge.structural` from .spruce/config.toml, read only when the line merge leaves a conflict; a bare
            // repository has none: builtin. Only the config is read (git runs the driver once per file: no
            // repository is opened)
            let mode = || {
                dirs.clone()
                    .or_else(work_tree_here)
                    .and_then(|(top, common)| spruce_vcs_core::config::Config::load(&top, &common).ok())
                    .map(|c| spruce_vcs_merge::Mode::parse(&c.merge.structural))
                    .unwrap_or(spruce_vcs_merge::Mode::Builtin)
            };
            let asked = std::cell::Cell::new(None);
            let r = spruce_vcs_merge::merge_files(path, [base, ours, theirs], &b, &o, &t, || {
                let m = mode();
                asked.set(Some(m));
                m
            });
            if let Some(c) = &cache
                && asked.get() != Some(spruce_vcs_merge::Mode::Mergiraf)
            {
                c.put(&r);
            }
            r
        }
    };
    if std::fs::write(ours, &r.text).is_err() {
        safe::say(&format!("{path}: cannot write the result"));
        return 2;
    }
    match r.how {
        spruce_vcs_merge::How::Structural | spruce_vcs_merge::How::Mergiraf => {
            safe::say(&format!("{path}: merged by declarations ({})", r.how.as_str()));
            if let Some(log) = std::env::var_os(lockmerge::STRUCTURAL_ENV) {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                    let _ = writeln!(f, "{path}");
                }
            }
        }
        spruce_vcs_merge::How::Partial => {
            safe::say(&format!("{path}: merged by declarations; conflicts only in {}", r.conflicts.join(", ")));
            if let Some(log) = std::env::var_os(lockmerge::STRUCTURAL_ENV) {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                    let _ = writeln!(f, "{path}");
                }
            }
        }
        spruce_vcs_merge::How::Conflict => {
            if let Some(n) = &r.note {
                safe::say(&format!("{path}: no structural merge: {n}"));
            }
        }
        spruce_vcs_merge::How::Text => {}
    }
    if r.clean() { 0 } else { 1 }
}

/// `--json` was given (for `serve`, which prints before it returns).
static JSON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `--color` (for commands that colour their own output, like `search`).
static COLOR: std::sync::OnceLock<color::When> = std::sync::OnceLock::new();

fn main() {
    safe::from_env();
    autoprune::at_start();
    // git runs the merge drivers once per file: their plain shape skips parsing the whole command line
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let [_, cmd, kind, files @ ..] = &args[..]
        && cmd == "merge-driver"
        && files.len() == 4
        && files.iter().all(|f| !f.to_string_lossy().starts_with('-'))
        && let Some(path) = files[3].to_str()
    {
        let (base, ours, theirs) = (Path::new(&files[0]), Path::new(&files[1]), Path::new(&files[2]));
        if kind == "code" {
            std::process::exit(code_driver(base, ours, theirs, path));
        }
        if kind == "lock" {
            std::process::exit(lock_driver(base, ours, theirs, path));
        }
    }
    let cli = Cli::try_parse().unwrap_or_else(|e| usage_error(e, &args));
    if cli.safe {
        safe::ask();
    }
    JSON.store(cli.json, std::sync::atomic::Ordering::Relaxed);
    let _ = COLOR.set(cli.color);
    if let Cmd::MergeDriver { cmd: MergeDriverCmd::Lock { base, ours, theirs, path } } = &cli.cmd {
        std::process::exit(lock_driver(base, ours, theirs, path));
    }
    if let Cmd::MergeDriver { cmd: MergeDriverCmd::Code { base, ours, theirs, path } } = &cli.cmd {
        std::process::exit(code_driver(base, ours, theirs, path));
    }
    if let Cmd::Agent { cmd: AgentCmd::Hook { agent } } = &cli.cmd {
        // never fails the agent, but in safe mode what was refused is said (not with 2: agents take that as "block")
        std::process::exit(match agent::hook(agent) {
            Err(e) if safe::on() => {
                print::print_err(&e, false, cli.color);
                if e.code() == 2 { 1 } else { e.code() }
            }
            _ => 0,
        });
    }
    if let Cmd::Agent { cmd: AgentCmd::Flush { session, transcript, delay } } = &cli.cmd {
        let done = agent::flush_cmd(session.clone(), transcript.clone(), *delay);
        if done.is_ok() {
            write_waiting();
        }
        std::process::exit(match done {
            Err(e) if safe::on() => {
                print::print_err(&e, false, cli.color);
                e.code()
            }
            _ => 0,
        });
    }
    // it only looks: the steps that wait are not written either
    if let Cmd::Doctor { fix, part } = &cli.cmd {
        std::process::exit(doctor::main(*fix, part.as_deref(), cli.json, cli.color));
    }
    if !cli.json && tells_people(&cli.cmd) {
        doctor::remind(&cache_root());
    }
    if let Cmd::Cat { remote, spec } = &cli.cmd
        && !cli.json
    {
        if let Err(e) = cat_raw(remote.clone(), spec) {
            print::print_err(&e, false, cli.color);
            std::process::exit(e.code());
        }
        write_waiting();
        std::process::exit(0);
    }
    // their output is not text for a person
    if let Cmd::Journal { cmd: Some(cmd @ (JournalCmd::Export { .. } | JournalCmd::Have { .. })), .. } = cli.cmd {
        let code = journal_stream_out(cmd, cli.json).map_or_else(
            |e| {
                let e = safe::shown_error(e);
                if cli.json {
                    eprintln!("{}", spruce_vcs_core::output::err_json(&e));
                } else {
                    print::print_err(&e, false, cli.color);
                }
                e.code()
            },
            |()| {
                write_waiting();
                0
            },
        );
        std::process::exit(code);
    }
    if let Cmd::Run { rev, takes, keep, check, task, command } = cli.cmd {
        let code = match open_repo() {
            Ok(repo) => {
                let args = throwaway::Args { rev, takes, keep, check, task, command };
                let code = throwaway::main(&repo, args, cli.json, cli.color);
                if code == 0 {
                    write_waiting();
                }
                code
            }
            Err(e) => {
                print::print_err(&e, cli.json, cli.color);
                e.code()
            }
        };
        std::process::exit(code);
    }
    // `mark follow --json` prints one JSON line per event: its result is one line too
    let lines = cli.json && matches!(&cli.cmd, Cmd::Mark { cmd: Some(MarkCmd::Follow { .. }) });
    let (contents, previews) = (prints_contents(&cli.cmd), previews(&cli.cmd));
    let result = run(cli.cmd).map(|out| if contents { out } else { safe::shown_out(out) }).map_err(safe::shown_error);
    if result.is_ok() && !previews {
        write_waiting();
    }
    // a stuck fsmonitor daemon spruce stopped on the way
    for w in spruce_vcs_core::fsmonitor::take_warnings() {
        safe::say(&format!("warning: {w}"));
    }
    match result {
        Ok(out) if lines => println!("{}", spruce_vcs_core::output::ok_json(&out)),
        Ok(out) => print::print_ok(&out, cli.json, cli.color),
        Err(e) => {
            if lines {
                println!("{}", spruce_vcs_core::output::err_json(&e));
            } else {
                print::print_err(&e, cli.json, cli.color);
            }
            std::process::exit(e.code());
        }
    }
}
