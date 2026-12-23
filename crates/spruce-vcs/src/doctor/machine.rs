//! The machine and the repository: git, the spruce programs, room and access, the merge drivers and the rules that ask
//! for them, fsmonitor daemons, tracked secrets, records.

use super::*;
use spruce_vcs_core::lockmerge::{self, DRIVERS, DriverConfig};

/// The oldest git spruce works with, as `install.sh` asks for it (`git merge-tree --write-tree`).
pub const MIN_GIT: (u32, u32) = (2, 38);
/// Less room than this is worth a warning.
const LITTLE: u64 = 1 << 30;

/// What a program says its version is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Version {
    Known(String),
    Missing,
    /// It ran, but said nothing that is a version.
    Unclear,
    Timeout,
}

impl Version {
    /// From the output of `<name> --version`. Only a version is kept of it, whatever else the program prints.
    fn of(ran: Ran, name: &str) -> Version {
        let (out, ok) = match ran {
            Ran::Missing => return Version::Missing,
            Ran::Timeout => return Version::Timeout,
            Ran::Done { out, ok, .. } => (String::from_utf8_lossy(&out).into_owned(), ok),
        };
        let line = out.lines().next().unwrap_or_default();
        let shape = regex::Regex::new(r"^\d{1,5}(\.\d{1,5}){1,3}( \([0-9a-f]{7,40}\))?").expect("pattern");
        match line.strip_prefix(name).and_then(|r| shape.find(r.trim_start())) {
            Some(v) if ok => Version::Known(v.as_str().to_string()),
            _ => Version::Unclear,
        }
    }
}

pub fn git_version(limit: Limit) -> Version {
    let mut c = Command::new("git");
    c.arg("--version");
    quiet(&mut c);
    Version::of(limit.run(&mut c), "git version")
}

pub fn spruce_version(program: &Path, limit: Limit) -> Version {
    let mut c = Command::new(program);
    c.arg("--version");
    quiet(&mut c);
    Version::of(limit.run(&mut c), "spruce")
}

pub fn is_executable(p: &Path) -> bool {
    p.is_file() && may(p, libc::X_OK)
}

/// The program a shell here would start for `name`.
pub fn in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| crate::cwd().join(d).join(name)).find(|p| is_executable(p))
}

fn may(p: &Path, how: libc::c_int) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
    // SAFETY: a string that ends with NUL
    unsafe { libc::access(c.as_ptr(), how) == 0 }
}

// ---- the repository ----

/// `spruce doctor --part place`: which repository this is, or why it cannot be used. Opening it does what opening it
/// always does (safe mode, the protection of local records).
pub fn place_part() -> Value {
    let repo = crate::open_repo();
    let cwd = crate::cwd();
    let mut c = Command::new("git");
    c.current_dir(&cwd).args(["rev-parse", "--is-bare-repository", "--absolute-git-dir"]);
    quiet(&mut c);
    let Ok(said) = c.stdin(Stdio::null()).output() else { return json!({ "state": "unknown" }) };
    let safe = crate::safe::on();
    let out = String::from_utf8_lossy(&said.stdout).into_owned();
    if !said.status.success() {
        // where git should have found one
        let found = cwd.ancestors().find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok()).map(Path::to_path_buf);
        let named = std::env::var_os("GIT_DIR").filter(|d| !d.is_empty()).map(|d| cwd.join(d));
        let err = String::from_utf8_lossy(&said.stderr).into_owned();
        let why = if err.contains("dubious ownership") {
            "owner"
        } else if err.contains("bad config") || err.contains("bad numeric config") || err.contains("bad boolean config")
        {
            "git_config"
        } else if found.as_ref().is_some_and(|d| d.join(".git").is_file()) {
            "worktree_link"
        } else {
            "damaged"
        };
        let Some(at) = named.or(found.clone()) else {
            // (a bare one of somebody else has no `.git`)
            let state = if why == "owner" { "broken" } else { "none" };
            return json!({ "state": state, "why": why, "root": cwd, "safe": safe });
        };
        return json!({ "state": "broken", "why": why, "root": at, "line": line_of(&err), "safe": safe });
    }
    let git_dir = out.lines().nth(1).unwrap_or_default().to_string();
    let repo = match repo {
        Ok(r) => r,
        Err(e) if e.slug == "not_a_repo" => return json!({ "state": "bare", "git_dir": git_dir, "safe": safe }),
        Err(e) => {
            let why = if crate::safe::is_policy(&e) || e.slug == "bad_safe_policy" { "safe_policy" } else { "config" };
            return json!({ "state": "broken", "why": why, "root": cwd, "git_dir": git_dir, "safe": safe,
                           "line": line_of(&e.message) });
        }
    };
    // (without what opens them: git is asked by the name of the remote)
    let ask = |args: &[&str]| -> Vec<String> {
        repo.git.run(args).map(|o| o.lines().map(shown_url).collect()).unwrap_or_default()
    };
    let j = &repo.config.journal;
    // (none: who can read the project's remote decides)
    let push = spruce_vcs_core::visibility::chosen(&repo);
    let push_by = push.as_ref().map(spruce_vcs_core::visibility::source_text);
    let has_remote = repo.has_remote();
    let (active, problem) = match spruce_vcs_core::journal_store::active_place(&repo) {
        Ok(a) => (json!({ "id": a.id, "mode": a.mode.as_str(), "dir": a.dir, "url": a.url }), None),
        Err(e) => (Value::Null, Some(e.slug.clone())),
    };
    json!({
        "state": "open", "safe": repo.is_safe(), "root": repo.root, "git_dir": repo.git_dir,
        "common_dir": repo.common_dir, "spruce": repo.is_spruce(), "remote": repo.remote, "has_remote": has_remote,
        "fetch_urls": if has_remote { ask(&["remote", "get-url", "--all", &repo.remote]) } else { vec![] },
        "push_urls": if has_remote { ask(&["remote", "get-url", "--push", "--all", &repo.remote]) } else { vec![] },
        "local_records": repo.local_records(),
        "journal": { "enabled": j.enabled, "mode": j.mode, "push": push.map(|p| p.push), "push_by": push_by,
                     "active": active, "problem": problem, "remote_ignored": j.remote_ignored },
    })
}

/// The number in "line 12" of a message; nothing else of it is told, for it may quote the file.
fn line_of(message: &str) -> Option<u64> {
    let at = regex::Regex::new(r"line (\d{1,9})\b").expect("pattern");
    at.captures(message)?[1].parse().ok()
}

pub fn place(v: Value) -> Place {
    match v["state"].as_str() {
        Some("open") => Place::Open(v),
        Some("bare") => Place::Bare(v),
        Some("broken") => Place::Broken(v),
        Some("none") => Place::None,
        _ => Place::Unknown,
    }
}

fn repository(f: &Facts) -> Check {
    const ID: &str = "repository";
    let v = match &f.place {
        Place::Unknown if matches!(f.git, Some(Version::Missing)) => {
            return Check::incomplete(ID, ID, "unknown", "without git nothing can be said of the repository here");
        }
        Place::Unknown => {
            return Check::timed_out(ID, ID, "git").at(&f.cwd).run(format!("git -C {} status", arg(&f.cwd)));
        }
        Place::None => {
            return Check::not_applicable(ID, ID, "not inside a git repository: only the machine is checked");
        }
        Place::Bare(v) => {
            let why = "a git directory without a worktree: only what programs merging in it need is checked";
            return Check::ok(ID, ID, "bare", why).at(v["git_dir"].as_str().unwrap_or_default());
        }
        Place::Open(_) => {
            let root = f.root().unwrap_or_default();
            if f.is_spruce() {
                return Check::ok(ID, ID, "open", "git and spruce can open it").at(root);
            }
            let why = "a git repository that is not set up with spruce: hooks do nothing in it";
            return Check::warning(ID, ID, "not_set_up", why)
                .run(format!("cd {} && {} init", arg(&root), me(f)))
                .at(root);
        }
        Place::Broken(v) => v,
    };
    let root = PathBuf::from(v["root"].as_str().unwrap_or_default());
    let line = v["line"].as_u64().map(|l| format!(" (line {l})")).unwrap_or_default();
    let status = format!("git -C {} status", arg(&root));
    let (outcome, why, command) = match v["why"].as_str().unwrap_or_default() {
        "owner" => (
            "other_owner",
            "git refuses this repository because it belongs to another user; trust it only if you know who that is".into(),
            format!("git config --global --add safe.directory {}", arg(&root)),
        ),
        "git_config" => ("bad_git_config", format!("a git config file cannot be read{line}: correct it"), status),
        "worktree_link" => (
            "broken_link",
            "the .git file here points to a git directory that is not there; run the command in the main worktree if the \
             repository was moved"
                .into(),
            format!("git worktree repair {}", arg(&root)),
        ),
        "safe_policy" => (
            "bad_safe_policy",
            format!("the rules of safe mode in the spruce config cannot be read{line}: nothing is stored until they can"),
            format!("cd {} && {} safe check", arg(&root), me(f)),
        ),
        "config" => (
            "bad_config",
            format!("the spruce config cannot be used{line}: .spruce/config.toml or spruce/config.toml in the git directory"),
            format!("cd {} && {} status", arg(&root), me(f)),
        ),
        _ => ("damaged", "there is a git directory here that git does not accept as a repository".into(), status),
    };
    Check::blocker(ID, ID, outcome, why).at(root).run(command)
}

// ---- room and access ----

/// A folder the work writes to.
#[derive(Clone, Debug, Default)]
pub struct Volume {
    path: PathBuf,
    /// Bytes this user may still write; `None`: the system does not say.
    free: Option<u64>,
    /// What is in the way of reading and writing, and where.
    denied: Option<(&'static str, PathBuf)>,
}

/// The folders to look at: what they are called, and the paths that have to be usable (the first one tells the volume).
pub fn volumes(f: &Facts) -> Vec<(&'static str, Vec<PathBuf>)> {
    let path = |v: &Value| v.as_str().filter(|p| !p.is_empty()).map(PathBuf::from);
    let git_paths = |common: &Path| vec![common.to_path_buf(), common.join("objects"), common.join("refs")];
    let mut found = vec![];
    match &f.place {
        Place::Open(r) => {
            found.push(("worktree", path(&r["root"]).into_iter().collect()));
            let common = path(&r["common_dir"]).unwrap_or_default();
            let mut git = git_paths(&common);
            git.extend(path(&r["git_dir"]));
            found.push(("git", git));
            if f.is_spruce() {
                found.push(("spruce", vec![common.join("spruce")]));
                let journal = &r["journal"];
                if journal["enabled"] == true
                    && let Some(d) = path(&journal["active"]["dir"])
                {
                    found.push(("journal", vec![d]));
                }
            }
        }
        Place::Bare(v) => found.extend(path(&v["git_dir"]).map(|d| ("git", git_paths(&d)))),
        Place::Broken(v) => {
            let root = path(&v["root"]).unwrap_or_default();
            let dir = path(&v["git_dir"]).unwrap_or_else(|| root.join(".git"));
            if root.join(".git").exists() {
                found.push(("worktree", vec![root]));
            }
            if dir.is_dir() {
                found.push(("git", vec![dir]));
            }
        }
        Place::None | Place::Unknown => {}
    }
    found.push(("temp", vec![std::env::temp_dir()]));
    found
}

/// The folder, or the nearest one above it that is there.
fn there(p: &Path) -> &Path {
    p.ancestors().find(|a| a.exists()).unwrap_or(p)
}

pub fn volume(name: &str, paths: &[PathBuf]) -> Volume {
    use std::os::unix::ffi::OsStrExt;
    let path = paths.first().cloned().unwrap_or_default();
    let mut free = None;
    if let Ok(c) = std::ffi::CString::new(there(&path).as_os_str().as_bytes()) {
        // SAFETY: a string that ends with NUL, and a plain structure the call fills in
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut s) == 0 {
                free = Some(s.f_bavail as u64 * s.f_frsize as u64);
            }
        }
    }
    let denied = paths.iter().find_map(|p| {
        let at = there(p);
        let what = if name == "temp" && at != p {
            "missing"
        } else if !at.is_dir() {
            "not_a_directory"
        } else if !may(at, libc::R_OK | libc::X_OK) {
            "not_readable"
        } else if !may(at, libc::W_OK) {
            "not_writable"
        } else {
            return None;
        };
        Some((what, at.to_path_buf()))
    });
    Volume { path, free: test_value(&format!("space.{name}")).or(free), denied }
}

fn sized(bytes: u64) -> String {
    let (b, mib) = (bytes as f64, (1u64 << 20) as f64);
    if bytes >= LITTLE { format!("{:.1} GiB", b / LITTLE as f64) } else { format!("{:.1} MiB", b / mib) }
}

fn room_and_access(f: &Facts) -> Vec<Check> {
    let mut found = vec![];
    for name in ["worktree", "git", "spruce", "journal", "temp"] {
        let scope = if name == "temp" { "machine" } else { "repository" };
        let (disk, access) = (format!("disk.{name}"), format!("access.{name}"));
        let has_disk = !matches!(name, "spruce" | "temp");
        let asked = volumes(f).into_iter().find(|(n, _)| *n == name);
        let Some((_, paths)) = asked else {
            if has_disk {
                found.push(Check::not_applicable(disk, scope, format!("no {name} folder is used here")));
            }
            found.push(Check::not_applicable(access, scope, format!("no {name} folder is used here")));
            continue;
        };
        let path = paths.first().cloned().unwrap_or_default();
        let Some(v) = f.volumes.get(name) else {
            let what = format!("the file system of the {name} folder");
            if has_disk {
                found.push(Check::timed_out(disk, scope, &what).at(&path));
            }
            found.push(Check::timed_out(access, scope, &what).at(&path));
            continue;
        };
        let df = format!("df -h {}", arg(there(&v.path)));
        if has_disk {
            found.push(match v.free {
                None => Check::incomplete(disk, scope, "unknown", "the system does not say how much room is left").run(df),
                Some(0) => {
                    let why = "no room is left: nothing can be written until some is made (which files may go is yours \
                               to decide)";
                    Check::blocker(disk, scope, "full", why).run(df)
                }
                Some(n) if n < LITTLE => {
                    let why = format!("{} left, less than 1 GiB: make room before it runs out", sized(n));
                    Check::warning(disk, scope, "low", why).run(df)
                }
                Some(n) => Check::ok(disk, scope, "enough", format!("{} left", sized(n))),
            }
            .at(&v.path));
        }
        found.push(match &v.denied {
            None => Check::ok(access, scope, "usable", "can be read and written").at(&v.path),
            Some((what, at)) => {
                let (why, command) = match *what {
                    "missing" => ("the folder for temporary files is not there", format!("mkdir -p {}", arg(&v.path))),
                    "not_a_directory" => {
                        ("there is something here that is not a folder", format!("ls -ld {}", arg(at)))
                    }
                    "not_readable" => {
                        ("this user may not read it: its owner has to allow it", format!("ls -ld {}", arg(at)))
                    }
                    _ => (
                        "this user may not write to it, or it is mounted read-only: its owner has to allow it",
                        format!("ls -ld {}", arg(at)),
                    ),
                };
                let at = if *what == "missing" { &v.path } else { at };
                Check::blocker(access, scope, what, why).at(at).run(command)
            }
        });
    }
    found
}

// ---- programs ----

/// The program in front of `tail` of a command line spruce wrote: `None` when somebody else wrote it.
pub fn program_of(command: &str, tail: &str) -> Option<PathBuf> {
    let program = command.strip_suffix(tail)?;
    if program == "spruce" {
        return Some(PathBuf::from("spruce"));
    }
    let inner = program.strip_prefix('\'')?.strip_suffix('\'')?.replace("'\\''", "\0");
    // (a path with a quote in it is written as it is by `agent install`: the shell would not find it)
    (!inner.contains('\'') && inner.starts_with('/')).then(|| PathBuf::from(inner.replace('\0', "'")))
}

/// The file a program of a stock command line is, if it is there.
pub fn found_program(f: &Facts, program: &Path) -> Option<PathBuf> {
    if program == Path::new("spruce") {
        f.on_path.clone()
    } else {
        Some(program.to_path_buf()).filter(|p| is_executable(p))
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

/// The other spruce programs that are used here, to ask their version. Nothing else is started: a program that is not
/// called spruce is never asked.
pub fn programs(f: &Facts) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = f.on_path.iter().cloned().collect();
    all.extend(agents::programs(f));
    for d in &DRIVERS {
        all.extend(f.driver(&d.command_key()).and_then(|c| program_of(c, &d.arguments())));
    }
    all.retain(|p| !same_file(p, &f.exe) && is_executable(p));
    all.retain(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("spruce")));
    all.sort();
    all.dedup();
    all
}

/// How a program compares with this one.
pub enum Compared {
    Same,
    Other(String),
    Unknown,
}

pub fn compared(f: &Facts, program: &Path) -> Compared {
    if same_file(program, &f.exe) {
        return Compared::Same;
    }
    match f.versions.get(program) {
        Some(Version::Known(v)) if v == env!("SPRUCE_VERSION") => Compared::Same,
        Some(Version::Known(v)) => Compared::Other(v.clone()),
        _ => Compared::Unknown,
    }
}

fn git_check(f: &Facts) -> Check {
    const ID: &str = "git.version";
    let (major, minor) = MIN_GIT;
    let at_least = format!("spruce needs git {major}.{minor} or newer");
    match f.git.as_ref().unwrap_or(&Version::Timeout) {
        Version::Missing => {
            let why = format!("git is not in PATH; {at_least}: install it with the package manager of this system");
            Check::blocker(ID, "machine", "missing", why).run("command -v git")
        }
        Version::Timeout => Check::timed_out(ID, "machine", "git").run("git --version"),
        Version::Unclear => {
            Check::incomplete(ID, "machine", "unknown", "git does not say its version").run("git --version")
        }
        Version::Known(v) => {
            let mut n = v.split(['.', ' ']).map(|n| n.parse::<u32>().unwrap_or(0));
            if (n.next().unwrap_or(0), n.next().unwrap_or(0)) >= MIN_GIT {
                Check::ok(ID, "machine", "supported", format!("git {v}"))
            } else {
                let why = format!("git {v} is too old; {at_least}: update it with the package manager of this system");
                Check::blocker(ID, "machine", "too_old", why).run("command -v git && git --version")
            }
        }
    }
}

fn spruce_checks(f: &Facts) -> Vec<Check> {
    let ours = env!("SPRUCE_VERSION");
    let running = Check::ok("spruce.binary", "machine", "running", format!("spruce {ours}")).at(&f.exe);
    const ID: &str = "spruce.path";
    let path = match &f.on_path {
        None => {
            let dir = f.exe.parent().unwrap_or(Path::new("/"));
            let why = "there is no spruce in PATH: hooks and people that call it by its name do not find it";
            Check::warning(ID, "machine", "missing", why).run(format!("export PATH={}:\"$PATH\"", arg(dir)))
        }
        Some(p) => match compared(f, p) {
            Compared::Same => Check::ok(ID, "machine", "same", "PATH leads to the version that is running"),
            Compared::Other(v) => {
                let why =
                    format!("PATH leads to spruce {v}, while {ours} is running: keep the one you want first in PATH");
                Check::warning(ID, "machine", "other_version", why).run("command -v spruce")
            }
            Compared::Unknown => {
                Check::incomplete(ID, "machine", "unknown", "the spruce in PATH does not say its version")
                    .run(format!("{} --version", arg(p)))
            }
        }
        .at(p),
    };
    vec![running, path]
}

// ---- merge drivers ----

/// What git's config here says of the merge drivers; `None`: it could not be asked.
pub fn drivers(cwd: &Path, limit: Limit) -> Option<Vec<(String, String)>> {
    let mut c = git(cwd);
    c.args(["config", "-z", "--get-regexp", r"^merge\.spruce-(lock|code)\.(driver|name)$"]);
    match limit.run(&mut c) {
        Ran::Done { ok: true, out, .. } => {
            let out = String::from_utf8_lossy(&out).into_owned();
            Some(out.split('\0').filter_map(|e| e.split_once('\n')).map(|(k, v)| (k.into(), v.into())).collect())
        }
        // there are none
        Ran::Done { code: Some(1), .. } => Some(vec![]),
        _ => None,
    }
}

impl Facts {
    /// The value of a driver's key that counts: the last one.
    pub fn driver(&self, key: &str) -> Option<&str> {
        let all = self.drivers.as_ref()?;
        all.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }

    /// Some file is merged by this driver.
    fn asks_for(&self, driver: &str) -> bool {
        self.attributes.as_ref().is_some_and(|a| a.samples.iter().chain(&a.tracked).any(|(_, _, v)| v == driver))
    }
}

/// The `merge` attribute of files: (path, the driver spruce sets, the effective value).
#[derive(Clone, Debug, Default)]
pub struct Attributes {
    /// A file of each kind in the root.
    samples: Vec<(String, &'static str, String)>,
    /// The tracked ones.
    tracked: Vec<(String, &'static str, String)>,
}

/// The driver spruce's rules give a path; as in git the last rule that fits counts.
fn wanted(path: &str) -> &'static str {
    let ext = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e).unwrap_or_default();
    let code = lockmerge::CODE_FILES.iter().any(|p| p.strip_prefix("*.") == Some(ext));
    if code { lockmerge::CODE_DRIVER } else { lockmerge::DRIVER }
}

pub fn attributes(root: &Path, limit: Limit) -> Option<Attributes> {
    let mut c = git(root);
    c.args(["ls-files", "-z", "--"]);
    c.args(lockmerge::LOCK_FILES.iter().map(|l| format!(":(top,glob)**/{l}")));
    c.args(lockmerge::CODE_FILES.iter().map(|l| format!(":(top,glob)**/{l}")));
    let tracked = limit.run(&mut c).text()?;
    let samples: Vec<String> = lockmerge::LOCK_FILES
        .iter()
        .map(|l| l.to_string())
        .chain(lockmerge::CODE_FILES.iter().map(|p| p.replacen('*', "spruce-doctor", 1)))
        .collect();
    let ask: String =
        samples.iter().map(String::as_str).chain(tracked.split_terminator('\0')).fold(String::new(), |mut s, p| {
            s.push_str(p);
            s.push('\0');
            s
        });
    let mut c = git(root);
    c.args(["check-attr", "-z", "--stdin", "merge"]);
    let said = limit.run_with(&mut c, Some(ask.into_bytes())).text()?;
    // path, "merge", value
    let mut words = said.split('\0');
    let mut all = vec![];
    while let (Some(path), Some(_), Some(value)) = (words.next(), words.next(), words.next()) {
        all.push((path.to_string(), wanted(path), value.to_string()));
    }
    if all.len() < samples.len() {
        return None;
    }
    let tracked = all.split_off(samples.len());
    Some(Attributes { samples: all, tracked })
}

fn attributes_check(f: &Facts) -> Check {
    const ID: &str = "attributes";
    const R: &str = "repository";
    if !f.is_spruce() {
        return Check::not_applicable(ID, R, "only a repository set up with spruce asks for its merge drivers");
    }
    let file = f.root().unwrap_or_default().join(".gitattributes");
    let Some(a) = &f.attributes else {
        return Check::timed_out(ID, R, "git").at(file).run("git check-attr merge -- Cargo.lock");
    };
    let install = format!("{} merge-driver install", me(f));
    // package-lock.json and Cargo.lock may go to either: the structural driver hands them over
    let good = |(p, want, v): &&(String, &'static str, String)| {
        v == want || lockmerge::is_lock_file(p) && (v == lockmerge::DRIVER || v == lockmerge::CODE_DRIVER)
    };
    let without: Vec<_> = a.samples.iter().filter(|s| s.2 == "unspecified").collect();
    let without_tracked: Vec<_> = a.tracked.iter().filter(|s| s.2 == "unspecified").collect();
    let other = a.tracked.iter().filter(|s| !good(s) && s.2 != "unspecified").count();
    if without.len() == a.samples.len() && without_tracked.len() == a.tracked.len() {
        let why = "no file is merged by spruce: lock files and source files are merged as text (commit the file after)";
        return Check::warning(ID, R, "missing", why).at(file).run(install);
    }
    if !without.is_empty() || !without_tracked.is_empty() {
        let names: Vec<&str> = without.iter().chain(&without_tracked).take(5).map(|s| s.0.as_str()).collect();
        let n = without.len() + without_tracked.len();
        let why = format!(
            "{n} kind(s) of lock and source files or tracked files have no merge rule, e.g. {} (commit the file after)",
            one_line(&names.join(", "))
        );
        return Check::warning(ID, R, "partial", why).at(file).run(install);
    }
    let kept =
        if other > 0 { format!("; {other} tracked file(s) have another rule of the project") } else { String::new() };
    Check::ok(ID, R, "effective", format!("lock files and source files are given to spruce's merge drivers{kept}"))
        .at(file)
}

fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

fn driver_check(f: &Facts, d: &DriverConfig) -> Check {
    let (id, scope) = (driver_id(d), "repository");
    let what = if d.kind == "lock" { "lock files" } else { "source files" };
    if !matches!(f.place, Place::Open(_) | Place::Bare(_)) {
        return Check::not_applicable(id, scope, "there is no repository to merge in");
    }
    let me = me(f);
    let show = format!("git config --show-origin --get-all {}", d.command_key());
    let install = format!("{me} merge-driver install --no-attributes");
    if f.drivers.is_none() {
        return Check::timed_out(id, scope, "git config").run(show);
    }
    let Some(command) = f.driver(&d.command_key()) else {
        return if f.asks_for(d.driver) {
            let why = format!(
                "the attributes give {what} to {}, which git's config does not know: they are merged as text",
                d.driver
            );
            Check::warning(id, scope, "missing", why).run(format!("{me} doctor --fix"))
        } else {
            Check::not_applicable(id, scope, format!("no {what} are given to {}", d.driver))
        };
    };
    let Some(program) = program_of(command, &d.arguments()) else {
        let why =
            format!("{} was changed by hand: look at it, then install spruce's own if you want that", d.command_key());
        return Check::warning(id, scope, "changed", why).run(show).run(install);
    };
    let Some(program) = found_program(f, &program) else {
        let why = format!("the program that merges {what} is not there: these merges fail");
        return Check::blocker(id, scope, "unavailable", why).at(program).run(install);
    };
    if f.driver(&d.name_key()).is_none() {
        let why = format!("{} is not set: git cannot name the driver", d.name_key());
        return Check::warning(id, scope, "partial", why).run(format!("{me} doctor --fix"));
    }
    match compared(f, &program) {
        Compared::Same => Check::ok(id, scope, "installed", format!("{what} are merged by this version")),
        Compared::Other(v) => {
            let why = format!("{what} are merged by spruce {v}, while {} is running", env!("SPRUCE_VERSION"));
            Check::warning(id, scope, "other_version", why).run(install)
        }
        Compared::Unknown => {
            Check::incomplete(id, scope, "unknown", "the program that merges does not say its version")
                .run(format!("{} --version", arg(&program)))
        }
    }
    .at(program)
}

pub fn driver_id(d: &DriverConfig) -> String {
    format!("driver.{}", d.kind)
}

// ---- what the core finds ----

/// Lines of the core, for a reason.
fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

fn commands(mut c: Check, v: &Value) -> Check {
    c.commands.extend(v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from));
    c
}

fn daemons(f: &Facts) -> Check {
    const ID: &str = "fsmonitor";
    let Some(d) = &f.daemons else { return Check::timed_out(ID, "machine", "the list of fsmonitor daemons") };
    let why = text(&d["human"]);
    if d["leaked"].as_u64().unwrap_or(0) > 0 {
        let c =
            Check::warning(ID, "machine", "leaked", format!("{why}\nspruce stops none of them: each command does one"));
        commands(c, &d["next"])
    } else if !cfg!(target_os = "macos") {
        Check::not_applicable(ID, "machine", why)
    } else {
        Check::ok(ID, "machine", "none_leaked", why)
    }
}

/// Tracked secrets and the branch metadata that was not sent.
fn contents(f: &Facts) -> Vec<Check> {
    const SECRETS: &str = "paths.secrets";
    // (the word for these is left to the lines of the core)
    const LEFT: &str = "repository.metadata";
    const R: &str = "repository";
    if f.repo().is_none() {
        let why = "there is no repository to look into";
        return vec![Check::not_applicable(SECRETS, R, why), Check::not_applicable(LEFT, R, why)];
    }
    let Some(c) = &f.contents else {
        return vec![
            Check::timed_out(SECRETS, R, "the list of tracked files"),
            Check::timed_out(LEFT, R, "the repository"),
        ];
    };
    let secrets = match c["tracked_secrets"].as_array() {
        None => Check::incomplete(SECRETS, R, "unknown", "the tracked files could not be listed")
            .run("git ls-files --cached"),
        Some(l) if l.is_empty() => Check::ok(SECRETS, R, "none", "git tracks no file that belongs to one machine"),
        Some(_) => {
            let why = format!(
                "{}\nwhat was pushed stays in the history: change those secrets, and add the paths to .gitignore",
                text(&c["secret_lines"])
            );
            commands(Check::warning(SECRETS, R, "tracked", why), &c["secret_next"])
        }
    };
    let r = &c["records"];
    let count = |k: &str| r[k].as_u64().unwrap_or(0);
    let said = text(&c["record_lines"]);
    let show = format!("{} records", me(f));
    let left = if count("conflicts") > 0 {
        Check::warning(LEFT, R, "conflict", said).run(show)
    } else if count("held") > 0 {
        Check::warning(LEFT, R, "held", said).run(show)
    } else if count("pending") > 0 {
        Check::warning(LEFT, R, "unsent", said).run(format!("{} push", me(f)))
    } else if r["mode"] == "local" {
        Check::ok(LEFT, R, "local", said)
    } else {
        Check::ok(LEFT, R, "sent", "everything about branches is on the remote, as far as this clone knows")
    };
    vec![secrets, left]
}

pub fn checks(f: &Facts) -> Vec<Check> {
    let mut all = vec![git_check(f)];
    all.extend(spruce_checks(f));
    all.push(repository(f));
    all.extend(room_and_access(f));
    all.push(attributes_check(f));
    all.extend(DRIVERS.iter().map(|d| driver_check(f, d)));
    all.push(daemons(f));
    all.extend(contents(f));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_git_is_the_one_the_installer_asks_for() {
        let sh = include_str!("../../../../install.sh");
        let (major, minor) = MIN_GIT;
        assert!(sh.contains(&format!("git >= {major}.{minor} ")), "install.sh asks for another git");
        assert!(sh.contains(&format!("\"$GIT_MAJOR\" -lt {major} ]")), "install.sh asks for another git");
        assert!(sh.contains(&format!("\"$GIT_MINOR\" -lt {minor} ]")), "install.sh asks for another git");
    }

    #[test]
    fn only_a_version_is_kept_of_what_a_program_says() {
        let done = |out: &str, ok| Ran::Done { ok, code: None, out: out.into(), err: b"SECRET".to_vec() };
        let of = |out: &str| Version::of(done(out, true), "spruce");
        assert_eq!(of("spruce 0.9.2 (4a3a31fd7da0)\nSECRET"), Version::Known("0.9.2 (4a3a31fd7da0)".into()));
        assert_eq!(of("spruce 1.2.3 SECRET"), Version::Known("1.2.3".into()));
        assert_eq!(of("spruce SECRET"), Version::Unclear);
        assert_eq!(of("SECRET 1.2.3"), Version::Unclear);
        assert_eq!(Version::of(done("spruce 1.2.3", false), "spruce"), Version::Unclear);
        let git = Version::of(done("git version 2.39.5 (Apple Git-154)\n", true), "git version");
        assert_eq!(git, Version::Known("2.39.5".into()));
    }

    #[test]
    fn a_leaked_daemon_is_a_warning_with_its_command() {
        use spruce_vcs_core::fsmonitor::Daemon;
        let list = vec![Daemon { pid: 4242, ipc: Some("/gone/.git/x.ipc".into()), cwd: None, leaked: true }];
        let f = Facts { daemons: Some(daemons_part(list)), ..Facts::default() };
        let c = daemons(&f);
        assert_eq!((c.severity, c.outcome, c.commands.len()), (Severity::Warning, "leaked", 1));
        assert!(c.commands[0].ends_with("&& kill 4242") && c.reason.contains("/gone/.git"), "{c:?}");
        // --fix says that it leaves the process alone, and the fields are those that always were
        let mut f = f;
        let done = fix::repair(&mut f, std::slice::from_ref(&c));
        assert_eq!((done.len(), done[0].outcome), (1, "skipped"));
        let out = report(&f, &[c], &done, true);
        let v = &out.data;
        assert_eq!(
            (&v["leaked"], &v["fixed"], &v["fsmonitor_daemons"][0]["pid"]),
            (&json!(1), &json!(true), &json!(4242))
        );
        assert_eq!(exit_code(&[daemons(&f)]), 0);
    }

    #[test]
    fn programs_of_command_lines() {
        let tail = " agent hook codex";
        let of = |c: &str| program_of(c, tail).map(|p| p.display().to_string());
        assert_eq!(of("spruce agent hook codex").as_deref(), Some("spruce"));
        assert_eq!(of("'/a b/spruce' agent hook codex").as_deref(), Some("/a b/spruce"));
        assert_eq!(of("'/a'\\''b/spruce' agent hook codex").as_deref(), Some("/a'b/spruce"));
        for other in ["env X=1 spruce agent hook codex", "spruce agent hook codex --x", "/a/spruce agent hook codex"] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[test]
    fn a_line_number_is_all_that_is_told_of_a_message() {
        assert_eq!(line_of("TOML parse error at line 12, column 3\n | token = SECRET"), Some(12));
        assert_eq!(line_of("fatal: bad config line 3 in file .git/config"), Some(3));
        assert_eq!(line_of("no such thing"), None);
    }
}
