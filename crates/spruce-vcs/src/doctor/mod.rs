//! `spruce doctor`: everything the work depends on, looked at and told in one report.
//!
//! There is one model, [`Check`]: the text, the JSON, the exit code and `--fix` are all made of the same list. What is
//! known is gathered first ([`Facts`]), then [`judge`] turns it into checks without asking anything more, so the same
//! facts always give the same report.
//!
//! What may take long (git, ssh, `gh`, `gpg`, another spruce, reading transcripts) runs in processes of its own, a few
//! at a time ([`round`]): each has three seconds, all of them together ten. When the time is over exactly those
//! processes are stopped, what is finished counts, and the rest is reported as not finished. The parts that need
//! the repository opened are this binary again (`spruce doctor --part ...`), so that a git that hangs holds nothing up.
//!
//! Nothing a tool, a file or a config says is repeated: outcomes are told in the words of this module. Only paths,
//! names of rules and addresses without their credentials are shown.

mod agents;
mod fix;
mod journal;
mod machine;
mod publications;
mod remote;

pub use agents::remind;

use crate::color;
use serde_json::{Value, json};
use spruce_vcs_core::Out;
use spruce_vcs_core::error::{Error, GENERAL, NETWORK};
use spruce_vcs_core::util::sh_quote;
use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How long one slow probe may take.
const PROBE: Duration = Duration::from_secs(3);
/// How long everything that is asked for one report may take.
const ROUND: Duration = Duration::from_secs(10);
/// Probes that run at the same time.
const WORKERS: usize = 8;
/// More than this of a tool's answer is not kept.
const MAX_ANSWER: usize = 64 << 20;

// ---- the model ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Ok,
    Warning,
    Blocker,
}

impl Severity {
    fn as_str(self) -> &'static str {
        match self {
            Severity::Ok => "ok",
            Severity::Warning => "warning",
            Severity::Blocker => "blocker",
        }
    }
}

/// Whether the question of a check was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Checked,
    /// It could not be found out: a warning, never a success.
    Incomplete,
    /// There is nothing to ask here: no severity.
    NotApplicable,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Checked => "checked",
            Status::Incomplete => "incomplete",
            Status::NotApplicable => "not_applicable",
        }
    }
}

/// Why a remote could not be used: blockers of only these kinds end with the exit code of the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Network,
    Auth,
}

/// One question and its answer.
#[derive(Clone, Debug)]
pub struct Check {
    /// Stable, e.g. `agent.codex.hooks`; with `scope` it names the check.
    pub id: String,
    /// `machine`, `global`, `project`, `local` (a project's settings only its user has) or `repository`.
    pub scope: &'static str,
    pub agent: Option<&'static str>,
    pub path: Option<PathBuf>,
    pub severity: Severity,
    pub status: Status,
    /// The answer as one stable word, e.g. `stale`, `offline`.
    pub outcome: &'static str,
    pub reason: String,
    pub commands: Vec<String>,
    pub cause: Option<Cause>,
}

impl Check {
    fn new(id: impl Into<String>, scope: &'static str, outcome: &'static str, reason: impl Into<String>) -> Check {
        Check {
            id: id.into(),
            scope,
            agent: None,
            path: None,
            severity: Severity::Ok,
            status: Status::Checked,
            outcome,
            reason: reason.into(),
            commands: vec![],
            cause: None,
        }
    }

    pub fn ok(id: impl Into<String>, scope: &'static str, outcome: &'static str, why: impl Into<String>) -> Check {
        Check::new(id, scope, outcome, why)
    }

    pub fn warning(id: impl Into<String>, scope: &'static str, outcome: &'static str, why: impl Into<String>) -> Check {
        Check { severity: Severity::Warning, ..Check::new(id, scope, outcome, why) }
    }

    pub fn blocker(id: impl Into<String>, scope: &'static str, outcome: &'static str, why: impl Into<String>) -> Check {
        Check { severity: Severity::Blocker, ..Check::new(id, scope, outcome, why) }
    }

    pub fn incomplete(
        id: impl Into<String>,
        scope: &'static str,
        outcome: &'static str,
        why: impl Into<String>,
    ) -> Check {
        Check { severity: Severity::Warning, status: Status::Incomplete, ..Check::new(id, scope, outcome, why) }
    }

    /// The probe was stopped, or never got its turn.
    pub fn timed_out(id: impl Into<String>, scope: &'static str, what: &str) -> Check {
        Check::incomplete(id, scope, "timeout", format!("{what} did not answer in time"))
    }

    pub fn not_applicable(id: impl Into<String>, scope: &'static str, why: impl Into<String>) -> Check {
        Check { status: Status::NotApplicable, ..Check::new(id, scope, "not_applicable", why) }
    }

    pub fn at(mut self, path: impl Into<PathBuf>) -> Check {
        self.path = Some(path.into());
        self
    }

    pub fn of(mut self, agent: &'static str) -> Check {
        self.agent = Some(agent);
        self
    }

    pub fn run(mut self, command: impl Into<String>) -> Check {
        self.commands.push(command.into());
        self
    }

    pub fn because(mut self, cause: Cause) -> Check {
        self.cause = Some(cause);
        self
    }

    /// At most this severe.
    pub fn at_most(mut self, most: Severity) -> Check {
        self.severity = self.severity.min(most);
        self
    }

    fn is_problem(&self) -> bool {
        self.status != Status::NotApplicable && self.severity > Severity::Ok
    }

    fn json(&self) -> Value {
        let severity = (self.status != Status::NotApplicable).then(|| self.severity.as_str());
        let cause = self.cause.map(|c| if c == Cause::Network { "network" } else { "auth" });
        json!({ "id": self.id, "scope": self.scope, "severity": severity, "status": self.status.as_str(),
                "outcome": self.outcome, "reason": self.reason, "agent": self.agent,
                "path": self.path.as_ref().map(|p| p.to_string_lossy()), "cause": cause, "commands": self.commands })
    }

    /// What is right or does not apply takes one line; a problem has its reason and what to do below it.
    fn human(&self) -> String {
        let word = match self.status {
            Status::NotApplicable => "-",
            _ => self.severity.as_str(),
        };
        let mut text = format!("{word:<8} {} [{}] {}", self.id, self.scope, self.outcome);
        if !self.is_problem() {
            let at = self.path.as_ref().map(|p| format!(" ({})", shown_path(p))).unwrap_or_default();
            text.push_str(&format!(": {}{at}", self.reason.replace('\n', "\n    ")));
            return text;
        }
        if self.status == Status::Incomplete {
            text.push_str(" (incomplete)");
        }
        for l in self.reason.lines() {
            text.push_str(&format!("\n    {l}"));
        }
        if let Some(p) = &self.path {
            text.push_str(&format!("\n    at {}", shown_path(p)));
        }
        for c in &self.commands {
            text.push_str(&format!("\n    $ {c}"));
        }
        text
    }
}

/// What `--fix` did, or why it did not.
#[derive(Clone, Debug)]
pub struct Repair {
    /// The [`Check::id`] it is about.
    pub check: String,
    pub scope: &'static str,
    pub agent: Option<&'static str>,
    pub path: Option<PathBuf>,
    /// `repaired` (looked at again afterwards), `skipped` or `failed`.
    pub outcome: &'static str,
    pub reason: String,
    pub backup: Option<PathBuf>,
    /// The command that puts back what was there.
    pub restore: Option<String>,
}

impl Repair {
    fn json(&self) -> Value {
        json!({ "check": self.check, "scope": self.scope, "agent": self.agent,
                "path": self.path.as_ref().map(|p| p.to_string_lossy()),
                "outcome": self.outcome, "reason": self.reason,
                "backup": self.backup.as_ref().map(|p| p.to_string_lossy()), "restore": self.restore })
    }

    fn human(&self) -> String {
        let mut text = format!("{:<8} {} [{}]", self.outcome, self.check, self.scope);
        text.push_str(&format!("\n    {}", self.reason));
        if let Some(p) = &self.path {
            text.push_str(&format!("\n    at {}", shown_path(p)));
        }
        if let Some(b) = &self.backup {
            text.push_str(&format!("\n    backup {}", shown_path(b)));
        }
        if let Some(r) = &self.restore {
            text.push_str(&format!("\n    $ {r}"));
        }
        text
    }
}

/// A path on one line.
fn shown_path(p: &Path) -> String {
    p.to_string_lossy().chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// A path as an argument of a command.
fn arg(p: &Path) -> String {
    sh_quote(&p.to_string_lossy())
}

/// An address without what lets somebody in: no password, no token, no query.
fn shown_url(url: &str) -> String {
    let url: String = url.trim().chars().filter(|c| !c.is_control()).collect();
    let plain = match url.split_once("://") {
        Some((scheme, rest)) => {
            let rest = rest.split(['?', '#']).next().unwrap_or_default();
            let (auth, path) = rest.split_once('/').map_or((rest, None), |(a, p)| (a, Some(p)));
            let (user, host) = auth.rsplit_once('@').map_or((None, auth), |(u, h)| (Some(u), h));
            // the user of an ssh address names an account; of any other it may be a token
            let user = user.filter(|u| scheme.eq_ignore_ascii_case("ssh") && !u.contains(':'));
            let user = user.map(|u| format!("{u}@")).unwrap_or_default();
            format!("{scheme}://{user}{host}{}", path.map(|p| format!("/{p}")).unwrap_or_default())
        }
        None => match url.split_once('@') {
            Some((user, rest)) if user.contains(':') => rest.to_string(),
            _ => url,
        },
    };
    spruce_vcs_core::safe::scrub(&plain)
}

/// How a person starts this very spruce: `spruce` when that is it, else its path.
fn me(facts: &Facts) -> String {
    let same = |p: &PathBuf| p.canonicalize().ok() == facts.exe.canonicalize().ok();
    if facts.on_path.as_ref().is_some_and(same) { "spruce".into() } else { arg(&facts.exe) }
}

// ---- asking ----

/// Until when a probe may go on.
#[derive(Clone, Copy)]
pub struct Limit {
    until: Instant,
}

/// What became of a process.
pub enum Ran {
    Done {
        ok: bool,
        code: Option<i32>,
        out: Vec<u8>,
        err: Vec<u8>,
    },
    Timeout,
    /// It could not be started.
    Missing,
}

impl Ran {
    /// What it printed, when it succeeded.
    pub fn text(self) -> Option<String> {
        match self {
            Ran::Done { ok: true, out, .. } => Some(String::from_utf8_lossy(&out).into_owned()),
            _ => None,
        }
    }
}

/// The process groups the probes started and that still run.
static RUNNING: Mutex<Vec<i32>> = Mutex::new(Vec::new());
/// The time is over, or the person stopped spruce: nothing more is started.
static OVER: AtomicBool = AtomicBool::new(false);

fn stop_group(group: i32) {
    // SAFETY: a process group this process made; it is not reaped before it leaves `RUNNING`
    unsafe { libc::killpg(group, libc::SIGKILL) };
}

/// Stop what the probes started, and nothing else.
fn stop_all() {
    if let Ok(mut all) = RUNNING.lock() {
        OVER.store(true, Ordering::SeqCst);
        all.drain(..).for_each(stop_group);
    }
}

impl Limit {
    /// Run a program without a terminal, a window or an answer to its questions; stop it, with all it started, when the
    /// time is over.
    pub fn run(self, c: &mut Command) -> Ran {
        self.run_with(c, None)
    }

    pub fn run_with(self, c: &mut Command, input: Option<Vec<u8>>) -> Ran {
        c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: `setsid` may be called between fork and exec
        unsafe {
            c.pre_exec(|| {
                // a session of its own has no terminal to ask on, and is a group that can be stopped as a whole
                libc::setsid();
                Ok(())
            })
        };
        let child = {
            let Ok(mut all) = RUNNING.lock() else { return Ran::Missing };
            if OVER.load(Ordering::SeqCst) || Instant::now() >= self.until {
                return Ran::Timeout;
            }
            let mut tries = 0;
            let child = loop {
                match c.spawn() {
                    // somebody is writing the program just now
                    Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 20 => {
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    r => break r,
                }
            };
            let Ok(child) = child else { return Ran::Missing };
            all.push(child.id() as i32);
            child
        };
        self.wait(child, input)
    }

    fn wait(self, mut child: Child, input: Option<Vec<u8>>) -> Ran {
        if let (Some(mut to), Some(bytes)) = (child.stdin.take(), input) {
            std::thread::spawn(move || {
                let _ = std::io::Write::write_all(&mut to, &bytes);
            });
        }
        let mut said = [Said::on(child.stdout.take()), Said::on(child.stderr.take())];
        let group = child.id() as i32;
        let gone = || {
            if let Ok(mut all) = RUNNING.lock() {
                all.retain(|g| *g != group);
            }
        };
        let status = loop {
            // (not reaped: until then the number stays its own)
            let over = ended(group);
            // what it wrote is in the pipes when it has ended: an answer is whole then, however busy the machine is, and
            // what left the group and still holds them is not waited for
            said.iter_mut().for_each(Said::read);
            if over {
                // what it left behind was started for it too, and has nobody to work for now
                stop_group(group);
                gone();
                break child.wait();
            }
            if Instant::now() >= self.until {
                stop_group(group);
                gone();
                let _ = child.wait();
                return Ran::Timeout;
            }
            wait_for_more(&said, 4);
        };
        let Ok(status) = status else { return Ran::Missing };
        let [out, err] = said.map(|s| s.bytes);
        Ran::Done { ok: status.success(), code: status.code(), out, err }
    }
}

/// The process ended; it stays there to be reaped.
fn ended(pid: i32) -> bool {
    // SAFETY: `info` is a plain structure the call fills in
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let how = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, how) != 0 || info.si_signo != 0
    }
}

/// What a program says on one of its pipes. Reading it never waits.
struct Said {
    /// Nothing after its end, and when there is more than anybody reads.
    from: Option<std::fs::File>,
    bytes: Vec<u8>,
}

impl Said {
    fn on(pipe: Option<impl Into<OwnedFd>>) -> Said {
        let from = pipe.map(|p| std::fs::File::from(p.into()));
        if let Some(f) = &from {
            // SAFETY: the flags of a descriptor that is open; this end of the pipe is nobody else's
            unsafe {
                let flags = libc::fcntl(f.as_raw_fd(), libc::F_GETFL);
                libc::fcntl(f.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
        Said { from, bytes: vec![] }
    }

    /// Take what is there by now. A pipe holds less than is taken here at most, so that is all of it; and somebody who
    /// writes on and on does not keep us.
    fn read(&mut self) {
        let mut some = [0; 64 << 10];
        for _ in 0..64 {
            let Some(from) = &mut self.from else { return };
            match from.read(&mut some) {
                Ok(n) if n > 0 && self.bytes.len() < MAX_ANSWER => self.bytes.extend_from_slice(&some[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                _ => self.from = None,
            }
        }
    }
}

/// Until one of them has more to read or its end, at most this long.
fn wait_for_more(said: &[Said], ms: i32) {
    let fd = |f: &std::fs::File| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let mut open: Vec<libc::pollfd> = said.iter().filter_map(|s| s.from.as_ref()).map(fd).collect();
    // SAFETY: the list is as long as is said
    unsafe { libc::poll(open.as_mut_ptr(), open.len() as libc::nfds_t, ms) };
}

/// git here, asked in a way that starts no daemon, stops none and shows no window.
fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir).args(["-c", "core.fsmonitor=false"]);
    quiet(&mut c);
    c
}

/// Nobody is there to answer.
fn quiet(c: &mut Command) {
    c.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0").env("GIT_ASKPASS", "").env("GCM_INTERACTIVE", "never");
    c.env("GIT_OPTIONAL_LOCKS", "0").env("SSH_ASKPASS_REQUIRE", "never").env_remove("SSH_ASKPASS");
    c.env("GH_PROMPT_DISABLED", "1").env("GH_NO_UPDATE_NOTIFIER", "1").env("NO_COLOR", "1");
}

/// A part of the report from this binary in a process of its own.
fn part(name: &str, cwd: &Path, limit: Limit) -> Option<Value> {
    part_with(name, cwd, limit, None)
}

/// [`part`], with this ssh for its git.
fn part_with(name: &str, cwd: &Path, limit: Limit, ssh: Option<&str>) -> Option<Value> {
    let mut c = Command::new(std::env::current_exe().ok()?);
    c.current_dir(cwd).args(["--json", "doctor", "--part", name]);
    c.env("SPRUCE_DOCTOR_MS", limit.until.saturating_duration_since(Instant::now()).as_millis().to_string());
    c.envs(ssh.map(|s| ("GIT_SSH_COMMAND", s)));
    quiet(&mut c);
    serde_json::from_str(&limit.run(&mut c).text()?).ok()
}

type Probe = Box<dyn FnOnce(Limit) + Send>;

/// Do the probes, a few at a time, until all are done or `end` has come; what they started is stopped then.
fn round(probes: Vec<Probe>, end: Instant, each: Duration) {
    let (tx, rx) = mpsc::channel();
    let total = probes.len();
    let queue = Arc::new(Mutex::new(VecDeque::from(probes)));
    for _ in 0..WORKERS.min(total) {
        let (queue, tx) = (queue.clone(), tx.clone());
        std::thread::spawn(move || {
            loop {
                let Some(probe) = queue.lock().ok().and_then(|mut q| q.pop_front()) else { return };
                let now = Instant::now();
                if now < end {
                    probe(Limit { until: end.min(now + each) });
                }
                if tx.send(()).is_err() {
                    return;
                }
            }
        });
    }
    // a little longer than the probes have: they say themselves that their time is over
    let last = end + Duration::from_millis(150);
    for _ in 0..total {
        if rx.recv_timeout(last.saturating_duration_since(Instant::now())).is_err() {
            break;
        }
    }
    if let Ok(mut q) = queue.lock() {
        q.clear();
    }
}

/// `SPRUCE_TEST_DOCTOR="<name>=<value>;..."`, for tests: `probe_ms`, `round_ms` and `space.<volume>` (bytes). Does
/// nothing in a release build.
fn test_value(name: &str) -> Option<u64> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let spec = std::env::var("SPRUCE_TEST_DOCTOR").ok()?;
    spec.split(';').filter_map(|s| s.split_once('=')).find(|(k, _)| *k == name)?.1.parse().ok()
}

// ---- what is known ----

/// The repository here.
#[derive(Clone, Debug, Default)]
pub enum Place {
    /// It was not found out in time.
    #[default]
    Unknown,
    /// There is none.
    None,
    Bare(Value),
    /// There is one, and it cannot be used.
    Broken(Value),
    Open(Value),
}

/// Everything the report is made of.
#[derive(Clone, Default)]
pub struct Facts {
    cwd: PathBuf,
    exe: PathBuf,
    /// `spruce` in `PATH`.
    on_path: Option<PathBuf>,
    git: Option<machine::Version>,
    place: Place,
    /// The merge drivers in git's config; `None`: not found out.
    drivers: Option<Vec<(String, String)>>,
    attributes: Option<machine::Attributes>,
    /// The version of each spruce hooks, drivers or `PATH` lead to.
    versions: BTreeMap<PathBuf, machine::Version>,
    volumes: BTreeMap<&'static str, machine::Volume>,
    daemons: Option<Value>,
    contents: Option<Value>,
    journal: Option<Value>,
    /// The space journals take, and how they are pruned.
    space: Option<Value>,
    project: Option<remote::Reach>,
    journal_remote: Option<remote::Reach>,
    project_seen: Option<remote::Seen>,
    /// What the project's remote has of journals and records, who can read it there and what a push sends.
    publications: Option<Value>,
    journal_seen: Option<remote::Seen>,
    signing: Option<remote::Signing>,
    /// Files spruce installs that git tracks here (relative to the root); `None`: not found out.
    tracked: Option<Vec<String>>,
    agents: Vec<agents::Found>,
}

impl Facts {
    /// The open repository's own facts.
    fn repo(&self) -> Option<&Value> {
        match &self.place {
            Place::Open(v) => Some(v),
            _ => None,
        }
    }

    fn root(&self) -> Option<PathBuf> {
        Some(PathBuf::from(self.repo()?["root"].as_str()?))
    }

    /// Set up with spruce: what does not work here is in the way of the work.
    fn is_spruce(&self) -> bool {
        self.repo().is_some_and(|r| r["spruce"] == true)
    }

    /// Who can see the project's repository. What pushes go by comes first: the checks must not contradict it.
    fn seen_by(&self) -> Option<remote::Seen> {
        match self.publications.as_ref().and_then(|p| p["destination"]["visibility"].as_str()) {
            Some("public") => Some(remote::Seen::Public),
            Some("private") => Some(remote::Seen::Private),
            _ => self.project_seen,
        }
    }

    /// Where the agents keep their files, read now.
    fn look_at_agents(&mut self) {
        self.agents = agents::look(self.root().as_deref());
    }
}

type Shared = Arc<Mutex<Facts>>;

/// A probe that leaves what it found in the facts.
fn asks<T: 'static>(
    facts: &Shared,
    ask: impl FnOnce(Limit) -> T + Send + 'static,
    keep: impl FnOnce(&mut Facts, T) + Send + 'static,
) -> Probe {
    let facts = facts.clone();
    Box::new(move |limit| {
        let found = ask(limit);
        if let Ok(mut f) = facts.lock() {
            keep(&mut f, found);
        }
    })
}

fn gather_facts(cwd: PathBuf) -> Facts {
    let ms = |name: &str, usual: Duration| test_value(name).map_or(usual, Duration::from_millis);
    let (each, end) = (ms("probe_ms", PROBE), Instant::now() + ms("round_ms", ROUND));
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("spruce"));
    let facts: Shared =
        Arc::new(Mutex::new(Facts { cwd: cwd.clone(), exe, on_path: machine::in_path("spruce"), ..Facts::default() }));
    let known = |f: &Shared| f.lock().map(|f| f.clone()).unwrap_or_default();

    // first what the other questions depend on
    let (a, b) = (cwd.clone(), cwd.clone());
    let first = vec![
        asks(&facts, machine::git_version, |f, v| f.git = Some(v)),
        asks(&facts, move |l| part("place", &a, l), |f, v| f.place = v.map(machine::place).unwrap_or_default()),
        asks(&facts, move |l| machine::drivers(&b, l), |f, v| f.drivers = v),
    ];
    round(first, end, each);
    if let Ok(mut f) = facts.lock() {
        f.look_at_agents();
    }

    // then everything else at once
    let now = known(&facts);
    if let Place::Open(v) | Place::Bare(v) | Place::Broken(v) = &now.place
        && v["safe"] == true
    {
        crate::safe::turn_on();
    }
    let mut rest: Vec<Probe> = vec![];
    if cfg!(target_os = "macos") {
        let cwd = cwd.clone();
        rest.push(asks(&facts, move |l| part("daemons", &cwd, l), |f, v| f.daemons = v));
    } else {
        rest.push(asks(&facts, |_| daemons_part(vec![]), |f, v| f.daemons = Some(v)));
    }
    for program in machine::programs(&now) {
        let p = program.clone();
        let keep = move |f: &mut Facts, v| {
            f.versions.insert(program, v);
        };
        rest.push(asks(&facts, move |l| machine::spruce_version(&p, l), keep));
    }
    for (name, paths) in machine::volumes(&now) {
        let keep = move |f: &mut Facts, v| {
            f.volumes.insert(name, v);
        };
        rest.push(asks(&facts, move |_| machine::volume(name, &paths), keep));
    }
    let at = now.root().unwrap_or_else(|| cwd.clone());
    rest.push(asks(&facts, move |l| remote::signing(&at, l), |f, v| f.signing = Some(v)));
    if let (Some(r), Some(root)) = (now.repo(), now.root()) {
        rest.extend(remote::probes(&facts, r, &root));
        type Keep = fn(&mut Facts, Option<Value>);
        let parts: [(&str, Keep); 3] =
            [("contents", |f, v| f.contents = v), ("journal", |f, v| f.journal = v), ("space", |f, v| f.space = v)];
        for (name, keep) in parts {
            let root = root.clone();
            rest.push(asks(&facts, move |l| part(name, &root, l), keep));
        }
        let at = root.clone();
        rest.push(asks(&facts, move |l| machine::attributes(&at, l), |f, v| f.attributes = v));
        rest.push(asks(&facts, move |l| agents::tracked(&root, l), |f, v| f.tracked = v));
    }
    round(rest, end, each);
    stop_all();
    known(&facts)
}

/// The facts as checks, always in the same order.
fn judge(f: &Facts) -> Vec<Check> {
    let mut all = machine::checks(f);
    all.extend(agents::checks(f));
    all.extend(remote::checks(f));
    all.push(publications::check(f));
    all.extend(journal::checks(f));
    all
}

// ---- the report ----

/// The exit code: 0 without blockers, 6 when every blocker is about the network or the login, else 1.
fn exit_code(checks: &[Check]) -> i32 {
    let mut blockers = checks.iter().filter(|c| c.is_problem() && c.severity == Severity::Blocker);
    match blockers.next() {
        None => 0,
        Some(first) if first.cause.is_some() && blockers.all(|c| c.cause.is_some()) => NETWORK,
        Some(_) => GENERAL,
    }
}

/// The report as one text and one JSON object that say the same.
fn report(f: &Facts, checks: &[Check], repairs: &[Repair], fix: bool) -> Out {
    let of = |s: Severity| checks.iter().filter(|c| c.status != Status::NotApplicable && c.severity == s).count();
    let is = |s: Status| checks.iter().filter(|c| c.status == s).count();
    let (ok, warnings, blockers) = (of(Severity::Ok), of(Severity::Warning), of(Severity::Blocker));
    let (incomplete, not_applicable) = (is(Status::Incomplete), is(Status::NotApplicable));
    let mut commands: Vec<String> = vec![];
    for c in checks.iter().flat_map(|c| &c.commands) {
        if !commands.contains(c) {
            commands.push(c.clone());
        }
    }
    let mut human = format!(
        "spruce doctor: {blockers} blocker(s), {warnings} warning(s) ({incomplete} incomplete), {ok} ok, \
         {not_applicable} not applicable"
    );
    // what is in the way first; the order of the checks otherwise
    let mut order: Vec<&Check> = checks.iter().collect();
    let rank = |c: &Check| match (c.status, c.severity) {
        (Status::NotApplicable, _) => 3,
        (_, Severity::Blocker) => 0,
        (_, Severity::Warning) => 1,
        _ => 2,
    };
    order.sort_by_key(|c| rank(c));
    for c in order {
        human.push_str(&format!("\n{}", c.human()));
    }
    if fix {
        let n = |o: &str| repairs.iter().filter(|r| r.outcome == o).count();
        human.push_str(&format!(
            "\n--fix: {} repaired, {} skipped, {} failed",
            n("repaired"),
            n("skipped"),
            n("failed")
        ));
        repairs.iter().for_each(|r| human.push_str(&format!("\n{}", r.human())));
    }
    let daemons = f.daemons.clone().unwrap_or_else(|| json!({ "fsmonitor_daemons": [], "leaked": 0 }));
    let mut data = json!({ "fsmonitor_daemons": daemons["fsmonitor_daemons"], "leaked": daemons["leaked"],
                           "fixed": fix });
    // only what was found out: a missing field is not a clean answer
    for key in ["tracked_secrets", "records", "unrecorded"] {
        if let Some(v) = f.contents.as_ref().and_then(|c| c.get(key)) {
            data[key] = v.clone();
        }
    }
    if let Some(v) = f.space.as_ref().and_then(|s| s.get("journal_space")) {
        data["journal_space"] = v.clone();
    }
    if let Some(v) = publications::facts(f) {
        data["publications"] = v;
    }
    data["journal"] = journal::facts(f);
    data["checks"] = checks.iter().map(Check::json).collect();
    data["totals"] = json!({ "ok": ok, "warning": warnings, "blocker": blockers, "incomplete": incomplete,
                             "not_applicable": not_applicable });
    data["repairs"] = repairs.iter().map(Repair::json).collect();
    let mut out = Out::new(human, data);
    out.next = commands;
    out
}

/// `spruce doctor [--fix]`: prints the report and returns the exit code.
pub fn main(fix: bool, name: Option<&str>, json: bool, when: color::When) -> i32 {
    if let Some(name) = name {
        println!("{}", part_of(name));
        return 0;
    }
    stop_with_us();
    let mut facts = gather_facts(crate::cwd());
    let mut checks = judge(&facts);
    let mut repairs = vec![];
    if fix {
        OVER.store(false, Ordering::SeqCst);
        repairs = fix::repair(&mut facts, &checks);
        checks = judge(&facts);
        fix::verify(&mut repairs, &checks);
    }
    let code = exit_code(&checks);
    let out = crate::safe::shown_out(report(&facts, &checks, &repairs, fix));
    if json {
        let doc = if code == 0 {
            spruce_vcs_core::output::ok_json(&out)
        } else {
            let blockers: Vec<&str> =
                checks.iter().filter(|c| c.severity == Severity::Blocker).map(|c| c.id.as_str()).collect();
            let kind = if code == NETWORK { "doctor_network" } else { "doctor_blocked" };
            let mut e = Error::new(code, kind, format!("in the way: {}", blockers.join(", "))).data(out.data.clone());
            e.next = out.next.clone();
            spruce_vcs_core::output::err_json(&e)
        };
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    } else if color::stdout(when) {
        println!("{}", color::paint(&out.human));
    } else {
        println!("{}", out.human);
    }
    code
}

/// The person stops spruce: what the probes started goes with it.
fn stop_with_us() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    if let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGHUP, SIGINT, SIGTERM]) {
        std::thread::spawn(move || {
            if let Some(s) = signals.forever().next() {
                stop_all();
                std::process::exit(128 + s);
            }
        });
    }
}

fn daemons_part(list: Vec<spruce_vcs_core::fsmonitor::Daemon>) -> Value {
    let out = spruce_vcs_core::fsmonitor::doctor_out(&list, false);
    let mut v = out.data;
    (v["human"], v["next"]) = (json!(out.human), json!(out.next));
    v
}

/// `spruce doctor --part NAME`, run by [`part`].
fn part_of(name: &str) -> Value {
    let ms = std::env::var("SPRUCE_DOCTOR_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(PROBE.as_millis() as u64);
    // a little earlier than it would be stopped, so that what is known by then is told
    let until = Instant::now() + Duration::from_millis(ms * 8 / 10);
    match name {
        "place" => machine::place_part(),
        "daemons" => daemons_part(spruce_vcs_core::fsmonitor::daemons()),
        "contents" => journal::contents_part(),
        "journal" => journal::missing_part(until),
        "space" => journal::space_part(),
        "publications" => publications::part(until),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An open repository set up with spruce, of which nothing else was found out.
    fn only_opened() -> Facts {
        let repo = json!({
            "root": "/x", "git_dir": "/x/.git", "common_dir": "/x/.git", "spruce": true, "remote": "origin",
            "has_remote": true, "fetch_urls": ["git@h:o/r"], "push_urls": ["git@h:o/r"],
            "journal": { "enabled": true, "push": "all",
                         "active": { "mode": "remote", "dir": "/x/.git/j", "url": "git@h:o/j" } },
        });
        Facts { place: Place::Open(repo), ..Facts::default() }
    }

    /// What no probe answered in time is told as that by every check, and never as good.
    #[test]
    fn nothing_that_was_not_found_out_is_fine() {
        let f = only_opened();
        let checks = judge(&f);
        let mut late: Vec<&str> = checks.iter().filter(|c| c.outcome == "timeout").map(|c| c.id.as_str()).collect();
        late.sort();
        let want = [
            "access.git",
            "access.journal",
            "access.spruce",
            "access.temp",
            "access.worktree",
            "attributes",
            "disk.git",
            "disk.journal",
            "disk.worktree",
            "driver.code",
            "driver.lock",
            "fsmonitor",
            "git.version",
            "journal.queue",
            "journal.space",
            "journal.transcripts",
            "journal.unsent",
            "paths.secrets",
            "publications",
            "remote.journal",
            "remote.project",
            "repository.metadata",
            "signing",
            "visibility.journal",
            "visibility.project",
        ];
        assert_eq!(late, want);
        for c in checks.iter().filter(|c| c.outcome == "timeout") {
            assert_eq!((c.severity, c.status), (Severity::Warning, Status::Incomplete), "{c:?}");
        }
        assert_eq!(exit_code(&checks), 0);
        // the text and the JSON have each of them
        let out = report(&f, &checks, &[], false);
        for (c, v) in checks.iter().zip(out.data["checks"].as_array().unwrap()) {
            assert!(out.human.contains(&format!("{} [{}] {}", c.id, c.scope, c.outcome)), "{c:?}");
            assert_eq!((v["id"].as_str(), v["outcome"].as_str()), (Some(c.id.as_str()), Some(c.outcome)));
        }
    }

    /// What no test can make a machine do: a file system that does not say its room, a reason of the core that has no
    /// words here, daemons where there are none.
    #[test]
    fn answers_machines_seldom_give() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file");
        std::fs::write(&file, "").unwrap();
        let mut f = only_opened();
        let find = |f: &Facts, id: &str| judge(f).into_iter().find(|c| c.id == id).unwrap();
        for name in ["worktree", "git", "spruce", "journal"] {
            f.volumes.insert(name, machine::Volume::default());
            if name != "spruce" {
                let c = find(&f, &format!("disk.{name}"));
                assert_eq!((c.outcome, c.status, c.commands.len()), ("unknown", Status::Incomplete, 1), "{name}");
            }
            // a file where the folder has to be
            f.volumes.insert(name, machine::volume(name, std::slice::from_ref(&file)));
            let c = find(&f, &format!("access.{name}"));
            assert_eq!((c.outcome, c.severity, c.path), ("not_a_directory", Severity::Blocker, Some(file.clone())));
        }
        let Place::Open(repo) = &mut f.place else { unreachable!() };
        (repo["journal"]["active"], repo["journal"]["problem"]) = (Value::Null, json!("SECRET"));
        let c = find(&f, "journal.mode");
        assert_eq!((c.outcome, c.severity), ("unusable", Severity::Blocker));
        assert!(!c.reason.contains("SECRET") && c.commands.len() == 1, "{c:?}");
        f.daemons = Some(daemons_part(vec![]));
        let c = find(&f, "fsmonitor");
        let want = if cfg!(target_os = "macos") { "none_leaked" } else { "not_applicable" };
        assert_eq!((c.outcome, c.severity), (want, Severity::Ok));
    }

    #[test]
    fn exit_codes_of_mixed_blockers() {
        let net = || Check::blocker("remote.project", "repository", "offline", "x").because(Cause::Network);
        let auth = || Check::blocker("remote.journal", "repository", "auth", "x").because(Cause::Auth);
        let other = || Check::blocker("git.version", "machine", "old", "x");
        let fine = || Check::ok("a", "machine", "ok", "x");
        let warn = || Check::warning("b", "machine", "w", "x");
        let skip = || Check::not_applicable("c", "machine", "x");
        let late = || Check::timed_out("d", "machine", "x");
        assert_eq!(exit_code(&[fine(), warn(), skip(), late()]), 0);
        assert_eq!(exit_code(&[fine(), net(), auth(), warn()]), 6);
        assert_eq!(exit_code(&[net(), other()]), 1);
        assert_eq!(exit_code(&[other()]), 1);
    }

    #[test]
    fn addresses_are_shown_without_what_opens_them() {
        for (url, want) in [
            ("https://me:SECRET@github.com/o/r.git", "https://github.com/o/r.git"),
            ("https://SECRET@github.com/o/r.git?x=SECRET#SECRET", "https://github.com/o/r.git"),
            ("ssh://git@host:22/o/r", "ssh://git@host:22/o/r"),
            ("ssh://git:SECRET@host/o/r", "ssh://host/o/r"),
            ("git@github.com:o/r.git", "git@github.com:o/r.git"),
            ("me:SECRET@host:o/r", "host:o/r"),
            ("/a/b c", "/a/b c"),
        ] {
            assert_eq!(shown_url(url), want);
        }
    }

    #[test]
    fn a_probe_is_stopped_with_everything_it_started() {
        let tmp = tempfile::tempdir().unwrap();
        let mark = tmp.path().join("late");
        let mut c = Command::new("sh");
        c.args(["-c", &format!("(sleep 1; touch {}) & sleep 30", arg(&mark))]);
        let start = Instant::now();
        let ran = Limit { until: start + Duration::from_millis(200) }.run(&mut c);
        assert!(matches!(ran, Ran::Timeout) && start.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!mark.exists(), "what it started went on");
        // one that ends leaves its answer, also when something keeps its output open
        let mut c = Command::new("sh");
        c.args(["-c", &format!("(sleep 1; touch {}) & echo hi; exit 3", arg(&mark))]);
        let ran = Limit { until: Instant::now() + PROBE }.run(&mut c);
        assert!(matches!(ran, Ran::Done { ok: false, code: Some(3), out, .. } if out == b"hi\n"));
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!mark.exists(), "what it left behind went on");
    }

    #[test]
    fn an_answer_is_whole_when_the_program_has_ended() {
        let say = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            Limit { until: Instant::now() + Duration::from_secs(60) }.run(&mut c)
        };
        // more than a pipe holds, on both of them
        let ran = say("head -c 3000000 /dev/zero; head -c 2000000 /dev/zero >&2");
        assert!(
            matches!(&ran, Ran::Done { ok: true, out, err, .. } if (out.len(), err.len()) == (3_000_000, 2_000_000))
        );
        // nobody came to read while it ran
        let mut c = Command::new("sh");
        c.args(["-c", "echo out; echo err >&2"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        c.process_group(0);
        let child = c.spawn().unwrap();
        while !ended(child.id() as i32) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let ran = Limit { until: Instant::now() + PROBE }.wait(child, None);
        assert!(matches!(ran, Ran::Done { ok: true, out, err, .. } if out == b"out\n" && err == b"err\n"));
    }
}
