use crate::config::Config;
use crate::error::{Error, ErrorKind, NETWORK, Result, USAGE};
use crate::git::Git;
use crate::record_sync::Scope;
use std::path::{Path, PathBuf};

/// Environment for git commands from the options: the caller's extras, then the identity.
pub(crate) fn base_env(opts: &Options) -> Vec<(String, String)> {
    let mut env = opts.git_env.clone();
    if let Some(i) = &opts.identity {
        for k in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
            env.push((k.into(), i.name.clone()));
        }
        for k in ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
            env.push((k.into(), i.email.clone()));
        }
        let mut cfg = vec![("user.name", i.name.clone()), ("user.email", i.email.clone())];
        if let Some(key) = &i.signing_key {
            cfg.push(("user.signingkey", key.clone()));
            cfg.push(("commit.gpgsign", "true".into()));
        }
        // GIT_CONFIG_COUNT/KEY/VALUE: per-command config, no files touched
        let start =
            env.iter().find(|(k, _)| k == "GIT_CONFIG_COUNT").and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(0);
        env.retain(|(k, _)| k != "GIT_CONFIG_COUNT");
        for (n, (k, v)) in cfg.iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{}", start + n), k.to_string()));
            env.push((format!("GIT_CONFIG_VALUE_{}", start + n), v.clone()));
        }
        env.push(("GIT_CONFIG_COUNT".into(), (start + cfg.len()).to_string()));
    }
    env
}

pub struct Repo {
    pub git: Git,
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub remote: String,
    /// Name of the main branch (`main`).
    pub main: String,
    /// Where main lives: on the remote (spruce's own model) or as a local branch.
    pub main_mode: MainMode,
    pub config: Config,
    /// Where relative path arguments are resolved from (the caller's directory, or the root).
    pub cwd: PathBuf,
    pub opts: Options,
    /// The repository's object ids are SHA-256.
    pub(crate) sha256: bool,
    /// Direct object writer (SHA-1 repositories without object-directory overrides), else `None`.
    pub odb: Option<crate::git::Odb>,
    ident: std::sync::OnceLock<String>,
    /// Ref changes of the operation running now (see [`Repo::op`]); `None` outside an operation.
    pub(crate) recorder: std::sync::Mutex<Option<Vec<crate::oplog::RefChange>>>,
    /// The remote found configured during the operation running now (`has_remote` asks git once per operation).
    pub(crate) remote_seen: std::sync::Mutex<Option<String>>,
    /// Safe mode (see `safe.rs`): what checks everything written or published; `None`: off.
    pub(crate) guard: Option<std::sync::Arc<crate::safe::Guard>>,
    /// Failed exchanges with the journal repository, for [`Repo::take_journal_warnings`].
    journal_warnings: std::sync::Mutex<Vec<String>>,
    /// See [`Repo::completing`].
    completing: bool,
    /// Whether this clone keeps its records to itself (see [`crate::records`]).
    pub(crate) records: crate::records::State,
    /// Who set `journal.push`, as it was when the repository was opened.
    pub(crate) push_choice: crate::config::PushChoice,
    /// Publications running now, by thread: how deep, and what is known of the destination (see `visibility.rs`).
    pub(crate) publications: std::sync::Mutex<
        std::collections::HashMap<std::thread::ThreadId, (usize, Option<crate::visibility::Destination>)>,
    >,
    /// For [`Repo::take_publication_notices`].
    pub(crate) notices: std::sync::Mutex<Vec<String>>,
    /// For [`Repo::last_publication`].
    pub(crate) published: std::sync::Mutex<Option<serde_json::Value>>,
}

/// Who acts: written as author and committer of every commit spruce makes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
    /// A git signing key (`user.signingkey`); commits are signed when set.
    pub signing_key: Option<String>,
}

/// Where main lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Main {
    /// `"<remote>/<branch>"`, e.g. `origin/main`: main exists only on the remote; merges push it there, the local
    /// `main` branch is removed once it holds nothing new.
    Remote(String),
    /// A local branch, e.g. `main`: merges move it with a local compare-and-swap; fetch never moves it,
    /// `leave_main` never deletes it. Works without any remote; with one, task branches and metadata are still
    /// pushed there (main is not).
    Local(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainMode {
    Remote,
    Local,
}

/// What journals are pushed with the branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalPush {
    None,
    Metadata,
    All,
}

impl JournalPush {
    pub fn as_str(self) -> &'static str {
        match self {
            JournalPush::None => "none",
            JournalPush::Metadata => "metadata",
            JournalPush::All => "all",
        }
    }
}

/// How a program opens a repository. Nothing is read from the process: no current directory, no
/// environment variables. `None` fields fall back to the repository's own git and spruce config.
#[derive(Clone, Debug)]
pub struct Options {
    /// Author and committer; `None`: git's `user.name` / `user.email`.
    pub identity: Option<Identity>,
    /// Extra environment for every git command, e.g. `GIT_SSH_COMMAND`.
    pub git_env: Vec<(String, String)>,
    /// Journal push policy; `None`: `journal.push` of the personal config, else of `.spruce/config.toml`, else by who
    /// can read the destination: `all` for a private repository, `metadata` for any other (the CLI does this).
    pub journal_push: Option<JournalPush>,
    /// Where main lives; `None`: `main = "remote" | "local"` from `.spruce/config.toml` (default remote), with the
    /// names from git config `spruce.remote` / `spruce.main` (default `origin`, `main`).
    pub main: Option<Main>,
    /// Directory relative path arguments are relative to; `None`: the worktree root.
    pub cwd: Option<PathBuf>,
    /// Name written as the agent of journal events that operations record themselves (restore, undo);
    /// `None`: `user`.
    pub agent: Option<String>,
    /// Keep spruce's records local: only code (`refs/heads/*`) goes to the remote. Task metadata (with `review.toml`,
    /// `pr.toml`), marks, locks and journals are written to local refs and never pushed, and fetches do not touch them.
    /// Another handle or command in this clone that shares its records keeps them too and does not send them by itself.
    /// `records = "local"` in the config does the same whatever is said here (see [`crate::records`]). For a program that
    /// keeps its own records (CM) or a clone of someone else's repository.
    pub local_records: bool,
}

impl Default for Options {
    /// The library default: nothing is pushed from the journal unless asked.
    fn default() -> Self {
        Options {
            identity: None,
            git_env: vec![],
            journal_push: Some(JournalPush::None),
            main: None,
            cwd: None,
            agent: None,
            local_records: false,
        }
    }
}

impl Options {
    /// Everything from the repository's config, as the CLI does.
    pub fn from_config() -> Self {
        Options { journal_push: None, ..Options::default() }
    }

    /// Turn safe mode on, whatever the config says (see `safe.rs`). It is an entry of `git_env` ([`safe::ENV`]), so
    /// it reaches every repository opened with these options and the processes git and spruce start.
    ///
    /// [`safe::ENV`]: crate::safe::ENV
    pub fn safe(mut self) -> Self {
        if !crate::safe::asked(&self.git_env) {
            self.git_env.push((crate::safe::ENV.into(), "1".into()));
        }
        self
    }
}

/// One ref change in an atomic push. `src: None` deletes; `expect: None` requires the ref to be absent.
pub struct RefUpdate {
    pub src: Option<String>,
    pub dst: String,
    pub expect: Option<String>,
}

impl RefUpdate {
    fn copy(&self) -> RefUpdate {
        RefUpdate { src: self.src.clone(), dst: self.dst.clone(), expect: self.expect.clone() }
    }
}

impl Repo {
    /// Open the repository that contains `path` (any directory inside a worktree).
    ///
    /// Where the repository is and its config are read from its files when they tell for sure (`gitfiles`), else
    /// asked from git (`rev-parse`, `config -l`). What git said is kept in process memory: a second open of the same
    /// path with the same git environment starts no git process. The config is read again
    /// when one of its files changes (size, times or inode: the repository's, the worktree's, the global and the
    /// system one), and never kept when it includes other files. `.spruce/config.toml` is read every time.
    /// Refspecs of records that `spruce init` or `clone` up to 0.9.2 wrote are taken out of `remote.<name>.fetch` here:
    /// with them a plain `git fetch --prune` deletes records the remote has not got yet. With `records = "local"` in either
    /// spruce config those of journals too.
    ///
    /// Safe mode is on when the options ([`Options::safe`]) or either config file turn it on; a policy that cannot be
    /// read is an error.
    pub fn open(path: &Path, opts: Options) -> Result<Repo> {
        let mut opts = opts;
        let env = base_env(&opts);
        let key = open_key(path, &env);
        let forced = crate::journal::git_reads_forced();
        let known = if forced { None } else { opened_cache().lock().ok().and_then(|c| c.get(&key).cloned()) };
        let known = known.filter(|o| path.is_dir() && Stamp::of(&o.root.join(".git")) == o.dotgit);
        let mut config_kept = known.as_ref().and_then(|o| o.config.clone()).filter(|c| c.fresh());
        // where the repository is and its config: from the kept answer, else from the files when they tell (no
        // process), else from git
        let files = if config_kept.is_some() { None } else { crate::gitfiles::open(path, &env) };
        let (root, git_dir, common_dir, format, files_config) = match (files, &known) {
            (Some(f), _) => (f.root, f.git_dir, f.common_dir, f.format, Some(f.config)),
            (None, Some(o)) => (o.root.clone(), o.git_dir.clone(), o.common_dir.clone(), o.format.clone(), None),
            (None, None) => {
                let g = Git::with_envs(path, env.clone());
                let out = g
                    .run(&[
                        "rev-parse",
                        "--path-format=absolute",
                        "--show-toplevel",
                        "--absolute-git-dir",
                        "--git-common-dir",
                        "--show-object-format",
                    ])
                    .map_err(|_| {
                        Error::new(USAGE, "not_a_repo", "not inside a git repository")
                            .next("spruce init --create-remote ../<name>.git")
                            .next("spruce clone <url>")
                    })?;
                let mut lines = out.lines();
                let root = PathBuf::from(lines.next().unwrap_or_default());
                let git_dir = PathBuf::from(lines.next().unwrap_or_default());
                let common_dir = PathBuf::from(lines.next().unwrap_or_default());
                let format = lines.next().unwrap_or_default().to_string();
                (root, git_dir, common_dir, format, None)
            }
        };
        let overridden = opts.git_env.iter().any(|(k, _)| k == "GIT_OBJECT_DIRECTORY" || k == "GIT_INDEX_FILE");
        let odb = (format == "sha1" && !overridden).then(|| crate::git::Odb::new(common_dir.join("objects")));
        let mut git = Git::with_envs(&root, env);
        if let Some(o) = &odb {
            if config_kept.is_none() && files_config.is_none() && !root.as_os_str().is_empty() {
                config_kept = read_config(&git, &root, &git_dir, &common_dir);
            }
            let config = config_kept.as_ref().map(|c| c.list.clone()).or(files_config);
            let fast = crate::git::Fast::new(o.clone(), git_dir.clone(), common_dir.clone(), config);
            git = git.with_fast(fast);
        }
        if !forced && !root.as_os_str().is_empty() {
            let entry = Opened {
                dotgit: Stamp::of(&root.join(".git")),
                root: root.clone(),
                git_dir: git_dir.clone(),
                common_dir: common_dir.clone(),
                format: format.clone(),
                config: config_kept.filter(|c| c.cacheable),
            };
            if let Ok(mut c) = opened_cache().lock() {
                // bounded: a long-lived process opening many repositories forgets them all now and then
                if c.len() >= 256 {
                    c.clear();
                }
                c.insert(key, entry);
            }
        }
        // with a fast handle the whole config is read once (it also tells `meta::write` about signing)
        let cfg = |k: &str, d: &str| git.config_get(k).filter(|s| !s.is_empty()).unwrap_or_else(|| d.into());
        let mut config = Config::load_with(&root, &common_dir, crate::safe::asked(&opts.git_env))?;
        let (remote, main, main_mode) = match &opts.main {
            Some(Main::Remote(rm)) => {
                let (r, m) = rm.split_once('/').ok_or_else(|| {
                    Error::new(USAGE, "bad_main", format!("Main::Remote wants \"<remote>/<branch>\", got \"{rm}\""))
                })?;
                (r.to_string(), m.to_string(), MainMode::Remote)
            }
            Some(Main::Local(m)) => (cfg("spruce.remote", "origin"), m.clone(), MainMode::Local),
            None => {
                let mode = match config.main.as_str() {
                    "local" => MainMode::Local,
                    "remote" | "" => MainMode::Remote,
                    other => {
                        return Err(Error::new(
                            USAGE,
                            "bad_config",
                            format!("main = \"{other}\" in .spruce/config.toml: use \"remote\" or \"local\""),
                        ));
                    }
                };
                (cfg("spruce.remote", "origin"), cfg("spruce.main", "main"), mode)
            }
        };
        config.main = match main_mode {
            MainMode::Local => "local".into(),
            MainMode::Remote => "remote".into(),
        };
        if let Some(p) = opts.journal_push {
            config.journal.push = p.as_str().into();
        }
        let push_choice = crate::config::PushChoice {
            loaded: config.journal.push.clone(),
            ..crate::config::PushChoice::read(&root, &common_dir)
        };
        let records = crate::records::State::read(&config, &common_dir)?;
        let cwd = opts.cwd.clone().unwrap_or_else(|| root.clone());
        let mut git = git.with_timeout(config.git.timeout());
        let (mut odb, mut guard) = (odb, None);
        if config.safe {
            let policy = crate::safe::Policy::from_config(&config)?;
            let g = std::sync::Arc::new(crate::safe::Guard::new(policy, &common_dir, true));
            // processes started from here (merge drivers, agents, hooks) and repositories opened like this one follow
            if !crate::safe::asked(&opts.git_env) {
                opts = opts.safe();
                git = git.with_same_env(crate::safe::ENV, "1");
            }
            git = git.with_guard(g.clone());
            odb = odb.map(|o| o.with_guard(g.clone()));
            guard = Some(g);
        }
        let repo = Repo {
            git,
            root,
            git_dir,
            common_dir,
            remote,
            main,
            main_mode,
            config,
            cwd,
            opts,
            sha256: format == "sha256",
            odb,
            ident: std::sync::OnceLock::new(),
            recorder: std::sync::Mutex::new(None),
            remote_seen: std::sync::Mutex::new(None),
            guard,
            journal_warnings: std::sync::Mutex::new(vec![]),
            completing: false,
            records,
            push_choice,
            publications: Default::default(),
            notices: Default::default(),
            published: Default::default(),
        };
        // before anything is said or written here: a plain `git fetch --prune` must not delete records any more
        crate::records::stop_mirroring(&repo);
        Ok(repo)
    }

    /// The git database `dir` of a journal store (`journal.mode = "remote"`), opened as a repository whose journals
    /// are in its own refs. No git process, and nothing in the environment can lead its git elsewhere.
    /// Safe mode on in the project is on there: `odb` (see [`Repo::guarded`]) and its git have the project's guard.
    pub(crate) fn journal_repo(&self, dir: &Path, odb: &crate::git::Odb) -> Repo {
        let mut git = Git::with_envs(dir, self.git.envs().to_vec()).only_in(dir);
        if let Some(g) = &self.guard {
            git = git.with_guard(g.clone());
        }
        if !self.sha256 {
            // of the project's config, only how the files of a ref are written matters there
            let keep = ["core.fsync", "core.fsyncobjectfiles", "core.filesreflocktimeout"];
            let config = self.git.config_cached().unwrap_or_default().iter();
            let config = config.filter(|(k, _)| keep.contains(&k.to_ascii_lowercase().as_str())).cloned().collect();
            let fast = crate::git::Fast::with_config(odb.clone(), dir.to_path_buf(), dir.to_path_buf(), config);
            git = git.with_fast(fast);
        }
        let mut config = self.config.clone();
        config.journal.mode = crate::journal_store::NORMAL.into();
        config.journal.remote = None;
        Repo {
            git: git.with_timeout(self.config.git.timeout()),
            root: dir.to_path_buf(),
            git_dir: dir.to_path_buf(),
            common_dir: dir.to_path_buf(),
            remote: "journal".into(),
            main: self.main.clone(),
            main_mode: MainMode::Local,
            config,
            cwd: dir.to_path_buf(),
            opts: self.opts.clone(),
            sha256: self.sha256,
            odb: (!self.sha256).then(|| odb.clone()),
            ident: std::sync::OnceLock::new(),
            recorder: std::sync::Mutex::new(None),
            remote_seen: std::sync::Mutex::new(None),
            guard: self.guard.clone(),
            journal_warnings: std::sync::Mutex::new(vec![]),
            completing: self.completing,
            records: Default::default(),
            push_choice: self.push_choice.clone(),
            publications: Default::default(),
            notices: Default::default(),
            published: Default::default(),
        }
    }

    /// This repository for looking at what an operation would make: its objects go to `q` and are gone with it. Nothing
    /// may be done with it that moves a ref.
    pub(crate) fn aside(&self, q: &crate::safe::quarantine::Quarantine) -> Repo {
        Repo {
            git: q.git().clone(),
            root: self.root.clone(),
            git_dir: self.git_dir.clone(),
            common_dir: self.common_dir.clone(),
            remote: self.remote.clone(),
            main: self.main.clone(),
            main_mode: self.main_mode,
            config: self.config.clone(),
            cwd: self.cwd.clone(),
            opts: self.opts.clone(),
            sha256: self.sha256,
            odb: None,
            ident: std::sync::OnceLock::new(),
            recorder: std::sync::Mutex::new(None),
            remote_seen: std::sync::Mutex::new(None),
            guard: self.guard.clone(),
            journal_warnings: std::sync::Mutex::new(vec![]),
            completing: self.completing,
            records: self.records.copy(),
            push_choice: self.push_choice.clone(),
            publications: Default::default(),
            notices: Default::default(),
            published: Default::default(),
        }
    }

    /// Safe mode: what `odb` writes is checked as the project's objects are.
    pub(crate) fn guarded(&self, odb: crate::git::Odb) -> crate::git::Odb {
        match &self.guard {
            Some(g) => odb.with_guard(g.clone()),
            None => odb,
        }
    }

    /// This handle only completes journals: a step for a session that has none is refused (`unknown_session`). For
    /// what comes later than the agent's own steps, when the session may have been pruned meanwhile: it does not come
    /// back.
    pub fn completing(mut self) -> Repo {
        self.completing = true;
        self
    }

    /// See [`Repo::completing`].
    pub(crate) fn completes(&self) -> bool {
        self.completing
    }

    /// Whether a step may be added to a session (`there`: it has steps); see [`Repo::completing`].
    pub(crate) fn check_completing(&self, session: &str, there: bool) -> Result<()> {
        if self.completing && !there {
            return Err(Error::not_found("session", format!("session {session} has no journal any more")));
        }
        Ok(())
    }

    /// [`Repo::check_completing`] of a session as it is now in the active journal source.
    pub(crate) fn check_steps(&self, session: &str) -> Result<()> {
        if !self.completing {
            return Ok(());
        }
        let bare = crate::journal_store::split(session).1;
        let store = crate::journal_store::active(self)?;
        self.check_completing(bare, crate::journal_store::known(self, &store, bare))
    }

    /// Note a journal exchange that failed: the operation it was part of goes on.
    pub(crate) fn journal_warning(&self, text: String) {
        if let Ok(mut w) = self.journal_warnings.lock()
            && !w.contains(&text)
        {
            w.push(text);
        }
    }

    /// What a person should be told of the exchanges since the last call: those with the journal repository
    /// (`journal.mode = "remote"`) that failed, without secrets, and records a fetch kept (see [`crate::records`]). What was not sent is kept and sent with the next exchange.
    pub fn take_journal_warnings(&self) -> Vec<String> {
        self.journal_warnings.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default()
    }

    /// Only code goes to the remote and no fetch touches a record: asked by the program ([`Options::local_records`]) or
    /// by this clone (`records = "local"`, or what [`crate::records`] keeps back until a person decides).
    pub fn local_records(&self) -> bool {
        self.opts.local_records || self.records.kept_here()
    }

    /// The same options for another worktree of this repository (or another repository).
    pub fn open_like(&self, path: &Path) -> Result<Repo> {
        Repo::open(path, Options { cwd: None, ..self.opts.clone() })
    }

    /// Git runner in the caller's directory (for path arguments).
    pub fn cwd_git(&self) -> Git {
        self.git.at(&self.cwd)
    }

    /// Safe mode is on: secrets, unknown binary files and oversized files are refused before anything is written.
    pub fn is_safe(&self) -> bool {
        self.guard.is_some()
    }

    /// What the checks of this handle read and reused (all zero with safe mode off).
    pub fn safe_stats(&self) -> crate::safe::Stats {
        self.guard.as_ref().map(|g| g.stats()).unwrap_or_default()
    }

    /// Safe mode: start checking what is about to be written here, or published from here. In a journal's own database
    /// what is found says so.
    pub(crate) fn batch(&self) -> Option<crate::safe::Batch<'_>> {
        let mut batch = self.guard.as_ref()?.batch();
        if let crate::safe::hold::Target::Journal { dir, .. } = self.git.target() {
            // `journal-remotes/<source>/objects`
            batch.within(dir.parent().and_then(Path::file_name).map(|n| n.to_string_lossy()).as_deref());
        }
        Some(batch)
    }

    /// Check texts a caller gave (`(record, text)`) before the operation they belong to writes anything. Nothing with
    /// safe mode off.
    pub(crate) fn safe_texts(&self, what: &str, texts: &[(&str, &str)]) -> Result<()> {
        let Some(mut batch) = self.batch() else { return Ok(()) };
        for (record, text) in texts {
            batch.text(record, text);
        }
        batch.done(what)
    }

    /// [`Repo::safe_texts`] for texts that become values of a record. `names`: what the check of the whole record will
    /// call them, one for each text, so that an exception named after this refusal holds there too. It is asked only
    /// when a text is not clean: it has to read the record as it is now.
    pub(crate) fn safe_values(
        &self,
        what: &str,
        texts: &[&str],
        names: impl FnOnce() -> Result<Vec<String>>,
    ) -> Result<()> {
        let Some(g) = &self.guard else { return Ok(()) };
        if texts.iter().all(|t| g.passes(t)) {
            return Ok(());
        }
        let names = names()?;
        let named: Vec<(&str, &str)> = names.iter().map(String::as_str).zip(texts.iter().copied()).collect();
        self.safe_texts(what, &named)
    }

    /// Run an operation whose objects reach the store only when a ref is about to name them, or when it succeeds: with
    /// safe mode on, one refused at a later step leaves none behind. Operations inside it are part of it.
    pub(crate) fn holding<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let hold = crate::safe::hold::Hold::begin(self.guard.as_ref());
        let done = f()?;
        hold.keep()?;
        Ok(done)
    }

    /// [`Repo::holding`] for objects made only to be looked at: none of them is kept. Inside an operation they go the
    /// way of its own.
    pub(crate) fn looking<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let _hold = crate::safe::hold::Hold::begin(self.guard.as_ref());
        f()
    }

    /// Safe mode: this set of refs could be pushed now ([`Repo::push`] looks again), asked before an operation does
    /// what comes before its push. The network being away is not the answer to that question.
    pub(crate) fn check_push(&self, updates: &[RefUpdate]) -> Result<()> {
        crate::safe::only_refusal(self.check_publish(updates)).map(|_| ())
    }

    fn check_publish(&self, updates: &[RefUpdate]) -> Result<()> {
        let (to_remote, here): (Vec<RefUpdate>, Vec<RefUpdate>) =
            updates.iter().map(RefUpdate::copy).partition(|u| self.goes_to_remote(u));
        crate::safe::history::publish(self, None, &here, "ref update")?;
        self.check_sent(&to_remote)
    }

    /// Safe mode: what a push of `updates` sends may be published. Records that go as public copies are looked at as
    /// that: their full text stays here.
    pub(crate) fn check_sent(&self, updates: &[RefUpdate]) -> Result<()> {
        if !self.is_safe() || updates.is_empty() {
            return Ok(());
        }
        self.looking(|| {
            let wire = crate::record_public::outgoing(self, &updates.iter().collect::<Vec<_>>())?;
            let sent = wire.into_iter().map(|w| RefUpdate { src: w.src, dst: w.dst, expect: None });
            crate::safe::history::publish(self, Some(&self.remote), &sent.collect::<Vec<_>>(), "push")
        })
    }

    /// Safe mode: a tree someone else made may go into a commit.
    pub(crate) fn check_tree(&self, tree: &str, what: &str) -> Result<()> {
        self.check_tree_in(&self.git, tree, what)
    }

    /// [`Repo::check_tree`] for a tree that `git` can read.
    pub(crate) fn check_tree_in(&self, git: &Git, tree: &str, what: &str) -> Result<()> {
        let Some(mut batch) = self.batch() else { return Ok(()) };
        crate::safe::history::tree(git, tree, &mut batch)?;
        batch.done(what)
    }

    /// Safe mode: a record (`name`: its file) and the message of its commit may be written.
    pub(crate) fn check_record(&self, name: &str, bytes: &[u8], msg: &str) -> Result<()> {
        let Some(mut batch) = self.batch() else { return Ok(()) };
        batch.record(name, bytes);
        batch.text("commit-message", msg);
        batch.done("record")
    }

    pub fn is_local_main(&self) -> bool {
        self.main_mode == MainMode::Local
    }

    /// The ref main is read from: `refs/remotes/<remote>/<main>`, or `refs/heads/<main>` for a local main.
    pub fn main_ref(&self) -> String {
        match self.main_mode {
            MainMode::Remote => format!("refs/remotes/{}/{}", self.remote, self.main),
            MainMode::Local => format!("refs/heads/{}", self.main),
        }
    }

    pub fn main_head(&self) -> Option<String> {
        self.git.rev(&self.main_ref())
    }

    /// Where a published branch is read from: the remote-tracking ref, or the local branch itself when there is
    /// no remote (local main only: there, "published" means committed).
    pub fn published_ref(&self, branch: &str) -> String {
        if self.is_local_main() && !self.has_remote() {
            format!("refs/heads/{branch}")
        } else {
            format!("refs/remotes/{}/{branch}", self.remote)
        }
    }

    pub fn remote_head(&self, branch: &str) -> Option<String> {
        self.git.rev(&self.published_ref(branch))
    }

    pub fn local_head(&self, branch: &str) -> Option<String> {
        self.git.rev(&format!("refs/heads/{branch}"))
    }

    pub fn head(&self) -> Option<String> {
        self.git.rev("HEAD")
    }

    pub fn current_branch(&self) -> Option<String> {
        self.git.run(&["symbolic-ref", "--short", "-q", "HEAD"]).ok().filter(|s| !s.is_empty())
    }

    /// The current spruce branch, or an error when on main / detached.
    pub fn require_branch(&self) -> Result<String> {
        match self.current_branch() {
            Some(b) if b != self.main => Ok(b),
            _ => Err(Error::new(
                USAGE,
                "no_branch",
                match self.main_mode {
                    MainMode::Remote => {
                        format!("not on a work branch ({} is read-only and lives on the remote)", self.main)
                    }
                    MainMode::Local => format!("not on a work branch ({} changes only through merges)", self.main),
                },
            )
            .next("spruce start \"<summary>\"")
            .next("spruce switch <branch>")),
        }
    }

    /// Set up with `spruce init`/`clone`: has `.spruce/` or fetches spruce refs.
    pub fn is_spruce(&self) -> bool {
        self.root.join(".spruce").is_dir()
            || self.records.kept_here()
            || crate::ops::setup::set_up_file(&self.common_dir).exists()
            || self
                .git
                .run(&["config", "--get-all", &format!("remote.{}.fetch", self.remote)])
                .is_ok_and(|s| s.contains("refs/spruce/"))
    }

    pub fn has_remote(&self) -> bool {
        // inside an operation a remote, once seen, stays (spruce never removes one); outside, git is asked each time
        let in_op = self.recorder.lock().is_ok_and(|r| r.is_some());
        if in_op && self.remote_seen.lock().is_ok_and(|s| s.as_deref() == Some(self.remote.as_str())) {
            return true;
        }
        // in an operation, a URL in the config read when the repository was opened is enough; else the config as
        // it is now, from the files when they tell, else `git remote get-url`
        let has = (in_op && self.git.config_has_remote_url(&self.remote) == Some(true))
            || crate::gitfiles::remote_configured(&self.git_dir, &self.common_dir, self.git.envs(), &self.remote)
                .unwrap_or_else(|| self.git.ok(&["remote", "get-url", &self.remote]));
        if has
            && in_op
            && let Ok(mut s) = self.remote_seen.lock()
        {
            *s = Some(self.remote.clone());
        }
        has
    }

    /// Everything spruce keeps on the remote: all branches, the metadata of every branch, marks, locks (and journals
    /// when `journal.fetch` says so).
    pub fn fetch(&self) -> Result<()> {
        let since = crate::fetched::now_ms();
        self.fetch_everything()?;
        crate::fetched::note(self, None, since);
        Ok(())
    }

    fn fetch_everything(&self) -> Result<()> {
        self.records.refresh(&self.common_dir);
        let heads = vec![format!("+refs/heads/*:refs/remotes/{}/*", self.remote)];
        if self.local_records() {
            if !self.opts.local_records {
                // (only those of a journal repository of its own)
                crate::journal_sync::fetch_active(self);
            }
            return self.fetch_specs(heads, None);
        }
        crate::journal_sync::fetch_active(self);
        self.fetch_specs(heads, Some(Scope::All))
    }

    /// The fetch of a change to one branch's metadata (`meta::mutate`): its metadata ref, the branch itself and, with
    /// main on the remote, main; no other branches, marks, locks or journals. The refspecs are patterns (`<name>*`),
    /// so a ref the remote lacks is no error and its deletion is seen, as `fetch` does (refs whose names only start with
    /// these come along).
    pub(crate) fn fetch_branch(&self, name: &str) -> Result<()> {
        self.records.refresh(&self.common_dir);
        let r = &self.remote;
        let mut specs = vec![format!("+refs/heads/{name}*:refs/remotes/{r}/{name}*")];
        if !self.is_local_main() {
            specs.push(format!("+refs/heads/{0}*:refs/remotes/{r}/{0}*", self.main));
        }
        self.fetch_specs(specs, (!self.local_records()).then(|| Scope::Tasks(name.into())))
    }

    /// One record the remote has, and nothing else. `false`: it has none, or does not answer.
    pub(crate) fn fetch_record(&self, r: &str) -> bool {
        let options = ["--no-write-fetch-head", "--quiet"];
        self.run_fetch(&options, vec![], Some(&Scope::One(r.into())), false).is_ok()
    }

    /// `heads` go to the remote-tracking branches; the records of `scope` to refs of their own, and are then brought
    /// together with those of this clone (see `record_sync.rs`). A fetch that failed changes no record here.
    fn fetch_specs(&self, heads: Vec<String>, scope: Option<Scope>) -> Result<()> {
        if !self.has_remote() && self.is_local_main() {
            return Ok(()); // everything is here
        }
        if !self.has_remote() {
            return Err(Error::new(USAGE, "no_remote", format!("remote '{}' is not configured", self.remote))
                .next("spruce init --remote <git-url>"));
        }
        // (with every record; none with local records)
        let journals = matches!(scope, Some(Scope::All));
        self.run_fetch(&["--prune", "--quiet"], heads, scope.as_ref(), journals)
    }

    fn run_fetch(&self, options: &[&str], heads: Vec<String>, scope: Option<&Scope>, journals: bool) -> Result<()> {
        use crate::record_sync as sync;
        use std::sync::atomic::{AtomicBool, Ordering};
        /// This git has no `fetch --porcelain` (before 2.41).
        static OLD_GIT: AtomicBool = AtomicBool::new(false);
        let journals_before = journals.then(|| crate::journal_sync::before_fetch(self));
        let began = scope.map(|_| sync::begin(self)).transpose()?;
        // agents in parallel worktrees (and parallel commands in one clone) fetch at the same time and collide on
        // local refs: a held ref lock, or a ref another fetch moved between reading it and locking it (`fetching
        // ref … failed: incorrect old value provided`); the other fetch brought the same refs, so trying again
        // settles it
        let start = std::time::Instant::now();
        let mut pause = std::time::Duration::from_millis(25);
        let (said, _alone) = loop {
            // (with `--porcelain` git leaves submodules alone: where there are some, they are fetched as before)
            let says = scope.is_some() && !OLD_GIT.load(Ordering::Relaxed) && !self.root.join(".gitmodules").exists();
            let alone = (scope.is_some() && !says).then(|| sync::alone(self)).transpose()?;
            let mut args: Vec<String> = vec!["fetch".into()];
            args.extend(options.iter().filter(|o| !says || **o != "--quiet").map(|o| o.to_string()));
            args.extend(sync::ANSWER.iter().filter(|_| says).map(|o| o.to_string()));
            args.push(self.remote.clone());
            args.extend(heads.iter().cloned());
            args.extend(scope.map(|s| s.specs(self)).unwrap_or_default());
            if journals {
                args.extend(crate::journal_sync::fetch_refspecs(self));
            }
            match self.git.run_owned(&args) {
                Ok(out) => break (says.then_some(out), alone),
                Err(e) if says && e.message.contains("unknown option") => OLD_GIT.store(true, Ordering::Relaxed),
                Err(e) if local_ref_race(&e.message) && start.elapsed() < FETCH_PATIENCE => {
                    std::thread::sleep(pause.min(FETCH_PATIENCE.saturating_sub(start.elapsed())));
                    pause = (pause * 2).min(std::time::Duration::from_secs(1));
                }
                Err(e) => return Err(e),
            }
        };
        if let (Some(scope), Some(began)) = (scope, began) {
            let found = sync::answer(self, scope, said.as_deref())?;
            if sync::settle(self, scope, &found, began)? {
                return Ok(()); // (records are local now, and the project's journals with them)
            }
        }
        if let Some(j) = journals_before {
            crate::journal_sync::after_fetch(self, j);
        }
        Ok(())
    }

    /// Fetch, but tolerate being offline.
    pub fn fetch_soft(&self) -> Result<bool> {
        match self.fetch() {
            Ok(()) => Ok(true),
            Err(e) if e.code() == NETWORK => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// [`Repo::fetch_soft`] for a command that only shows what is on the remote: not done when the last good one was
    /// moments ago (`git.fetch_fresh_secs`). Whatever changes something, or decides by what the remote has, fetches.
    pub(crate) fn fetch_to_read(&self) -> Result<bool> {
        if crate::fetched::is_fresh(self, None) { Ok(true) } else { self.fetch_soft() }
    }

    pub fn dirty_files(&self) -> Result<Vec<String>> {
        let out = self.git.run(&["status", "--porcelain", "--untracked-files=all"])?;
        Ok(out.lines().filter(|l| !l.is_empty()).map(String::from).collect())
    }

    pub fn is_dirty(&self) -> Result<bool> {
        Ok(!self.dirty_files()?.is_empty())
    }

    pub fn merge_in_progress(&self) -> bool {
        self.git.rev("MERGE_HEAD").is_some()
    }

    pub fn conflicts(&self) -> Vec<String> {
        self.git
            .run(&["diff", "--name-only", "--diff-filter=U"])
            .map(|s| s.lines().map(String::from).collect())
            .unwrap_or_default()
    }

    pub fn user(&self) -> String {
        if let Some(i) = &self.opts.identity {
            return i.name.clone();
        }
        self.git.config_get("user.name").filter(|s| !s.is_empty()).unwrap_or_else(|| "unknown".into())
    }

    /// `Name <email>` of whoever acts: the identity in the options, else git's `user.name` / `user.email`.
    pub fn identity_string(&self) -> String {
        self.ident
            .get_or_init(|| {
                if let Some(i) = &self.opts.identity {
                    return format!("{} <{}>", i.name, i.email);
                }
                let email = self.git.config_get("user.email").filter(|s| !s.is_empty()).unwrap_or_default();
                format!("{} <{email}>", self.user())
            })
            .clone()
    }

    /// Write a blob (directly when possible).
    pub fn write_blob(&self, data: &[u8]) -> Result<String> {
        match &self.odb {
            Some(o) => o.blob(data),
            None => self.git.hash_blob(data),
        }
    }

    /// Write a flat tree of files (directly when possible).
    pub fn write_tree(&self, entries: &[(String, String)]) -> Result<String> {
        match &self.odb {
            Some(o) => o.tree(entries),
            None => self.git.mktree(entries),
        }
    }

    /// Write a commit by this repository's identity (directly when possible; then it is never signed).
    pub fn write_commit(&self, tree: &str, parents: &[String], msg: &str) -> Result<String> {
        match &self.odb {
            Some(o) => o.commit(tree, parents, &self.identity_string(), msg),
            None => self.git.commit_tree(tree, parents, msg),
        }
    }

    /// Per-worktree scratch directory: `<git dir>/spruce`.
    pub fn spruce_dir(&self) -> Result<PathBuf> {
        let d = self.git_dir.join("spruce");
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    /// Where this clone has a ref of the remote: `refs/heads/x` → `refs/remotes/<remote>/x`; others as they are (of a
    /// record that is the version here, which the remote may not have yet).
    pub fn local_ref_for(&self, dst: &str) -> String {
        match dst.strip_prefix("refs/heads/") {
            Some(b) => format!("refs/remotes/{}/{b}", self.remote),
            None => dst.to_string(),
        }
    }

    /// Compare-and-swap update of local refs in one transaction (`expect: None`: the ref must not exist).
    ///
    /// Nothing is sent. A record (a task's metadata, a mark, a lock) changed or deleted here is accepted for the remote
    /// all the same: it is kept through every [`Repo::fetch`], also when a push of it was refused, and goes out with the
    /// next [`Repo::push`] that succeeds. [`Repo::records_left`] says which ones still wait. With local records
    /// ([`Repo::local_records`]) they stay here.
    pub fn update_local(&self, updates: &[RefUpdate]) -> Result<()> {
        crate::safe::history::publish(self, None, updates, "ref update")?;
        self.update_local_checked(updates)
    }

    /// [`Repo::update_local`] of records nobody asked to publish: no push takes them along.
    pub(crate) fn update_local_held(&self, updates: &[RefUpdate]) -> Result<()> {
        crate::safe::history::publish(self, None, updates, "ref update")?;
        let held = Some(crate::record_sync::Hold::Adopted);
        crate::record_sync::accept(self, updates, held, || self.update_local_raw(updates))?;
        self.record(updates, crate::oplog::Scope::Local);
        Ok(())
    }

    /// The records of this clone that the remote does not have as they are here, as this clone knows it (no fetch): those
    /// waiting for a push, those both sides changed, and those kept here on purpose. Nothing with local records.
    pub fn records_left(&self) -> Result<crate::records::Unsent> {
        self.records.refresh(&self.common_dir);
        crate::records::unsent(self)
    }

    fn update_local_checked(&self, updates: &[RefUpdate]) -> Result<()> {
        crate::record_sync::accept(self, updates, None, || self.update_local_raw(updates))?;
        self.record(updates, crate::oplog::Scope::Local);
        Ok(())
    }

    /// Note ref changes in the operation log of the operation running now.
    fn record(&self, updates: &[RefUpdate], scope: crate::oplog::Scope) {
        if let Ok(mut r) = self.recorder.lock()
            && let Some(list) = r.as_mut()
        {
            for u in updates {
                crate::oplog::note(list, &u.dst, scope, u.expect.clone(), u.src.clone());
            }
        }
    }

    fn update_local_raw(&self, updates: &[RefUpdate]) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        // spruce's own refs: straight into the ref files when git would do nothing more (see `set_spruce_refs`)
        let plain: Option<Vec<(&str, &str, Option<&str>)>> =
            updates.iter().map(|u| Some((u.dst.as_str(), u.src.as_deref()?, u.expect.as_deref()))).collect();
        if let Some(done) = plain.and_then(|p| self.git.set_spruce_refs(&p)) {
            return done;
        }
        const ZERO: &str = "0000000000000000000000000000000000000000";
        let mut script = String::from("start\n");
        for u in updates {
            let old = u.expect.as_deref().unwrap_or(ZERO);
            match &u.src {
                Some(s) => script.push_str(&format!("update {} {s} {old}\n", u.dst)),
                None => script.push_str(&format!("delete {} {old}\n", u.dst)),
            }
        }
        script.push_str("prepare\ncommit\n");
        self.git.run_input(&["update-ref", "--stdin"], Some(script.as_bytes())).map(|_| ()).map_err(|e| {
            let u = &updates[0];
            Error::of(
                ErrorKind::RefMoved {
                    name: u.dst.clone(),
                    expected: u.expect.clone().unwrap_or_default(),
                    actual: self.git.rev(&u.dst).unwrap_or_default(),
                },
                "remote_moved",
                "a ref changed underneath us",
            )
            .data(serde_json::json!({ "git": e.message }))
        })
    }

    /// Atomic compare-and-swap push of several refs; mirrors the result locally. With a local main, an update of
    /// main is applied locally (first, then the rest is pushed; undone if the push fails), and without a remote
    /// every update is local.
    ///
    /// Once it has succeeded, the records that wait here (see [`Repo::update_local`]) are sent too, each only over the
    /// version the last fetch found there. One the remote does not take goes on waiting: that is a warning
    /// ([`Repo::take_journal_warnings`]), the push itself succeeded. With no `updates` only the waiting records are sent,
    /// and one that was not taken is an error. Fetch before: what the remote has must be known.
    ///
    /// `updates` of a record that waits replace what waited. One that both sides changed is refused (`record_conflict`).
    ///
    /// Records go as they are only to a repository known to be private; anywhere else public copies go in their place,
    /// under other names (docs/privacy.md, "Public repositories"). Who can read the destination is asked once for each call.
    pub fn push(&self, updates: &[RefUpdate]) -> Result<()> {
        let _publication = self.publication();
        if updates.is_empty() {
            self.records.refresh(&self.common_dir);
            return crate::record_sync::deliver(self)?.1.map_or(Ok(()), Err);
        }
        self.push_with(updates, false)?;
        self.deliver();
        Ok(())
    }

    /// Send the records that wait; what is not taken is a warning. The ones that were.
    pub(crate) fn deliver(&self) -> Vec<String> {
        let (sent, failed) = crate::record_sync::deliver(self).unwrap_or_else(|e| (vec![], Some(e)));
        if let Some(e) = failed {
            let why = e.message.trim().to_string();
            self.journal_warning(format!("records of this clone were not sent, they wait for the next push: {why}"));
        }
        sent
    }

    /// Like [`Repo::push`], for creating something new: when the remote already has every ref with exactly the
    /// value pushed, the push is lost (`remote_moved`), not a success. git reports such refs "up to date" without
    /// checking their lease, so two writers that made byte-identical commits (same author, content and second, as
    /// two `mark create` of one name) would both win.
    pub(crate) fn push_new(&self, updates: &[RefUpdate]) -> Result<()> {
        let _publication = self.publication();
        self.push_with(updates, true)?;
        self.deliver();
        Ok(())
    }

    /// [`Repo::push`] with journals (ref, commit) in the same atomic push. They were checked already and are never
    /// forced. `false`: they did not go. A remote that does not take the whole (a journal it has moved on, a rule or a
    /// size limit of its own) is given the updates alone: a journal does not hold up the code.
    pub(crate) fn push_along(&self, updates: &[RefUpdate], journals: &[(String, String)]) -> Result<bool> {
        if journals.is_empty() || updates.is_empty() || !updates.iter().all(|u| self.goes_to_remote(u)) {
            return self.push_with(updates, false).map(|()| false);
        }
        crate::record_sync::refuse_conflicts(self, updates)?;
        self.check_publish(updates)?;
        if self.push_remote(updates, journals, false).is_err() {
            return self.push_all(updates, false).map(|()| false);
        }
        self.record(updates, crate::oplog::Scope::Remote);
        Ok(true)
    }

    fn push_with(&self, updates: &[RefUpdate], new: bool) -> Result<()> {
        self.records.refresh(&self.common_dir);
        if !self.local_records() && self.has_remote() {
            crate::record_sync::refuse_conflicts(self, updates)?;
        }
        // the whole set before any member of it, wherever each goes
        self.check_publish(updates)?;
        if self.local_records() && self.has_remote() {
            // code to the remote, records here
            let (code, records): (Vec<RefUpdate>, Vec<RefUpdate>) =
                updates.iter().map(RefUpdate::copy).partition(|u| u.dst.starts_with("refs/heads/"));
            self.push_all(&code, new)?;
            return self.update_local_checked(&records);
        }
        self.push_all(updates, new)
    }

    /// `push` sends this update to the remote (else it only moves a ref here).
    pub(crate) fn goes_to_remote(&self, u: &RefUpdate) -> bool {
        let is_main = self.is_local_main() && u.dst == format!("refs/heads/{}", self.main);
        let is_record = self.local_records() && !u.dst.starts_with("refs/heads/");
        self.has_remote() && !is_main && !is_record
    }

    fn push_all(&self, updates: &[RefUpdate], new: bool) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        if self.is_local_main() {
            let main = format!("refs/heads/{}", self.main);
            if !self.has_remote() {
                // publishing or deleting a task branch has no meaning here: the local branch is the published one
                // (cleanup after a merge removes it once the worktree has moved off it)
                let todo: Vec<RefUpdate> = updates
                    .iter()
                    .filter(|u| u.dst == main || !u.dst.starts_with("refs/heads/"))
                    .map(RefUpdate::copy)
                    .collect();
                return self.update_local_checked(&todo);
            }
            let (local, remote): (Vec<&RefUpdate>, Vec<&RefUpdate>) = updates.iter().partition(|u| u.dst == main);
            let local: Vec<RefUpdate> = local
                .into_iter()
                .map(|u| RefUpdate { src: u.src.clone(), dst: u.dst.clone(), expect: u.expect.clone() })
                .collect();
            self.update_local_raw(&local)?;
            let remote: Vec<RefUpdate> = remote
                .into_iter()
                .map(|u| RefUpdate { src: u.src.clone(), dst: u.dst.clone(), expect: u.expect.clone() })
                .collect();
            if let Err(e) = self.push_remote(&remote, &[], new) {
                let undo: Vec<RefUpdate> = local
                    .iter()
                    .map(|u| RefUpdate { src: u.expect.clone(), dst: u.dst.clone(), expect: u.src.clone() })
                    .collect();
                let _ = self.update_local_raw(&undo);
                return Err(e);
            }
            self.record(&local, crate::oplog::Scope::Local);
            self.record(&remote, crate::oplog::Scope::Remote);
            return Ok(());
        }
        self.push_remote(updates, &[], new)?;
        self.record(updates, crate::oplog::Scope::Remote);
        Ok(())
    }

    /// `spruce records publish`: records this clone kept to itself go to the remote, each only if it still has there
    /// what `expect` says. All of them are checked before the first goes.
    pub(crate) fn push_records(&self, updates: &[RefUpdate]) -> Result<()> {
        self.check_sent(updates)?;
        // (a command line has a limit)
        updates.chunks(400).try_for_each(|some| self.push_remote(some, &[], false))
    }

    fn push_remote(&self, updates: &[RefUpdate], journals: &[(String, String)], new: bool) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        // what goes out: as public copies, records that others could read there
        let wire = crate::record_public::outgoing(self, &updates.iter().collect::<Vec<_>>())?;
        if wire.is_empty() && journals.is_empty() {
            let _ = crate::record_sync::confirm(self, &updates.iter().collect::<Vec<_>>(), &wire, false);
            return Ok(()); // (deletions of what the remote does not have)
        }
        // `push_new` needs the refs that were already up to date: `--porcelain` lists them (`--quiet` hides them)
        let mode = if new { "--porcelain" } else { "--quiet" };
        let mut args: Vec<String> = vec!["push".into(), "--atomic".into(), mode.into(), self.remote.clone()];
        args.extend(wire.iter().map(crate::record_public::Sent::lease));
        // no `+` on the refspecs: a matching lease alone allows a non-fast-forward update or a delete, while a
        // forced refspec lets two racing pushes that leased the same value both succeed (the later one silently
        // overwrites the earlier: measured with git 2.50 on a local remote)
        args.extend(wire.iter().map(crate::record_public::Sent::spec));
        // (no lease: only a fast-forward or a new ref)
        args.extend(journals.iter().map(|(r, c)| format!("{c}:{r}")));
        let out = self.git.vetted().run_owned(&args).map_err(|mut e| {
            if let ErrorKind::RefMoved { name, expected, actual } = &mut e.kind
                && let Some(u) = updates.first()
            {
                // which ref moved is not in git's output for atomic pushes; report the first one and what we expected
                *name = u.dst.clone();
                *expected = u.expect.clone().unwrap_or_default();
                *actual = self.git.rev(&self.local_ref_for(&u.dst)).unwrap_or_default();
            }
            e
        })?;
        // see `push_new`: nothing changed on the remote, the refs to create were there
        let uptodate: Vec<&str> = out
            .lines()
            .filter_map(|l| l.strip_prefix("=\t"))
            .filter_map(|l| l.split('\t').next()?.rsplit_once(':'))
            .map(|(_, d)| d)
            .collect();
        if new
            && wire.iter().all(|w| uptodate.contains(&w.dst.as_str()))
            && let Some(u) = updates.iter().find(|u| u.expect.is_none())
        {
            return Err(Error::of(
                ErrorKind::RefMoved {
                    name: u.dst.clone(),
                    expected: String::new(),
                    actual: u.src.clone().unwrap_or_default(),
                },
                "remote_moved",
                "the remote changed underneath us",
            )
            .data(serde_json::json!({ "git": format!("{} already exists", u.dst) })));
        }
        // the remote has the update: that is the result. The local copy can fail to follow when another command
        // in this clone holds the ref's lock (a concurrent fetch); it is a cache, the next fetch fixes it
        let all: Vec<&RefUpdate> = updates.iter().collect();
        let _ = crate::record_sync::confirm(self, &all, &wire, false);
        let updates: Vec<&RefUpdate> = all.into_iter().filter(|u| !crate::record_sync::is_record(&u.dst)).collect();
        if updates.is_empty() {
            return Ok(());
        }
        let script: String = updates
            .iter()
            .map(|u| match &u.src {
                Some(s) => format!("update {} {s}\n", self.local_ref_for(&u.dst)),
                None => format!("delete {}\n", self.local_ref_for(&u.dst)),
            })
            .collect();
        if self.git.run_input(&["update-ref", "--stdin"], Some(script.as_bytes())).is_err() {
            // one at a time: a ref another command holds stays behind, the others follow
            for u in &updates {
                let local = self.local_ref_for(&u.dst);
                let _ = match &u.src {
                    Some(s) => self.git.run(&["update-ref", &local, s]),
                    None => self.git.run(&["update-ref", "-d", &local]),
                };
            }
        }
        Ok(())
    }

    /// Detach onto main; with main on the remote, drop a local `main` branch if it holds nothing new.
    pub fn leave_main(&self) -> Result<()> {
        let Some(main_head) = self.main_head() else { return Ok(()) };
        if self.is_local_main() {
            if self.current_branch().is_none_or(|b| b == self.main) && !self.is_dirty()? {
                self.git.run(&["switch", "-q", "--detach", &main_head])?;
            }
            return Ok(());
        }
        let cur = self.current_branch();
        if cur.is_none() || cur.as_deref() == Some(self.main.as_str()) {
            let on_ancestor = self.head().is_none_or(|h| self.git.is_ancestor(&h, &main_head));
            if on_ancestor {
                self.git.run(&["switch", "-q", "--detach", &main_head])?;
            }
        }
        if let Some(lm) = self.local_head(&self.main)
            && self.current_branch().as_deref() != Some(self.main.as_str())
            && self.git.is_ancestor(&lm, &main_head)
        {
            let _ = self.git.run(&["branch", "-q", "-D", &self.main]);
        }
        Ok(())
    }
}

use crate::config::Stamp;

/// What `Repo::open` learned about a path, kept between opens (see [`Repo::open`]).
#[derive(Clone)]
struct Opened {
    root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    format: String,
    /// `<root>/.git` when it was learned: another file or folder there is another repository.
    dotgit: Option<Stamp>,
    config: Option<ConfigKept>,
}

/// The config list and the files it was read from.
#[derive(Clone)]
struct ConfigKept {
    list: Vec<(String, String)>,
    files: Vec<(PathBuf, Option<Stamp>)>,
    /// When it was read (ns since the epoch).
    read_at: i128,
    /// No includes, every origin a file this list watches.
    cacheable: bool,
}

impl ConfigKept {
    /// Every file as it was when read, each written well before that.
    fn fresh(&self) -> bool {
        self.files.iter().all(|(p, s)| {
            let now = Stamp::of(p);
            now == *s && now.is_none_or(|s| s.settled_before(self.read_at))
        })
    }
}

/// Process-wide: (path, git environment, the process's git variables) → what an open learned.
type OpenKey = (PathBuf, Vec<(String, String)>, Vec<(std::ffi::OsString, std::ffi::OsString)>);

fn opened_cache() -> &'static std::sync::Mutex<std::collections::HashMap<OpenKey, Opened>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<OpenKey, Opened>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The key of an open: the absolute path, the environment spruce gives git and the process's own variables git
/// reads (`GIT_*`, `HOME`, `XDG_CONFIG_HOME`).
fn open_key(path: &Path, env: &[(String, String)]) -> OpenKey {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            let k = k.to_string_lossy();
            k.starts_with("GIT_") || k == "HOME" || k == "XDG_CONFIG_HOME"
        })
        .collect();
    vars.sort();
    (abs, env.to_vec(), vars)
}

/// The config of the repository with where each entry comes from, and the files to watch: those it was read from,
/// and where the repository's, the worktree's, the global and the system config would be.
fn read_config(git: &Git, root: &Path, git_dir: &Path, common_dir: &Path) -> Option<ConfigKept> {
    let paths = crate::config::git_paths(git);
    let read_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as i128;
    let entries = git.read_config_origins()?;
    let mut cacheable = true;
    let mut files: Vec<PathBuf> = vec![common_dir.join("config"), git_dir.join("config.worktree")];
    files.extend(paths.config_global.iter().cloned());
    files.extend(paths.config_system.iter().cloned());
    for (origin, k, _) in &entries {
        let k = k.to_ascii_lowercase();
        if k.starts_with("include.") || k.starts_with("includeif.") {
            cacheable = false;
        }
        match origin.strip_prefix("file:") {
            Some(f) => {
                let p = root.join(f);
                if !files.contains(&p) {
                    files.push(p);
                }
            }
            None if origin == "command line:" => {}
            None => cacheable = false,
        }
    }
    let files = files.into_iter().map(|p| (p.clone(), Stamp::of(&p))).collect();
    let list = entries.into_iter().map(|(_, k, v)| (k, v)).collect();
    Some(ConfigKept { list, files, read_at, cacheable })
}

/// How long a fetch keeps retrying while other fetches in the same clone hold or move its local refs.
const FETCH_PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

/// A fetch that failed on a local ref another process held or moved meanwhile (not on the remote).
fn local_ref_race(message: &str) -> bool {
    message.contains(".lock") || message.contains("cannot lock ref") || message.contains("incorrect old value provided")
}

#[cfg(test)]
mod fetch_tests {
    #[test]
    fn local_ref_races_are_recognised() {
        use super::local_ref_race;
        assert!(local_ref_race("error: fetching ref refs/spruce/marks/prod failed: incorrect old value provided"));
        assert!(local_ref_race("error: cannot lock ref 'refs/marks/prod': is at a but expected b"));
        assert!(local_ref_race("Unable to create '/r/.git/refs/marks/prod.lock': File exists."));
        assert!(!local_ref_race("fatal: Could not read from remote repository."));
    }
}
