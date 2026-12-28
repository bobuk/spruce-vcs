use crate::error::{Error, ErrorKind, GENERAL, NETWORK, Result, USAGE};
use crate::repo::Identity;
use crate::safe::hold::Target;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, OnceLock};

/// How many commits [`Git::is_ancestor`] reads from the files before it asks git.
const ANCESTRY_WALK: usize = 1000;

/// How long a git command that may wait on the fsmonitor daemon (status, diff, add, commit, checkout, ...) may run
/// before spruce suspects a stuck daemon (see [`Git::output`]). `[git] timeout_secs` changes it.
pub const DEFAULT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Thin wrapper around the `git` binary.
#[derive(Clone, Debug)]
pub struct Git {
    pub dir: PathBuf,
    envs: Vec<(String, String)>,
    /// The repository's files, read without a git process (see [`Fast`]); `None`: everything through git.
    fast: Option<Arc<Fast>>,
    /// The fsmonitor deadline and the git binary when they are not the defaults (one pointer: `Git` is everywhere).
    run: Option<Arc<RunWith>>,
    /// Safe mode: what may be written is checked (see `safe.rs`).
    guard: Option<Arc<crate::safe::Guard>>,
    /// The caller checked what this command writes or publishes.
    vetted: bool,
}

#[derive(Debug, Clone)]
struct RunWith {
    /// `None`: wait as long as git takes.
    timeout: Option<std::time::Duration>,
    /// Another git binary than [`program`] (tests).
    program: Option<std::ffi::OsString>,
    /// A git directory of its own (a journal store): every command runs in it, whatever repository the process's
    /// environment names (a git hook sets `GIT_DIR`, `GIT_INDEX_FILE`, ...).
    only: Option<PathBuf>,
}

/// Environment that names another repository, its objects, index or refs; never passed to a git that works in a
/// journal store.
pub(crate) const REPO_ENV: [&str; 14] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_QUARANTINE_PATH",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_GRAFT_FILE",
    "GIT_SHALLOW_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_IMPLICIT_WORK_TREE",
];

impl Default for RunWith {
    fn default() -> Self {
        RunWith { timeout: Some(DEFAULT_TIMEOUT), program: None, only: None }
    }
}

/// What `Repo::open` learned about a SHA-1 repository with no object-directory or index overrides: where its
/// objects and refs are, so that `meta::write` writes objects itself and `rev` reads ref files.
#[derive(Debug)]
pub(crate) struct Fast {
    odb: Odb,
    objects: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    /// `git config -l -z` of the repository, read once (`None`: it could not be read).
    config: OnceLock<Option<Vec<(String, String)>>>,
}

impl Fast {
    /// `config`: the config already read (from the files), else it is read with git when first needed.
    pub(crate) fn new(odb: Odb, git_dir: PathBuf, common_dir: PathBuf, config: Option<Vec<(String, String)>>) -> Fast {
        let once = OnceLock::new();
        if let Some(c) = config {
            let _ = once.set(Some(c));
        }
        Fast { objects: odb.dir.clone(), odb, git_dir, common_dir, config: once }
    }

    /// A handle whose config is already known (read from the config files by the caller): no `git config -l`.
    pub(crate) fn with_config(odb: Odb, git_dir: PathBuf, common_dir: PathBuf, config: Vec<(String, String)>) -> Fast {
        Fast::new(odb, git_dir, common_dir, Some(config))
    }
}

impl Git {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Git::with_envs(dir, vec![])
    }

    pub fn with_envs(dir: impl Into<PathBuf>, envs: Vec<(String, String)>) -> Self {
        Git { dir: dir.into(), envs, fast: None, run: None, guard: None, vetted: false }
    }

    fn run_with(&self) -> RunWith {
        self.run.as_deref().cloned().unwrap_or_default()
    }

    /// The fsmonitor deadline of commands that may wait on the daemon (`None`: none); see [`Git::output`].
    pub fn with_timeout(mut self, timeout: Option<std::time::Duration>) -> Self {
        self.run = Some(Arc::new(RunWith { timeout, ..self.run_with() }));
        self
    }

    /// Work in the git directory `dir` and nowhere else: `GIT_DIR` is it, and what the process's or this runner's
    /// environment says about another repository is dropped.
    pub(crate) fn only_in(mut self, dir: &Path) -> Self {
        self.envs.retain(|(k, _)| !REPO_ENV.contains(&k.as_str()));
        self.run = Some(Arc::new(RunWith { only: Some(dir.to_path_buf()), ..self.run_with() }));
        self
    }

    /// The environment of a git process this runner starts.
    fn set_env(&self, c: &mut Command) {
        c.env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C");
        if let Some(dir) = self.run.as_ref().and_then(|r| r.only.as_ref()) {
            for k in REPO_ENV {
                c.env_remove(k);
            }
            c.env("GIT_DIR", dir);
        }
        for (k, v) in &self.envs {
            c.env(k, v);
        }
    }

    /// Run this git binary instead of the one [`program`] finds.
    pub fn with_program(mut self, program: impl Into<std::ffi::OsString>) -> Self {
        self.run = Some(Arc::new(RunWith { program: Some(program.into()), ..self.run_with() }));
        self
    }

    /// Every write of this runner (and of those made from it) is checked by `guard`.
    pub(crate) fn with_guard(mut self, guard: Arc<crate::safe::Guard>) -> Self {
        self.guard = Some(guard);
        self
    }

    pub(crate) fn guard(&self) -> Option<&Arc<crate::safe::Guard>> {
        self.guard.as_ref()
    }

    /// The store this runner's commands write to (see `safe::hold`).
    pub(crate) fn target(&self) -> Target {
        match self.run.as_ref().and_then(|r| r.only.as_ref()) {
            Some(dir) => Target::Journal { dir: dir.join("objects"), plain: false },
            None => Target::Project,
        }
    }

    /// Where the objects of this runner's commands go is a folder of its own (`GIT_OBJECT_DIRECTORY`): a scratch
    /// folder, outside every store.
    pub(crate) fn scratch(&self) -> bool {
        self.envs.iter().any(|(k, _)| k == "GIT_OBJECT_DIRECTORY")
    }

    /// Safe mode: a ref is about to name what this thread holds back for the store of this runner.
    pub(crate) fn release_held(&self) -> Result<()> {
        self.guard.as_ref().map_or(Ok(()), |g| g.release_held(&self.target()))
    }

    /// This runner for a command whose objects or refs were checked: it is not refused.
    pub(crate) fn vetted(&self) -> Git {
        Git { vetted: true, ..self.clone() }
    }

    /// Check one object about to be written; with safe mode off, anything goes.
    fn check(&self, kind: &str, data: &[u8]) -> Result<()> {
        self.guard.as_ref().map_or(Ok(()), |g| g.object(kind, data))
    }

    pub(crate) fn with_fast(mut self, fast: Fast) -> Self {
        self.fast = Some(Arc::new(fast));
        self
    }

    pub fn envs(&self) -> &[(String, String)] {
        &self.envs
    }

    /// The same environment in another directory.
    pub fn at(&self, dir: impl Into<PathBuf>) -> Git {
        // another directory may be another repository: its files are not the ones `fast` knows
        Git {
            dir: dir.into(),
            envs: self.envs.clone(),
            fast: None,
            run: self.run.clone(),
            guard: self.guard.clone(),
            vetted: self.vetted,
        }
    }

    pub fn with_env(&self, k: &str, v: &str) -> Git {
        let mut g = self.clone();
        g.envs.push((k.into(), v.into()));
        // a git variable may move the objects, the refs or the identity away from what `fast` knows
        if k.starts_with("GIT_") && k != "GIT_NO_LAZY_FETCH" {
            g.fast = None;
        }
        g
    }

    /// This runner with `who` as author and committer of the commits it makes; nothing else changes.
    pub(crate) fn acting_as(&self, who: &Identity) -> Git {
        self.with_env("GIT_AUTHOR_NAME", &who.name)
            .with_env("GIT_AUTHOR_EMAIL", &who.email)
            .with_env("GIT_COMMITTER_NAME", &who.name)
            .with_env("GIT_COMMITTER_EMAIL", &who.email)
    }

    /// Commits can be made as `who`: git itself is asked (what it takes for a name differs by version). An empty email,
    /// which git lets through, is refused too.
    pub(crate) fn check_identity(&self, who: &Identity) -> Result<()> {
        let bad =
            |why: &str| Error::new(USAGE, "bad_identity", format!("no commit can be made by this identity: {why}"));
        if who.name.contains('\0') || who.email.contains('\0') {
            return Err(bad("it has a NUL character"));
        }
        self.check("commit", format!("author {} <{}>\n\n", who.name, who.email).as_bytes())?;
        let written = self.acting_as(who).run(&["var", "GIT_COMMITTER_IDENT"]).map_err(|e| bad(&e.message))?;
        if written.contains(" <> ") {
            return Err(bad("the email is empty"));
        }
        Ok(())
    }

    /// One more variable that git itself does not read: nothing `fast` knows changes.
    pub(crate) fn with_same_env(mut self, k: &str, v: &str) -> Git {
        self.envs.push((k.into(), v.into()));
        self
    }

    /// The last value of an environment variable for git commands: this `Git`'s, else the process's.
    pub(crate) fn env_value(&self, k: &str) -> Option<String> {
        self.envs.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone()).or_else(|| std::env::var(k).ok())
    }

    /// The repository's git config, read once with one `git config -l -z` (`None` without a [`Fast`] handle or
    /// when git cannot read it).
    fn config_list(&self) -> Option<&[(String, String)]> {
        let fast = self.fast.as_ref()?;
        fast.config
            .get_or_init(|| {
                let out = self.output(&["config", "-l", "-z"], None).ok().filter(|o| o.status.success())?;
                Some(
                    out.stdout
                        .split(|&b| b == 0)
                        .filter(|e| !e.is_empty())
                        .map(|e| {
                            let e = String::from_utf8_lossy(e);
                            match e.split_once('\n') {
                                Some((k, v)) => (k.to_string(), v.to_string()),
                                None => (e.to_string(), String::new()),
                            }
                        })
                        .collect(),
                )
            })
            .as_deref()
    }

    /// `git config -l -z --show-origin`: each entry with where it comes from (`file:<path>`, `command line:`, ...),
    /// for `Repo::open` to keep. `None` when git cannot read the config.
    pub(crate) fn read_config_origins(&self) -> Option<Vec<(String, String, String)>> {
        let out = self.output(&["config", "-l", "-z", "--show-origin"], None).ok().filter(|o| o.status.success())?;
        let mut parts = out.stdout.split(|&b| b == 0);
        let mut found = vec![];
        while let Some(origin) = parts.next() {
            if origin.is_empty() {
                break;
            }
            let entry = String::from_utf8_lossy(parts.next()?);
            let (k, v) = match entry.split_once('\n') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => (entry.to_string(), String::new()),
            };
            found.push((String::from_utf8_lossy(origin).into_owned(), k, v));
        }
        Some(found)
    }

    /// The whole config read once (one `git config -l -z` at most), `None` without a [`Fast`] handle.
    pub(crate) fn config_cached(&self) -> Option<&[(String, String)]> {
        self.config_list()
    }

    /// A git config value (the last one), like `git config --get <key>` for a key with no subsection. With a
    /// [`Fast`] handle it comes from the config read once; else from a git process.
    pub(crate) fn config_get(&self, key: &str) -> Option<String> {
        match self.config_list() {
            Some(list) => list.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.clone()),
            None => self.run(&["config", "--get", key]).ok(),
        }
    }

    /// The config read once names a URL for `remote` (`Some(false)`: it does not; `None`: no config read once).
    pub(crate) fn config_has_remote_url(&self, remote: &str) -> Option<bool> {
        // `git config -l` writes section and key in lower case, the remote's name as it is
        let key = format!("remote.{remote}.url");
        Some(self.config_list()?.iter().any(|(k, _)| *k == key))
    }

    /// The direct object writer, when commits of this repository can be written without git: a [`Fast`] handle and
    /// no commit encoding (from the config read once). Signing settings (`commit.gpgsign`, `user.signingkey`) do
    /// not count: `git commit-tree` without `-S` does not sign, so its commit is the one written here.
    fn plain_odb(&self) -> Option<Odb> {
        let fast = self.fast.as_ref()?;
        let list = self.config_list()?;
        if list.iter().any(|(k, _)| k.eq_ignore_ascii_case("i18n.commitencoding")) {
            return None;
        }
        Some(self.odb_of(fast))
    }

    /// The direct object writer, checked and held back as this runner's commands are.
    fn odb_of(&self, fast: &Fast) -> Odb {
        let odb = fast.odb.clone();
        self.guard.as_ref().map_or(odb.clone(), |g| odb.with_guard(g.clone()))
    }

    /// `Name <email>` of the author and of the committer, as git would write them, when the environment names both
    /// fully and sets no dates; `None`: only git knows.
    fn env_idents(&self) -> Option<(String, String)> {
        for k in ["GIT_AUTHOR_DATE", "GIT_COMMITTER_DATE"] {
            if self.env_value(k).is_some() {
                return None;
            }
        }
        let ident = |name: &str, email: &str| -> Option<String> {
            let (n, e) = (self.env_value(name)?, self.env_value(email)?);
            // git trims and drops "crud" in names and emails; only plain values are written here
            let plain = |s: &str| {
                !s.is_empty() && !s.contains(['<', '>', '\n', '\0']) && !s.starts_with(crud) && !s.ends_with(crud)
            };
            (plain(&n) && plain(&e)).then(|| format!("{n} <{e}>"))
        };
        Some((ident("GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL")?, ident("GIT_COMMITTER_NAME", "GIT_COMMITTER_EMAIL")?))
    }

    /// Run git. A command that may wait on the fsmonitor daemon gets a deadline (see `fsmonitor::guarded`): when
    /// it runs past it and `core.fsmonitor` is on, the daemon is taken for stuck: the command is killed, the
    /// daemon stopped, and the command run again without fsmonitor when that is safe. Network commands (fetch,
    /// push, clone, ...) never use fsmonitor, so a stuck daemon cannot hold them and a slow transfer has no deadline.
    pub fn output(&self, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
        if self.guard.is_some() && !self.vetted {
            crate::safe::allow(args)?;
        }
        match self.held(args)? {
            Some(g) => crate::fsmonitor::guarded(&g, args, input),
            None => crate::fsmonitor::guarded(self, args, input),
        }
    }

    /// This runner as `args` needs it while an operation holds its objects back (see `safe::hold`); `None`: as it is.
    fn held(&self, args: &[&str]) -> Result<Option<Git>> {
        use crate::safe::hold::Needs;
        let Some(guard) = &self.guard else { return Ok(None) };
        let target = self.target();
        Ok(match crate::safe::hold::needs(args) {
            Needs::Nothing => None,
            // (a quarantine only has to see what is held)
            Needs::Writes if !self.scratch() => {
                let store = std::env::var_os("GIT_OBJECT_DIRECTORY").map(|d| self.dir.join(d));
                let dir = guard.hold_dir(&target, store)?;
                dir.map(|d| self.clone().with_same_env("GIT_OBJECT_DIRECTORY", &d.to_string_lossy()))
            }
            Needs::Reads | Needs::Writes => guard.held_dir(&target).map(|d| self.clone().seeing(&d)),
            Needs::Store => {
                guard.release_held(&target)?;
                None
            }
        })
    }

    /// Git that also finds the objects in the folder `dir`.
    pub(crate) fn seeing(self, dir: &Path) -> Git {
        const ALSO: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";
        let mut list = dir.to_string_lossy().into_owned();
        if list.contains([':', '"']) {
            list = format!("\"{}\"", list.replace('\\', "\\\\").replace('"', "\\\""));
        }
        if let Some(more) = self.env_value(ALSO).filter(|v| !v.is_empty()) {
            list = format!("{list}:{more}");
        }
        self.with_same_env(ALSO, &list)
    }

    /// The fsmonitor deadline this runner applies.
    pub(crate) fn timeout(&self) -> Option<std::time::Duration> {
        self.run.as_ref().map_or(Some(DEFAULT_TIMEOUT), |r| r.timeout)
    }

    /// Spawn git with `args`; wait at most `deadline` for it, then ask `give_up`: `true` kills it (`Ok(None)`),
    /// `false` waits for it to end.
    pub(crate) fn spawn_wait(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
        deadline: Option<std::time::Duration>,
        give_up: &dyn Fn() -> bool,
    ) -> Result<Option<Output>> {
        let mut c = match self.run.as_ref().and_then(|r| r.program.as_deref()) {
            Some(p) => Command::new(p),
            None => Command::new(program()),
        };
        c.current_dir(&self.dir).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        self.set_env(&mut c);
        let mut child =
            spawn(&mut c).map_err(|e| Error::new(GENERAL, "git_missing", format!("cannot run git: {e}")))?;
        let writer = input.map(|data| {
            let mut stdin = child.stdin.take().expect("stdin piped");
            let data = data.to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&data);
            })
        });
        let Some(limit) = deadline else {
            let out = child.wait_with_output()?;
            if let Some(w) = writer {
                let _ = w.join();
            }
            return Ok(Some(out));
        };
        let pid = child.id();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        let out = match rx.recv_timeout(limit) {
            Ok(out) => out?,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if give_up() => {
                // the waiting thread ends once the killed process's pipes close
                crate::fsmonitor::kill(pid, true);
                return Ok(None);
            }
            Err(_) => rx.recv().map_err(|_| Error::new(GENERAL, "git", "lost the git process"))??,
        };
        if let Some(w) = writer {
            let _ = w.join();
        }
        Ok(Some(out))
    }

    pub fn run(&self, args: &[&str]) -> Result<String> {
        self.run_input(args, None)
    }

    pub fn run_input(&self, args: &[&str], input: Option<&[u8]>) -> Result<String> {
        let out = self.output(args, input)?;
        if !out.status.success() {
            return Err(self.failure(args, &out));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
    }

    /// Like `run_input`, the raw bytes of stdout (binary-safe, nothing trimmed).
    pub fn run_bytes(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        let out = self.output(args, input)?;
        if !out.status.success() {
            return Err(self.failure(args, &out));
        }
        Ok(out.stdout)
    }

    /// What git said, with nothing in it that looks like a secret while safe mode is on (names, addresses).
    fn failure(&self, args: &[&str], out: &Output) -> Error {
        let e = classify(args, out);
        if self.guard.is_some() { crate::safe::scrub_error(e) } else { e }
    }

    pub fn run_owned(&self, args: &[String]) -> Result<String> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&a)
    }

    pub fn ok(&self, args: &[&str]) -> bool {
        self.output(args, None).map(|o| o.status.success()).unwrap_or(false)
    }

    /// Resolve a revision to a commit id.
    ///
    /// A full ref name under `refs/heads/`, `refs/remotes/` or `refs/spruce/`, and a full object id (each maybe
    /// followed by `^{commit}`), are read from the repository's files when that is certain to give what
    /// `git rev-parse` gives: no process. Everything else goes to `git rev-parse`.
    pub fn rev(&self, r: &str) -> Option<String> {
        match self.fast_rev(r) {
            Some(answer) => answer,
            None => self.rev_parse(r),
        }
    }

    fn rev_parse(&self, r: &str) -> Option<String> {
        self.run(&["rev-parse", "--verify", "-q", &format!("{r}^{{commit}}")]).ok().filter(|s| !s.is_empty())
    }

    /// `Some(answer)` when the files settle it, `None` when git must.
    fn fast_rev(&self, r: &str) -> Option<Option<String>> {
        let fast = self.fast.as_ref()?;
        let mut name = r;
        while let Some(rest) = name.strip_suffix("^{commit}") {
            name = rest;
        }
        if is_full_id(name) {
            let id = name.to_ascii_lowercase();
            return matches!(object_kind(&fast.objects, &id), Kind::Commit).then_some(Some(id));
        }
        if !fast_ref_name(name) || !self.files_refs(fast) {
            return None;
        }
        let mut name = name.to_string();
        for _ in 0..5 {
            match read_ref(&fast.common_dir, &name)? {
                RefValue::Missing => return Some(None),
                RefValue::Symbolic(target) if fast_ref_name(&target) => name = target,
                RefValue::Symbolic(_) => return None,
                RefValue::Id(id) => {
                    return match object_kind(&fast.objects, &id) {
                        Kind::Commit => Some(Some(id)),
                        // git keeps only commits in branches; a deltified one cannot be another type
                        Kind::Delta if name.starts_with("refs/heads/") => Some(Some(id)),
                        _ => None,
                    };
                }
            }
        }
        None
    }

    /// Refs are files here: not reftable (`extensions.refStorage = reftable` keeps them in `reftable/`), no
    /// namespace.
    fn files_refs(&self, fast: &Fast) -> bool {
        !fast.common_dir.join("reftable").exists() && self.env_value("GIT_NAMESPACE").is_none_or(|v| v.is_empty())
    }

    /// `git merge-base --is-ancestor a b`: from the loose commits when they settle it, else through git.
    pub fn is_ancestor(&self, a: &str, b: &str) -> bool {
        match self.ancestor_from_files(a, b) {
            Some(answer) => answer,
            None => self.ok(&["merge-base", "--is-ancestor", a, b]),
        }
    }

    /// The best common ancestor of `a` and `b`, as `git merge-base a b` prints it (`None`: none, or no such
    /// commit). When one is an ancestor of the other, as the loose commits show, that one, with no process; else
    /// git is asked.
    pub fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        if self.ancestor_from_files(a, b) == Some(true) {
            return self.fast_rev(a).flatten();
        }
        if self.ancestor_from_files(b, a) == Some(true) {
            return self.fast_rev(b).flatten();
        }
        self.run(&["merge-base", a, b]).ok().filter(|s| !s.is_empty())
    }

    /// Whether `a` is an ancestor of `b` (or `b` itself), from the files: `Some(true)` when a walk from `b` over
    /// loose commits reaches `a`, `Some(false)` when the walk read every commit `b` reaches and `a` is not one of
    /// them, `None` when git must tell (a name the files do not resolve, a packed commit on the way, a shallow
    /// clone or grafts, more than [`ANCESTRY_WALK`] commits).
    fn ancestor_from_files(&self, a: &str, b: &str) -> Option<bool> {
        let fast = self.fast.as_ref()?;
        let files = Files::new(&fast.common_dir, &fast.common_dir, &self.envs)?;
        if fast.common_dir.join("shallow").exists() || fast.common_dir.join("info/grafts").exists() {
            return None;
        }
        let (a, b) = (self.fast_rev(a)??, self.fast_rev(b)??);
        if a == b {
            return Some(true);
        }
        let mut seen = std::collections::HashSet::new();
        let mut todo = std::collections::VecDeque::from([b]);
        while let Some(c) = todo.pop_front() {
            if seen.len() >= ANCESTRY_WALK {
                return None;
            }
            let (_, parents) = files.commit_links(&c)?;
            for p in parents {
                if p == a {
                    return Some(true);
                }
                if seen.insert(p.clone()) {
                    todo.push_back(p);
                }
            }
        }
        Some(false)
    }

    /// Set refs under `refs/spruce/` in the loose ref files, as `git update-ref --stdin` with these old values
    /// (`None`: the ref must not exist) would: each ref locked (`<ref>.lock`, created exclusively), its old value
    /// checked under the lock, the new one written to the lock file and moved over the ref. `None` when nothing was
    /// changed and git must do it: refs that are not plain files refs here (reftable, a namespace, a symbolic ref, a
    /// name clash with a packed or loose ref), a reflog that git would write (an existing log, or
    /// `core.logAllRefUpdates = always`), a `reference-transaction` hook or `core.hooksPath`, `core.sharedRepository`,
    /// an object that is not here, a lock held by another writer, or an old value that does not match (git then says
    /// what is wrong, as before).
    pub(crate) fn set_spruce_refs(&self, ups: &[(&str, &str, Option<&str>)]) -> Option<Result<()>> {
        let fast = self.fast.as_ref()?;
        if !self.files_refs(fast) || ups.is_empty() {
            return None;
        }
        if let Err(e) = self.release_held() {
            return Some(Err(e));
        }
        let config = crate::gitfiles::config(&fast.git_dir, &fast.common_dir, &self.envs)?;
        let get = |key: &str| config.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        if get("core.logallrefupdates").is_some_and(|v| v.eq_ignore_ascii_case("always"))
            || get("core.hookspath").is_some()
            || get("core.sharedrepository").is_some()
            || fast.common_dir.join("hooks/reference-transaction").exists()
        {
            return None;
        }
        let packed = match std::fs::read_to_string(fast.common_dir.join("packed-refs")) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return None,
        };
        let packed = packed_lines(&packed)?;
        for (i, (name, new, old)) in ups.iter().enumerate() {
            if !name.starts_with("refs/spruce/") || !fast_ref_name(name) || !is_sha1(new) {
                return None;
            }
            if old.is_some_and(|o| !is_sha1(o)) || ups[..i].iter().any(|(n, _, _)| n == name) {
                return None;
            }
            let path = fast.common_dir.join(name);
            if path.is_dir() || fast.common_dir.join("logs").join(name).exists() {
                return None;
            }
            // a ref named like a folder of this one, or inside it: git refuses; let it say so
            let clash = |n: &str| name.starts_with(&format!("{n}/")) || n.starts_with(&format!("{name}/"));
            if packed.iter().any(|(_, n)| clash(n)) {
                return None;
            }
            if matches!(object_kind(&fast.objects, new), Kind::Unknown) {
                return None;
            }
        }
        /// A lock file of ours, removed unless it was moved over its ref.
        struct Lock(Option<PathBuf>);
        impl Drop for Lock {
            fn drop(&mut self) {
                if let Some(p) = self.0.take() {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let mut locks: Vec<(Lock, PathBuf)> = vec![];
        for (name, new, old) in ups {
            let path = fast.common_dir.join(name);
            let lock = PathBuf::from(format!("{}.lock", path.display()));
            std::fs::create_dir_all(path.parent()?).ok()?;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).ok()?;
            let held = Lock(Some(lock.clone()));
            let found = match read_ref(&fast.common_dir, name)? {
                RefValue::Missing => None,
                RefValue::Id(id) => Some(id),
                RefValue::Symbolic(_) => return None,
            };
            if found.as_deref() != old.map(|o| o.to_ascii_lowercase()).as_deref() {
                return None;
            }
            f.write_all(format!("{new}\n").as_bytes()).ok()?;
            drop(f);
            locks.push((held, path));
        }
        for (lock, path) in &mut locks {
            let from = lock.0.take()?;
            if let Err(e) = std::fs::rename(&from, &*path) {
                lock.0 = Some(from);
                return Some(Err(Error::new(GENERAL, "git", format!("cannot update {}: {e}", path.display()))));
            }
        }
        Some(Ok(()))
    }

    /// Any object as it is: checked, then written by git.
    pub(crate) fn write_raw(&self, kind: &str, data: &[u8]) -> Result<String> {
        self.check(kind, data)?;
        self.vetted().run_input(&["hash-object", "-w", "-t", kind, "--stdin"], Some(data))
    }

    pub fn hash_blob(&self, data: &[u8]) -> Result<String> {
        self.check("blob", data)?;
        self.vetted().run_input(&["hash-object", "-w", "--stdin"], Some(data))
    }

    /// Build a flat tree of regular files: (name, blob id).
    pub fn mktree(&self, entries: &[(String, String)]) -> Result<String> {
        let mut s = String::new();
        let mut names = vec![];
        for (name, sha) in entries {
            s.push_str(&format!("100644 blob {sha}\t{name}\n"));
            names.extend_from_slice(format!("100644 {name}\0").as_bytes());
            names.extend_from_slice(&[0; 20]);
        }
        self.check("tree", &names)?;
        self.vetted().run_input(&["mktree"], Some(s.as_bytes()))
    }

    /// Like [`Git::hash_blob`], [`Git::mktree`] and [`Git::commit_tree`] together for a flat tree of files and
    /// its commit. With a [`Fast`] handle the blobs and the tree are written straight into the object store; the
    /// commit too when the config sets no commit encoding and the author and committer are known, else
    /// `git commit-tree` writes it. Signing settings change nothing: `git commit-tree` does not sign without `-S`,
    /// and records are not signed. Without a [`Fast`] handle everything goes through git (`hash-object`, `mktree`,
    /// `commit-tree`). The commit is the one `git commit-tree` would make.
    pub(crate) fn write_files_commit(
        &self,
        files: &[(String, &[u8])],
        others: &[(String, String)],
        parents: &[String],
        msg: &str,
    ) -> Result<String> {
        if let Some(g) = &self.guard {
            // everything before the first object
            let mut batch = g.batch();
            for (name, data) in files {
                batch.record(name, data);
            }
            batch.text("commit-message", msg);
            let carried = others.iter().filter(|(n, _)| !files.iter().any(|(f, _)| f == n));
            crate::safe::history::carried(self, carried, &mut batch)?;
            batch.done("record")?;
        }
        let mut entries = Vec::with_capacity(files.len() + others.len());
        let Some(fast) = self.fast.as_ref() else {
            for (name, data) in files {
                entries.push((name.clone(), self.hash_blob(data)?));
            }
            entries.extend(others.iter().filter(|(n, _)| !files.iter().any(|(f, _)| f == n)).cloned());
            let tree = self.mktree(&entries)?;
            return self.commit_tree(&tree, parents, msg);
        };
        let odb = self.odb_of(fast);
        for (name, data) in files {
            entries.push((name.clone(), odb.blob(data)?));
        }
        entries.extend(others.iter().filter(|(n, _)| !files.iter().any(|(f, _)| f == n)).cloned());
        let tree = odb.tree(&entries)?;
        if let (Some(odb), Some((author, committer))) = (self.plain_odb(), self.env_idents()) {
            let now = chrono::Local::now();
            let when = format!("{} {}", now.timestamp(), now.format("%z"));
            return odb.commit_exact(&tree, parents, &format!("{author} {when}"), &format!("{committer} {when}"), msg);
        }
        self.commit_tree(&tree, parents, msg)
    }

    pub fn commit_tree(&self, tree: &str, parents: &[String], msg: &str) -> Result<String> {
        self.commit_tree_signed(tree, parents, msg, false)
    }

    pub(crate) fn commit_tree_signed(&self, tree: &str, parents: &[String], msg: &str, sign: bool) -> Result<String> {
        self.check("commit", format!("\n\n{msg}").as_bytes())?;
        let mut args = vec!["commit-tree".to_string(), tree.to_string()];
        if sign {
            args.push("-S".into());
        }
        let mut seen: Vec<&String> = vec![];
        for p in parents {
            if !seen.contains(&p) {
                seen.push(p);
                args.push("-p".into());
                args.push(p.clone());
            }
        }
        args.push("-F".into());
        args.push("-".into());
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        self.vetted().run_input(&a, Some(msg.as_bytes()))
    }

    pub fn show_file(&self, commit: &str, path: &str) -> Option<String> {
        self.run(&["cat-file", "-p", &format!("{commit}:{path}")]).ok()
    }

    /// Read many objects at once via `git cat-file --batch`. `None` for missing objects.
    /// Like `read_many`, with each object's id: `None` for a missing one.
    pub fn read_many_ids(&self, specs: &[String]) -> Result<Vec<Option<IdBytes>>> {
        if specs.is_empty() {
            return Ok(vec![]);
        }
        let input: String = specs.iter().map(|s| format!("{s}\n")).collect();
        let out = self.output(&["cat-file", "--batch"], Some(input.as_bytes()))?;
        Ok(parse_batch(&out.stdout))
    }

    /// `rev` of several revisions: each from the repository's files when they tell (see [`Git::rev`]), the rest
    /// in one git process.
    pub(crate) fn revs(&self, names: &[&str]) -> Result<Vec<Option<String>>> {
        let mut found: Vec<Option<Option<String>>> = names.iter().map(|n| self.fast_rev(n)).collect();
        let ask: Vec<usize> = (0..names.len()).filter(|&i| found[i].is_none()).collect();
        if !ask.is_empty() {
            // one name per line: a name with a line break cannot be a revision, and must not become two
            let input: String = ask
                .iter()
                .map(|&i| if names[i].contains('\n') { "\n".to_string() } else { format!("{}^{{commit}}\n", names[i]) })
                .collect();
            let out =
                self.output(&["cat-file", "--batch-check=%(objectname) %(objecttype)"], Some(input.as_bytes()))?;
            let text = String::from_utf8_lossy(&out.stdout);
            let answers: Vec<Option<String>> = text
                .lines()
                .map(|l| match l.split_once(' ') {
                    Some((id, "commit")) if id.bytes().all(|b| b.is_ascii_hexdigit()) => Some(id.to_string()),
                    _ => None,
                })
                .collect();
            if answers.len() != ask.len() {
                return Err(Error::new(
                    GENERAL,
                    "git",
                    format!("git cat-file answered {} of {}", answers.len(), ask.len()),
                ));
            }
            for (i, a) in ask.into_iter().zip(answers) {
                found[i] = Some(a);
            }
        }
        Ok(found.into_iter().map(Option::flatten).collect())
    }

    /// The files `paths` (names at the top of the tree; `""`: the tree itself) of the commit `rev` resolves to,
    /// and the commit ids of the revisions `more`: from the repository's files when they tell, else from one
    /// `cat-file --batch` that resolves `rev` first and reads the files of the commit it found (even when `rev`, a
    /// ref, moves meanwhile). `None` when `rev` is not a commit.
    pub(crate) fn read_commit_files(&self, rev: &str, paths: &[&str], more: &[&str]) -> Result<Option<CommitFiles>> {
        if let Some(found) = self.commit_files_fast(rev, paths, more) {
            return Ok(found);
        }
        self.commit_files_git(rev, paths, more)
    }

    /// `read_commit_files` from the files alone; `None` when they cannot tell (a packed object, a name only git
    /// resolves, no [`Fast`] handle).
    fn commit_files_fast(&self, rev: &str, paths: &[&str], more: &[&str]) -> Option<Option<CommitFiles>> {
        let fast = self.fast.as_ref()?;
        let files = Files::new(&fast.common_dir, &fast.common_dir, &self.envs)?;
        let Some(commit) = self.fast_rev(rev)? else { return Some(None) };
        let more = more.iter().map(|m| self.fast_rev(m)).collect::<Option<Vec<_>>>()?;
        let tree = files.commit_tree(&commit)?;
        let mut found = vec![];
        for p in paths {
            if p.is_empty() {
                found.push(Some((tree.clone(), files.object(&tree, "tree")?)));
                continue;
            }
            if p.contains('/') {
                return None;
            }
            found.push(match files.tree_blob(&tree, p)? {
                Some(id) => Some((id.clone(), files.object(&id, "blob")?)),
                None => None,
            });
        }
        Some(Some(CommitFiles { commit, files: found, more }))
    }

    fn commit_files_git(&self, rev: &str, paths: &[&str], more: &[&str]) -> Result<Option<CommitFiles>> {
        use std::io::{BufRead, Read};
        if rev.contains('\n') {
            return Ok(None);
        }
        let held = self.held(&["cat-file", "--batch"])?;
        let mut c = Command::new(program());
        c.current_dir(&self.dir)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        held.as_ref().unwrap_or(self).set_env(&mut c);
        let mut child =
            spawn(&mut c).map_err(|e| Error::new(GENERAL, "git_missing", format!("cannot run git: {e}")))?;
        let mut stdin = child.stdin.take().expect("stdin piped");
        let mut stdout = std::io::BufReader::new(child.stdout.take().expect("stdout piped"));
        // without --buffer, cat-file flushes after each object: ask for the commit, read it, then ask the rest
        let first = (|| -> std::io::Result<Option<String>> {
            stdin.write_all(format!("{rev}^{{commit}}\n").as_bytes())?;
            stdin.flush()?;
            let mut header = String::new();
            stdout.read_line(&mut header)?;
            let mut f = header.trim_end().split(' ');
            let (Some(id), Some("commit"), Some(size)) =
                (f.next(), f.next(), f.next().and_then(|s| s.parse::<usize>().ok()))
            else {
                return Ok(None);
            };
            let mut body = vec![0u8; size + 1];
            stdout.read_exact(&mut body)?;
            Ok(Some(id.to_string()))
        })();
        let commit = match first {
            Ok(Some(id)) => id,
            Ok(None) => {
                drop(stdin);
                let _ = child.wait();
                return Ok(None);
            }
            Err(e) => {
                drop(stdin);
                let _ = child.wait();
                return Err(e.into());
            }
        };
        let mut input: String = paths.iter().map(|p| format!("{commit}:{p}\n")).collect();
        input
            .extend(more.iter().map(|m| if m.contains('\n') { "\n".to_string() } else { format!("{m}^{{commit}}\n") }));
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let mut rest = vec![];
        let read = stdout.read_to_end(&mut rest);
        let _ = writer.join();
        let _ = child.wait();
        read?;
        let mut objects = parse_batch(&rest);
        if objects.len() != paths.len() + more.len() {
            return Err(Error::new(GENERAL, "git", format!("git cat-file stopped reading {rev}")));
        }
        let more = objects.split_off(paths.len()).into_iter().map(|o| o.map(|(id, _)| id)).collect();
        Ok(Some(CommitFiles { commit, files: objects, more }))
    }

    pub fn read_many(&self, specs: &[String]) -> Result<Vec<Option<Vec<u8>>>> {
        Ok(self.read_many_ids(specs)?.into_iter().map(|o| o.map(|(_, b)| b)).collect())
    }
}

/// One `git cat-file` that answers one question after another, for reading many objects without holding them all.
pub(crate) struct Cat {
    child: std::process::Child,
    ask: Option<std::process::ChildStdin>,
    answers: std::io::BufReader<std::process::ChildStdout>,
    contents: bool,
}

impl Git {
    /// `contents`: for [`Cat::read`], else for [`Cat::info`]. Objects are read as they are, without replacements.
    pub(crate) fn cat(&self, contents: bool) -> Result<Cat> {
        let mut c = match self.run.as_ref().and_then(|r| r.program.as_deref()) {
            Some(p) => Command::new(p),
            None => Command::new(program()),
        };
        c.current_dir(&self.dir).args(["cat-file", if contents { "--batch" } else { "--batch-check" }]);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        self.set_env(&mut c);
        c.env("GIT_NO_REPLACE_OBJECTS", "1");
        let mut child =
            spawn(&mut c).map_err(|e| Error::new(GENERAL, "git_missing", format!("cannot run git: {e}")))?;
        let ask = child.stdin.take();
        let answers = std::io::BufReader::new(child.stdout.take().expect("stdout piped"));
        Ok(Cat { child, ask, answers, contents })
    }
}

impl Cat {
    /// (type, size) of the object `name`; `None`: it is not here.
    fn head(&mut self, name: &str) -> Result<Option<(String, u64)>> {
        use std::io::BufRead;
        let gone = || Error::new(GENERAL, "git", "git cat-file ended before its time");
        let ask = self.ask.as_mut().ok_or_else(gone)?;
        ask.write_all(format!("{name}\n").as_bytes()).and_then(|()| ask.flush()).map_err(|_| gone())?;
        let mut line = String::new();
        if self.answers.read_line(&mut line)? == 0 {
            return Err(gone());
        }
        // `<id> <type> <size>`, or `<name> missing`
        let f: Vec<&str> = line.trim_end().split(' ').collect();
        Ok(match f[..] {
            [_, kind, size] => size.parse().ok().map(|n| (kind.to_string(), n)),
            _ => None,
        })
    }

    pub(crate) fn info(&mut self, name: &str) -> Result<Option<(String, u64)>> {
        debug_assert!(!self.contents);
        self.head(name)
    }

    /// The object `name` when it is of type `kind`.
    pub(crate) fn read(&mut self, name: &str, kind: &str) -> Result<Option<Vec<u8>>> {
        use std::io::Read;
        debug_assert!(self.contents);
        let Some((found, size)) = self.head(name)? else { return Ok(None) };
        let mut data = vec![0; size as usize + 1];
        self.answers.read_exact(&mut data)?;
        data.pop();
        Ok((found == kind).then_some(data))
    }
}

impl Drop for Cat {
    fn drop(&mut self) {
        // the end of its input ends it, once what it still says is not waited for
        drop(self.ask.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The output of `cat-file --batch`: each object's id and contents, `None` for a missing (or ambiguous) one.
fn parse_batch(bytes: &[u8]) -> Vec<Option<IdBytes>> {
    let mut res = vec![];
    let mut i = 0;
    while i < bytes.len() {
        let Some(p) = bytes[i..].iter().position(|&b| b == b'\n') else { break };
        let header = String::from_utf8_lossy(&bytes[i..i + p]).to_string();
        i += p + 1;
        if header.ends_with(" missing") || header.ends_with(" ambiguous") || header.is_empty() {
            res.push(None);
            continue;
        }
        let mut f = header.split(' ');
        let id = f.next().unwrap_or_default().to_string();
        let size: usize = header.rsplit(' ').next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let end = (i + size).min(bytes.len());
        res.push(Some((id, bytes[i..end].to_vec())));
        i = end + 1;
    }
    res
}

/// What [`Git::read_commit_files`] found.
pub(crate) struct CommitFiles {
    pub commit: String,
    /// Each file's blob id and contents (the tree's for `""`); `None`: the commit has no such file.
    pub files: Vec<Option<IdBytes>>,
    /// The commit id of each revision asked for with it; `None`: not a commit.
    pub more: Vec<Option<String>>,
}

/// An object's id and its contents.
pub type IdBytes = (String, Vec<u8>);

/// The git binary to run: the real one in `git --exec-path` when there is one. On macOS `/usr/bin/git` is an
/// `xcrun` shim that costs ~10 ms per call, and spruce makes many calls. Found once per process; when git started
/// this process (a merge driver, a hook), `GIT_EXEC_PATH` already names that directory and no git is asked.
pub fn program() -> &'static std::ffi::OsStr {
    static PROGRAM: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();
    PROGRAM.get_or_init(|| {
        if let Some(dir) = std::env::var_os("GIT_EXEC_PATH").filter(|d| !d.is_empty()) {
            let git = PathBuf::from(dir).join("git");
            if git.is_file() {
                return git.into_os_string();
            }
        }
        Command::new("git")
            .arg("--exec-path")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()).join("git"))
            .filter(|p| p.is_file())
            .map(|p| p.into_os_string())
            .unwrap_or_else(|| "git".into())
    })
}

pub(crate) fn classify(args: &[&str], out: &Output) -> Error {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let msg = if stderr.is_empty() { stdout.clone() } else { stderr.clone() };
    let all = format!("{stderr}\n{stdout}");
    let cmd = args.first().copied().unwrap_or("");
    if matches!(cmd, "push" | "fetch" | "clone" | "ls-remote") {
        // a compare-and-swap lost on the remote itself: another push updated (or created) the ref between our
        // lease check and receive-pack locking it (`cannot lock ref '…': is at X but expected Y` / `reference
        // already exists`, or its lock file was held): retryable like a stale lease
        let lost_race = all.contains("[remote rejected]") && all.contains("cannot lock ref");
        if all.contains("[remote rejected]") && !lost_race {
            return Error::new(GENERAL, "remote_rejected", msg);
        }
        if lost_race
            || ["stale info", "[rejected]", "fetch first", "non-fast-forward", "atomic push failed"]
                .iter()
                .any(|p| all.contains(p))
        {
            return Error::of(
                ErrorKind::RefMoved { name: String::new(), expected: String::new(), actual: String::new() },
                "remote_moved",
                "the remote changed underneath us",
            )
            .data(serde_json::json!({ "git": msg }));
        }
        if ["Authentication failed", "Permission denied", "could not read Username"].iter().any(|n| all.contains(n)) {
            return Error::of(ErrorKind::Auth, "auth", msg);
        }
        let net = [
            "Could not read from remote",
            "unable to access",
            "does not appear to be a git repository",
            "Could not resolve host",
            "Connection refused",
        ];
        if net.iter().any(|n| all.contains(n)) {
            return Error::new(NETWORK, "network", msg);
        }
    }
    let mut said = args;
    while let ["-c", _, rest @ ..] = said {
        said = rest;
    }
    Error::of(
        ErrorKind::Git { status: out.status.code().unwrap_or(-1), stderr },
        "git",
        format!("git {}: {}", said.join(" "), msg),
    )
}

/// (type, contents) of the loose object `id` in the folder `objects`.
pub(crate) fn loose(objects: &Path, id: &str) -> Option<(String, Vec<u8>)> {
    let raw = std::fs::read(objects.join(&id[..2]).join(&id[2..])).ok()?;
    let mut data = miniz_oxide::inflate::decompress_to_vec_zlib(&raw).ok()?;
    let nul = data.iter().position(|&b| b == 0)?;
    let body = data.split_off(nul + 1);
    let (kind, size) = std::str::from_utf8(&data[..nul]).ok()?.split_once(' ')?;
    (size.parse::<usize>().ok()? == body.len()).then(|| (kind.to_string(), body))
}

pub(crate) fn object_id(kind: &str, data: &[u8]) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(format!("{kind} {}\0", data.len()).as_bytes());
    h.update(data);
    h.digest().to_string()
}

/// Writes loose objects straight into the object store (SHA-1 repositories): the journal's hot path makes several
/// objects per step, and a git process per object costs more than the step itself.
#[derive(Clone, Debug)]
pub struct Odb {
    pub(crate) dir: PathBuf,
    guard: Option<Arc<crate::safe::Guard>>,
    /// Not git objects but ordinary files with the same names: `files/`, `trees/` and `snapshots/` (commits), each
    /// holding the bare contents (the `local` journal store).
    plain: bool,
    /// The ids are SHA-256 (journal stores of a SHA-256 project; the project's own writer is SHA-1 only).
    sha256: bool,
    /// Another process may delete objects (a prune of a journal store): what was seen once is looked at again.
    volatile: bool,
}

impl Odb {
    pub fn new(objects_dir: PathBuf) -> Odb {
        Odb { dir: objects_dir, guard: None, plain: false, sha256: false, volatile: false }
    }

    /// Every object written is checked by `guard` first.
    pub(crate) fn with_guard(mut self, guard: Arc<crate::safe::Guard>) -> Odb {
        self.guard = Some(guard);
        self
    }

    /// The object writer of a journal store: loose git objects, or ordinary files when `plain`.
    pub(crate) fn of_store(dir: PathBuf, plain: bool, sha256: bool) -> Odb {
        Odb { dir, guard: None, plain, sha256, volatile: true }
    }

    /// [`Odb::new`] for a project with either kind of ids.
    pub(crate) fn of_project(objects_dir: PathBuf, sha256: bool) -> Odb {
        Odb { sha256, ..Odb::new(objects_dir) }
    }

    /// The store this writes to (see `safe::hold`).
    pub(crate) fn target(&self) -> Target {
        // only journal stores are volatile
        if self.volatile { Target::Journal { dir: self.dir.clone(), plain: self.plain } } else { Target::Project }
    }

    /// Safe mode: something is about to name what this thread holds back for this store.
    pub(crate) fn release_held(&self) -> Result<()> {
        self.guard.as_ref().map_or(Ok(()), |g| g.release_held(&self.target()))
    }

    /// Safe mode: what this thread holds back for this store is not wanted any more.
    pub(crate) fn drop_held(&self) {
        if let Some(g) = &self.guard {
            g.drop_held(&self.target());
        }
    }

    /// Safe mode: `data` may be written, also beside the objects (the steps of the `local` journal store).
    pub(crate) fn check(&self, kind: &str, data: &[u8]) -> Result<()> {
        self.guard.as_ref().map_or(Ok(()), |g| g.object(kind, data))
    }

    /// Where an object is in the folder of the store.
    fn place_of(&self, kind: &str, id: &str) -> PathBuf {
        if self.plain {
            return self.plain_place(kind, id);
        }
        PathBuf::from(&id[..2]).join(&id[2..])
    }

    pub(crate) fn is_volatile(&self) -> bool {
        self.volatile
    }

    pub(crate) fn is_plain(&self) -> bool {
        self.plain
    }

    /// The id git gives `data` as an object of type `kind`.
    pub(crate) fn id(&self, kind: &str, data: &[u8]) -> String {
        let head = format!("{kind} {}\0", data.len());
        if self.sha256 {
            use sha2::Digest;
            let mut h = sha2::Sha256::new();
            h.update(head.as_bytes());
            h.update(data);
            return h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        }
        let mut h = sha1_smol::Sha1::new();
        h.update(head.as_bytes());
        h.update(data);
        h.digest().to_string()
    }

    /// Where an object of a plain store is kept.
    pub(crate) fn plain_path(&self, kind: &str, id: &str) -> PathBuf {
        self.dir.join(self.plain_place(kind, id))
    }

    fn plain_place(&self, kind: &str, id: &str) -> PathBuf {
        let folder = match kind {
            "blob" => "files",
            "tree" => "trees",
            _ => "snapshots",
        };
        let cut = id.len().min(2);
        Path::new(folder).join(&id[..cut]).join(&id[cut..])
    }

    /// The object is here (`kind` matters only to a plain store).
    pub(crate) fn has(&self, kind: &str, id: &str) -> bool {
        if id.len() < 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        if self.plain {
            return self.plain_path(kind, id).is_file();
        }
        if self.dir.join(&id[..2]).join(&id[2..]).is_file() {
            return true;
        }
        hex20(id).is_ok_and(|b| crate::snapshot::in_a_pack(&self.dir, &b))
    }

    /// An object of a plain store.
    pub(crate) fn read_plain(&self, kind: &str, id: &str) -> Option<Vec<u8>> {
        if !self.plain || id.len() < 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        std::fs::read(self.plain_path(kind, id)).ok()
    }

    /// [`Odb::read_plain`], as long as the file is what its name says.
    pub(crate) fn read_checked(&self, kind: &str, id: &str) -> Option<Vec<u8>> {
        self.read_plain(kind, id).filter(|b| self.id(kind, b) == id)
    }

    fn write_plain(&self, kind: &str, data: &[u8]) -> Result<String> {
        let id = self.id(kind, data);
        let path = self.plain_path(kind, &id);
        if !path.is_file() {
            write_new(&path, data)?;
        }
        Ok(id)
    }

    pub fn write(&self, kind: &str, data: &[u8]) -> Result<String> {
        if let Some(g) = &self.guard {
            g.object(kind, data)?;
            let target = self.target();
            if let Some(dir) = g.hold_dir(&target, Some(self.dir.clone()))? {
                let id = self.id(kind, data);
                let file = self.place_of(kind, &id);
                if !self.dir.join(&file).exists() {
                    // in the same shape as in the store: a loose object, or an ordinary file
                    Odb { dir, guard: None, ..self.clone() }.write(kind, data)?;
                    g.held_file(&target, file);
                }
                return Ok(id);
            }
        }
        if self.plain {
            return self.write_plain(kind, data);
        }
        let mut raw = format!("{kind} {}\0", data.len()).into_bytes();
        raw.extend_from_slice(data);
        let id = if self.sha256 { self.id(kind, data) } else { sha1_smol::Sha1::from(&raw).digest().to_string() };
        let dir = self.dir.join(&id[..2]);
        let path = dir.join(&id[2..]);
        if path.exists() {
            return Ok(id);
        }
        std::fs::create_dir_all(&dir)?;
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!("tmp_obj_spruce_{}_{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        // small objects (records, commits, op-log entries) stored as they are: setting up the compressor costs more
        // than compressing them saves; git reads any zlib stream
        let data = if raw.len() <= STORED_MAX {
            zlib_stored(&raw)
        } else {
            miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1)
        };
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        // read-only, as git makes its loose objects
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o444);
        o.open(&tmp)?.write_all(&data)?;
        std::fs::rename(&tmp, &path)?;
        Ok(id)
    }

    pub fn blob(&self, data: &[u8]) -> Result<String> {
        self.write("blob", data)
    }

    /// A flat tree of regular files: (name, blob id).
    pub fn tree(&self, entries: &[(String, String)]) -> Result<String> {
        let mut sorted: Vec<&(String, String)> = entries.iter().collect();
        sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        sorted.dedup_by(|a, b| a.0 == b.0);
        let mut data = vec![];
        for (name, id) in sorted {
            data.extend_from_slice(format!("100644 {name}\0").as_bytes());
            data.extend_from_slice(&hex_bytes(id)?);
        }
        self.write("tree", &data)
    }

    /// A commit by `ident` (`Name <email>`) now.
    pub fn commit(&self, tree: &str, parents: &[String], ident: &str, msg: &str) -> Result<String> {
        let when = format!("{} +0000", chrono::Utc::now().timestamp());
        let mut s = format!("tree {tree}\n");
        let mut seen: Vec<&String> = vec![];
        for p in parents {
            if !seen.contains(&p) {
                seen.push(p);
                s.push_str(&format!("parent {p}\n"));
            }
        }
        s.push_str(&format!("author {ident} {when}\ncommitter {ident} {when}\n\n{msg}"));
        if !msg.ends_with('\n') {
            s.push('\n');
        }
        self.write("commit", s.as_bytes())
    }

    /// A commit with these author and committer lines (`Name <email> <seconds> <+hhmm>`) and the message as it is,
    /// as `git commit-tree -F -` writes it (duplicate parents dropped, no newline added).
    fn commit_exact(&self, tree: &str, parents: &[String], author: &str, committer: &str, msg: &str) -> Result<String> {
        let mut s = format!("tree {tree}\n");
        let mut seen: Vec<&String> = vec![];
        for p in parents {
            if !seen.contains(&p) {
                seen.push(p);
                s.push_str(&format!("parent {p}\n"));
            }
        }
        s.push_str(&format!("author {author}\ncommitter {committer}\n\n{msg}"));
        self.write("commit", s.as_bytes())
    }
}

/// A new file with `data`, readable by its owner only, there whole or not at all; its folders are made.
pub(crate) fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let done = o.open(&tmp).and_then(|mut f| f.write_all(data)).and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(done?)
}

/// Objects up to this size (with their header) are written uncompressed (see [`zlib_stored`]).
const STORED_MAX: usize = 2048;

/// `data` as a zlib stream of stored (uncompressed) deflate blocks.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    out.extend_from_slice(&[0x78, 0x01]);
    let mut chunks = data.chunks(0xffff).peekable();
    if chunks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(c) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let n = c.len() as u16;
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(!n).to_le_bytes());
        out.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// Characters git trims from the ends of names and emails.
fn crud(c: char) -> bool {
    c <= ' ' || matches!(c, '.' | ',' | ':' | ';' | '<' | '>' | '"' | '\\' | '\'')
}

fn is_full_id(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A full ref name `rev` may read from files: under the shared namespaces, plainly spelled.
fn fast_ref_name(name: &str) -> bool {
    ["refs/heads/", "refs/remotes/", "refs/spruce/"].iter().any(|p| name.starts_with(p))
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'+' | b'='))
        && name.split('/').all(|c| !c.is_empty() && !c.starts_with('.') && !c.ends_with(".lock"))
        && !name.contains("..")
        && !name.ends_with('.')
}

enum RefValue {
    Missing,
    Symbolic(String),
    Id(String),
}

/// A ref of the files backend: the loose file in the common git dir, then `packed-refs`. `None`: unclear.
fn read_ref(common_dir: &Path, name: &str) -> Option<RefValue> {
    match std::fs::read(common_dir.join(name)) {
        Ok(b) => {
            let s = String::from_utf8(b).ok()?;
            let s = s.trim_end();
            if let Some(t) = s.strip_prefix("ref:") {
                return Some(RefValue::Symbolic(t.trim().to_string()));
            }
            return is_full_id(s).then(|| RefValue::Id(s.to_ascii_lowercase()));
        }
        // no such file, or a directory of longer names: not a loose ref
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {}
        Err(_) if common_dir.join(name).is_dir() => {}
        Err(_) => return None,
    }
    let packed = match std::fs::read(common_dir.join("packed-refs")) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(RefValue::Missing),
        Err(_) => return None,
    };
    for line in packed.split(|&b| b == b'\n') {
        if line.len() == 41 + name.len() && line[40] == b' ' && &line[41..] == name.as_bytes() {
            let id = std::str::from_utf8(&line[..40]).ok()?;
            return is_full_id(id).then(|| RefValue::Id(id.to_ascii_lowercase()));
        }
    }
    Some(RefValue::Missing)
}

enum Kind {
    Commit,
    /// Some other type: a tag, a tree or a blob.
    Other,
    /// In a pack as a delta: its type is that of its base, not read here.
    Delta,
    /// Not in this object directory (maybe in an alternate, maybe nowhere).
    Unknown,
}

/// Whether the object `id` is a commit, from its loose file or a pack index: `None` when the files cannot tell (a
/// delta in a pack, an object of an alternate, no such object).
pub(crate) fn is_commit(objects: &Path, id: &str) -> Option<bool> {
    if !is_full_id(id) {
        return None;
    }
    match object_kind(objects, &id.to_ascii_lowercase()) {
        Kind::Commit => Some(true),
        Kind::Other => Some(false),
        Kind::Delta | Kind::Unknown => None,
    }
}

/// The type of an object, from its loose file or the pack index that lists it.
fn object_kind(objects: &Path, id: &str) -> Kind {
    if let Ok(mut f) = std::fs::File::open(objects.join(&id[..2]).join(&id[2..])) {
        let mut head = vec![0u8; 256];
        let n = f.read(&mut head).unwrap_or(0);
        head.truncate(n);
        let out = match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&head, 32) {
            Ok(v) => v,
            Err(e) => e.output,
        };
        return if out.starts_with(b"commit ") {
            Kind::Commit
        } else if out.contains(&b' ') {
            Kind::Other
        } else {
            Kind::Unknown
        };
    }
    let Ok(dir) = std::fs::read_dir(objects.join("pack")) else { return Kind::Unknown };
    let want = match hex20(id) {
        Ok(w) => w,
        Err(_) => return Kind::Unknown,
    };
    for e in dir.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "idx") {
            continue;
        }
        if let Some(offset) = pack_offset(&path, &want)
            && let Some(t) = pack_type(&path.with_extension("pack"), offset)
        {
            return match t {
                1 => Kind::Commit,
                2..=4 => Kind::Other,
                6 | 7 => Kind::Delta,
                _ => Kind::Unknown,
            };
        }
    }
    Kind::Unknown
}

/// Where an object lies in the pack of a version 2 pack index.
fn pack_offset(idx: &Path, want: &[u8; 20]) -> Option<u64> {
    let mut f = std::fs::File::open(idx).ok()?;
    let mut head = [0u8; 8 + 1024];
    f.read_exact(&mut head).ok()?;
    if head[..8] != [0xff, b't', b'O', b'c', 0, 0, 0, 2] {
        return None;
    }
    let fan = |i: usize| u32::from_be_bytes(head[8 + 4 * i..12 + 4 * i].try_into().unwrap()) as u64;
    let n = fan(255);
    let (mut lo, mut hi) = (if want[0] == 0 { 0 } else { fan(want[0] as usize - 1) }, fan(want[0] as usize));
    let mut buf = [0u8; 20];
    while lo < hi {
        let mid = (lo + hi) / 2;
        f.seek(SeekFrom::Start(1032 + 20 * mid)).ok()?;
        f.read_exact(&mut buf).ok()?;
        match buf.cmp(want) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let mut o = [0u8; 4];
                f.seek(SeekFrom::Start(1032 + 24 * n + 4 * mid)).ok()?;
                f.read_exact(&mut o).ok()?;
                let o = u32::from_be_bytes(o);
                if o & 0x8000_0000 == 0 {
                    return Some(o as u64);
                }
                let mut l = [0u8; 8];
                f.seek(SeekFrom::Start(1032 + 28 * n + 8 * (o & 0x7fff_ffff) as u64)).ok()?;
                f.read_exact(&mut l).ok()?;
                return Some(u64::from_be_bytes(l));
            }
        }
    }
    None
}

/// The type number in an object header of a pack.
fn pack_type(pack: &Path, offset: u64) -> Option<u8> {
    let mut f = std::fs::File::open(pack).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut b = [0u8; 1];
    f.read_exact(&mut b).ok()?;
    Some((b[0] >> 4) & 7)
}

/// The bytes of an object id of either format.
fn hex_bytes(id: &str) -> Result<Vec<u8>> {
    if id.len() != 64 {
        return hex20(id).map(|b| b.to_vec());
    }
    (0..32)
        .map(|i| id.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect::<Option<Vec<u8>>>()
        .ok_or_else(|| Error::new(GENERAL, "bad_object_id", format!("not an object id: {id}")))
}

fn hex20(id: &str) -> Result<[u8; 20]> {
    let bad = || Error::new(GENERAL, "bad_object_id", format!("not a SHA-1 object id: {id}"));
    if id.len() != 40 {
        return Err(bad());
    }
    let mut out = [0u8; 20];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&id[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(out)
}

/// Reads refs and loose objects straight from the files of a git directory, without starting git: the journal's
/// hot path reads its tip and HEAD on every step. Only SHA-1 repositories with files refs (the caller checks the
/// object format). Every answer is `None` when it cannot be read this way (reftable, a packed object, replace refs,
/// a per-worktree or symbolic ref it cannot follow): the caller then asks git, which gives the same answer.
pub(crate) struct Files<'a> {
    /// The worktree's git directory (its `HEAD`).
    git_dir: &'a std::path::Path,
    /// The common git directory (shared refs, `packed-refs`, objects).
    common_dir: &'a std::path::Path,
}

impl<'a> Files<'a> {
    /// A reader for the repository, `None` when git would resolve names in a way the files alone do not tell.
    pub(crate) fn new(
        git_dir: &'a std::path::Path,
        common_dir: &'a std::path::Path,
        envs: &[(String, String)],
    ) -> Option<Self> {
        // these change where objects come from or what a name means
        const ENV: [&str; 5] =
            ["GIT_REPLACE_REF_BASE", "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE", "GIT_DIR", "GIT_COMMON_DIR"];
        if ENV.iter().any(|k| std::env::var_os(k).is_some() || envs.iter().any(|(e, _)| e == k)) {
            return None;
        }
        if common_dir.join("reftable").exists() {
            return None;
        }
        let f = Files { git_dir, common_dir };
        // replace refs swap objects for others when git reads them
        let replace = common_dir.join("refs/replace");
        if std::fs::read_dir(&replace).map(|mut d| d.next().is_some()).unwrap_or(replace.exists()) {
            return None;
        }
        if f.packed_refs()?.lines().any(|l| l.split(' ').nth(1).is_some_and(|n| n.starts_with("refs/replace/"))) {
            return None;
        }
        Some(f)
    }

    /// `packed-refs` as it is now (empty when there is none); `None` when it cannot be read. Never kept: a
    /// `pack-refs` between two reads moves refs from loose files into it, and a copy read before would miss them.
    fn packed_refs(&self) -> Option<String> {
        match std::fs::read_to_string(self.common_dir.join("packed-refs")) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
            Err(_) => None,
        }
    }

    /// The object id a ref names (`HEAD` or `refs/...`), symbolic refs followed: `Some(None)` when there is no such
    /// ref (an unborn branch), `None` when the files cannot tell.
    pub(crate) fn ref_id(&self, name: &str) -> Option<Option<String>> {
        let mut name = name.to_string();
        for _ in 0..5 {
            let per_worktree = ["refs/worktree/", "refs/bisect/", "refs/rewritten/"];
            let path = if name == "HEAD" {
                self.git_dir.join("HEAD")
            } else if name.starts_with("refs/") && !per_worktree.iter().any(|p| name.starts_with(p)) {
                if name.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
                    return None;
                }
                self.common_dir.join(&name)
            } else {
                return None;
            };
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                // git reads the loose ref first, then packed-refs (pack-refs writes that before it deletes loose
                // ones): the same order sees every ref
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && name != "HEAD" => {
                    for (id, n) in packed_lines(&self.packed_refs()?)? {
                        if n == name {
                            return Some(Some(id.to_string()));
                        }
                    }
                    return Some(None);
                }
                Err(_) => return None,
            };
            let text = text.trim_end_matches('\n');
            if let Some(target) = text.strip_prefix("ref: ") {
                name = target.trim().to_string();
                continue;
            }
            return is_sha1(text).then(|| Some(text.to_string()));
        }
        None
    }

    /// `git update-ref -m <msg> <name> <new> <old>` (`old` `None`: the ref must not exist) in this process, for a
    /// plain ref of the files backend: `<name>.lock` is created exclusively (waiting for another writer's lock up to
    /// `core.filesRefLockTimeout`, 100 ms, as git does), the old value checked against the loose file or
    /// `packed-refs`, the new one written and renamed into place. The reflog is appended only when git would
    /// (`core.logAllRefUpdates = always`, or the ref has a log already). `Some(Err)`: the ref is not at `old` or
    /// another writer holds it (as git fails); `None`: left to git (a symbolic ref, a name clash with a folder, a
    /// shared repository, a reflog without a known committer, a file that cannot be written).
    pub(crate) fn update_ref(
        &self,
        git: &Git,
        name: &str,
        new: &str,
        old: Option<&str>,
        msg: &str,
    ) -> Option<Result<()>> {
        if !fast_ref_name(name) || !is_sha1(new) || old.is_some_and(|o| !is_sha1(o)) {
            return None;
        }
        let config = git.config_cached()?;
        let get = |k: &str| config.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str());
        if get("core.sharedrepository").is_some()
            || get("core.fsync").is_some()
            || get("core.fsyncobjectfiles").is_some()
        {
            return None;
        }
        let timeout = match get("core.filesreflocktimeout") {
            None => 100,
            Some(v) => v.trim().parse::<i64>().ok().filter(|&t| t >= 0)?,
        };
        let path = self.common_dir.join(name);
        let lock = self.common_dir.join(format!("{name}.lock"));
        std::fs::create_dir_all(lock.parent()?).ok()?;
        let start = std::time::Instant::now();
        let mut pause = std::time::Duration::from_millis(1);
        let mut file = loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(f) => break f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let waited = start.elapsed();
                    let limit = std::time::Duration::from_millis(timeout as u64);
                    if waited >= limit {
                        return Some(Err(Error::new(
                            GENERAL,
                            "git",
                            format!("cannot lock ref '{name}': unable to create '{}': File exists", lock.display()),
                        )));
                    }
                    std::thread::sleep(pause.min(limit - waited));
                    pause = (pause * 2).min(std::time::Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        };
        // the lock goes away with every way out but the rename
        struct Held<'a>(&'a Path, bool);
        impl Drop for Held<'_> {
            fn drop(&mut self) {
                if !self.1 {
                    let _ = std::fs::remove_file(self.0);
                }
            }
        }
        let mut held = Held(&lock, false);
        let current = match std::fs::read(&path) {
            Ok(b) => {
                let t = String::from_utf8(b).ok()?;
                let t = t.trim_end_matches('\n');
                if !is_sha1(t) {
                    return None;
                }
                Some(t.to_string())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                packed_lines(&self.packed_refs()?)?.into_iter().find(|(_, n)| *n == name).map(|(id, _)| id.to_string())
            }
            Err(_) => return None,
        };
        if current.as_deref() != old {
            let msg = match (&current, old) {
                (Some(c), Some(o)) => format!("cannot lock ref '{name}': is at {c} but expected {o}"),
                (Some(_), None) => format!("cannot lock ref '{name}': reference already exists"),
                (None, _) => format!("cannot lock ref '{name}': unable to resolve reference '{name}'"),
            };
            return Some(Err(Error::new(GENERAL, "git", msg)));
        }
        file.write_all(format!("{new}\n").as_bytes()).ok()?;
        drop(file);
        let log = self.common_dir.join("logs").join(name);
        let always = get("core.logallrefupdates").is_some_and(|v| v.eq_ignore_ascii_case("always"));
        if always || log.is_file() {
            let (_, committer) = git.env_idents()?;
            let now = chrono::Local::now();
            let line = format!(
                "{} {new} {committer} {} {}\t{msg}\n",
                old.unwrap_or("0000000000000000000000000000000000000000"),
                now.timestamp(),
                now.format("%z")
            );
            std::fs::create_dir_all(log.parent()?).ok()?;
            let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&log).ok()?;
            f.write_all(line.as_bytes()).ok()?;
        }
        std::fs::rename(&lock, &path).ok()?;
        held.1 = true;
        Some(Ok(()))
    }

    /// A loose object's content, if it is of `kind`.
    pub(crate) fn object(&self, id: &str, kind: &str) -> Option<Vec<u8>> {
        if !is_sha1(id) {
            return None;
        }
        loose(&self.common_dir.join("objects"), id).filter(|(k, _)| k == kind).map(|(_, body)| body)
    }

    /// The tree and the parents of a loose commit.
    pub(crate) fn commit_links(&self, commit: &str) -> Option<(String, Vec<String>)> {
        let body = self.object(commit, "commit")?;
        let mut lines = body.split(|&b| b == b'\n');
        let tree = std::str::from_utf8(lines.next()?.strip_prefix(b"tree ")?).ok()?;
        if !is_sha1(tree) {
            return None;
        }
        let mut parents = vec![];
        for l in lines {
            let Some(p) = l.strip_prefix(b"parent ") else { break };
            let p = std::str::from_utf8(p).ok()?;
            if !is_sha1(p) {
                return None;
            }
            parents.push(p.to_string());
        }
        Some((tree.to_string(), parents))
    }

    /// Every ref under `prefix` (`refs/...`, ending in `/`) with its id, from the loose files and `packed-refs`
    /// (a loose one wins). `None` when the files cannot tell (a symbolic ref, an unreadable file).
    pub(crate) fn refs_under(&self, prefix: &str) -> Option<std::collections::BTreeMap<String, String>> {
        fn walk(dir: &Path, name: &str, found: &mut std::collections::BTreeMap<String, String>) -> Option<()> {
            let entries = match std::fs::read_dir(dir) {
                Ok(d) => d,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(()),
                Err(_) => return None,
            };
            for e in entries {
                let e = e.ok()?;
                let file = e.file_name().into_string().ok()?;
                // a lock or a temporary file of a writer: not a ref (git skips these too)
                if file.starts_with('.') || file.ends_with(".lock") {
                    continue;
                }
                let path = e.path();
                let full = format!("{name}{file}");
                if e.file_type().ok()?.is_dir() {
                    walk(&path, &format!("{full}/"), found)?;
                    continue;
                }
                let text = match std::fs::read_to_string(&path) {
                    Ok(t) => t,
                    // deleted meanwhile
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return None,
                };
                let id = text.trim_end_matches('\n');
                if !is_sha1(id) {
                    return None;
                }
                found.insert(full, id.to_string());
            }
            Some(())
        }
        // the loose files first, then `packed-refs`, as in `ref_id`: a ref packed meanwhile is in one of them
        let mut found = std::collections::BTreeMap::new();
        walk(&self.common_dir.join(prefix), prefix, &mut found)?;
        for (id, name) in packed_lines(&self.packed_refs()?)? {
            if name.starts_with(prefix) {
                found.entry(name.to_string()).or_insert_with(|| id.to_string());
            }
        }
        Some(found)
    }

    /// The tree of a loose commit.
    pub(crate) fn commit_tree(&self, commit: &str) -> Option<String> {
        let body = self.object(commit, "commit")?;
        let line = body.split(|&b| b == b'\n').next()?;
        let id = std::str::from_utf8(line.strip_prefix(b"tree ")?).ok()?;
        is_sha1(id).then(|| id.to_string())
    }

    /// The blob `name` in a loose tree: `Some(None)` when the tree has no such entry.
    pub(crate) fn tree_blob(&self, tree: &str, name: &str) -> Option<Option<String>> {
        let body = self.object(tree, "tree")?;
        let mut rest = &body[..];
        while !rest.is_empty() {
            let sp = rest.iter().position(|&b| b == b' ')?;
            let nul = rest.iter().position(|&b| b == 0)?;
            let id = rest.get(nul + 1..nul + 21)?;
            if &rest[sp + 1..nul] == name.as_bytes() {
                // a blob (a file or a link); anything else (a folder, a submodule) is left to git
                let mode = &rest[..sp];
                if !matches!(mode, b"100644" | b"100755" | b"120000") {
                    return None;
                }
                return Some(Some(id.iter().map(|b| format!("{b:02x}")).collect()));
            }
            rest = &rest[nul + 21..];
        }
        Some(None)
    }
}

/// The `(id, name)` of every ref line of `packed-refs` (comments and peeled `^` lines skipped). `None` when a line
/// is not `<SHA-1> <name>`: a SHA-256 repository (64-digit ids) or a file the reader does not understand, which git
/// is asked about instead. Every id is checked, not only those of the refs looked for: a name cut out of a longer
/// id would never match and the ref would look absent.
fn packed_lines(text: &str) -> Option<Vec<(&str, &str)>> {
    let mut out = vec![];
    for l in text.lines() {
        if l.starts_with(['#', '^']) || l.is_empty() {
            continue;
        }
        let (id, name) = l.split_once(' ')?;
        if !is_sha1(id) {
            return None;
        }
        out.push((id, name));
    }
    Some(out)
}

fn is_sha1(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `ETXTBSY`, the same number on Linux and macOS.
const TEXT_FILE_BUSY: i32 = 26;

/// Spawns `c`, again a few times while the program is "text file busy": on Linux a program
/// file that was just written can still be open for writing in a child another thread
/// forked meanwhile (it closes on that child's exec), and exec refuses it for that moment.
pub(crate) fn spawn(c: &mut Command) -> std::io::Result<std::process::Child> {
    let mut wait = std::time::Duration::from_millis(1);
    for _ in 0..12 {
        match c.spawn() {
            Err(e) if e.raw_os_error() == Some(TEXT_FILE_BUSY) => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(std::time::Duration::from_millis(100));
            }
            other => return other,
        }
    }
    c.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_zlib_streams_inflate_to_their_data() {
        for n in [0usize, 1, 100, 2048, 70_000, 140_000] {
            let data: Vec<u8> = (0..n).map(|i| (i * 7 % 251) as u8).collect();
            assert_eq!(miniz_oxide::inflate::decompress_to_vec_zlib(&zlib_stored(&data)).unwrap(), data, "{n}");
        }
    }

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn a_ref_packed_after_the_reader_was_made_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let id = git(dir, &["rev-parse", "HEAD"]);
        git(dir, &["update-ref", "refs/spruce/journal/s", &id]);
        git(dir, &["pack-refs", "--all"]); // packed-refs exists, with an older set of refs
        git(dir, &["update-ref", "refs/spruce/journal/t", &id]);
        let gd = dir.join(".git");
        let files = Files::new(&gd, &gd, &[]).unwrap();
        assert_eq!(files.ref_id("refs/spruce/journal/t"), Some(Some(id.clone())));
        // another process packs the ref (writes packed-refs, deletes the loose file) while the reader lives
        git(dir, &["pack-refs", "--all"]);
        assert!(!gd.join("refs/spruce/journal/t").exists());
        assert_eq!(files.ref_id("refs/spruce/journal/t"), Some(Some(id.clone())));
        assert_eq!(files.ref_id("refs/spruce/journal/none"), Some(None));
        assert_eq!(files.ref_id("HEAD"), Some(Some(id)));
    }

    #[test]
    fn packed_sha256_refs_are_left_to_git() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main", "--object-format=sha256"]);
        git(dir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let id = git(dir, &["rev-parse", "HEAD"]);
        assert_eq!(id.len(), 64);
        git(dir, &["update-ref", "refs/spruce/journal/s", &id]);
        let gd = dir.join(".git");
        let files = Files::new(&gd, &gd, &[]).unwrap();
        // loose: the id is not SHA-1, so the files do not answer
        assert_eq!(files.ref_id("refs/spruce/journal/s"), None);
        assert_eq!(files.refs_under("refs/spruce/journal/"), None);
        git(dir, &["pack-refs", "--all"]);
        assert!(!gd.join("refs/spruce/journal/s").exists());
        // packed: neither "no such ref" nor an empty list, which would hide the ref from the caller
        assert_eq!(files.ref_id("refs/spruce/journal/s"), None);
        assert_eq!(files.ref_id("refs/spruce/journal/none"), None);
        assert_eq!(files.refs_under("refs/spruce/journal/"), None);
        assert_eq!(files.refs_under("refs/other/"), None);
    }

    #[test]
    fn packed_sha1_refs_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let id = git(dir, &["rev-parse", "HEAD"]);
        git(dir, &["update-ref", "refs/spruce/journal/a", &id]);
        git(dir, &["tag", "-a", "-m", "t", "v1"]); // a peeled `^` line in packed-refs
        git(dir, &["pack-refs", "--all"]);
        git(dir, &["update-ref", "refs/spruce/journal/b", &id]);
        let gd = dir.join(".git");
        let files = Files::new(&gd, &gd, &[]).unwrap();
        let got = files.refs_under("refs/spruce/journal/").unwrap();
        let want: Vec<(String, String)> =
            git(dir, &["for-each-ref", "--format=%(refname) %(objectname)", "refs/spruce/journal/"])
                .lines()
                .map(|l| {
                    let (n, i) = l.split_once(' ').unwrap();
                    (n.to_string(), i.to_string())
                })
                .collect();
        assert_eq!(got.into_iter().collect::<Vec<_>>(), want);
        assert_eq!(files.ref_id("refs/spruce/journal/a"), Some(Some(id)));
        assert_eq!(files.ref_id("refs/spruce/journal/none"), Some(None));
    }
}
