//! What is elsewhere: whether the remotes can be read, who can see them, and whether the key that signs is there.
//!
//! Nothing is changed and nobody is asked: git gets no terminal and no window to ask in, no ref is fetched, no key is
//! unlocked and nothing is signed. What a tool says is only sorted into the words here; when it can mean more than one
//! thing, the check says so.

use super::*;
use spruce_vcs_core::pr::{GhRepo, parse_remote_url};

// ---- reading a remote ----

/// What asking a remote for its HEAD gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Reached,
    Offline,
    Auth,
    HostKey,
    /// The machine answered: there is no such repository there.
    Missing,
    /// Hosts say "not found" also of repositories the login may not see.
    MissingOrDenied,
    /// The key agent may ask the person, so it was not used, and without it the login failed.
    MayAsk,
    Timeout,
    Unknown,
}

impl Reach {
    /// As an outcome.
    pub fn word(self) -> &'static str {
        match self {
            Reach::Reached => "reachable",
            Reach::Offline => "offline",
            Reach::Auth => "not_authorized",
            Reach::HostKey => "host_key",
            Reach::Missing => "missing",
            Reach::MissingOrDenied => "missing_or_denied",
            Reach::MayAsk => "may_ask",
            Reach::Timeout => "timeout",
            Reach::Unknown => "unknown",
        }
    }
}

/// Sort what git, ssh and curl say of the remote at `url` (in English: `LC_ALL=C`).
pub fn sorted(err: &str, url: &str) -> Reach {
    let err = err.to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| err.contains(w));
    if says(&["host key verification failed", "remote host identification has changed"]) {
        Reach::HostKey
    } else if says(&["timed out", "timeout was reached"]) {
        Reach::Timeout
    } else if says(&[
        "could not resolve",
        "name resolution",
        "name or service not known",
        "connection refused",
        "network is unreachable",
        "no route to host",
        "failed to connect to",
        "couldn't connect to",
        "could not connect to",
        "network is down",
    ]) {
        Reach::Offline
    } else if says(&[
        "permission denied (",
        "authentication failed",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "invalid username or",
        "returned error: 401",
        "returned error: 403",
        "access denied",
        "too many authentication failures",
    ]) {
        Reach::Auth
    } else if says(&["does not appear to be a git repository", "no such file or directory"]) {
        Reach::Missing
    } else if says(&["repository not found", "' not found", "returned error: 404", "could not be found"]) {
        if is_local(url) { Reach::Missing } else { Reach::MissingOrDenied }
    } else {
        Reach::Unknown
    }
}

/// An address of ssh: (user@host as ssh takes it).
fn ssh_host(url: &str) -> Option<String> {
    let host = match url.split_once("://") {
        Some(("ssh" | "git+ssh" | "ssh+git", rest)) => {
            let auth = rest.split('/').next()?;
            let (user, host) = auth.rsplit_once('@').map_or((None, auth), |(u, h)| (Some(u), h));
            let host = if host.starts_with('[') { host } else { host.split(':').next()? };
            user.filter(|u| !u.contains(':')).map_or(host.to_string(), |u| format!("{u}@{host}"))
        }
        Some(_) => return None,
        // `host:path`, unless a slash comes first
        None => url.split_once(':').filter(|(h, _)| !h.contains('/') && !h.is_empty())?.0.to_string(),
    };
    (!host.starts_with('-') && !host.is_empty()).then_some(host)
}

fn is_local(url: &str) -> bool {
    url.starts_with("file://") || !url.contains("://") && ssh_host(url).is_none()
}

/// Key agents that show a window before they let a key be used.
fn may_ask(socket: &str) -> bool {
    let s = socket.to_ascii_lowercase();
    ["1password", "gpg-agent", "secretive", "bitwarden", "keepass", "strongbox", "yubikey"]
        .iter()
        .any(|a| s.contains(a))
}

/// The ssh command git would run here, when it is plain ssh with or without options.
fn plain_ssh(dir: &Path, limit: Limit) -> Option<String> {
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let command = match set("GIT_SSH_COMMAND") {
        Some(c) => c,
        None => {
            let mut c = git(dir);
            c.args(["config", "--get", "core.sshCommand"]);
            match limit.run(&mut c).text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                Some(c) => c,
                None if set("GIT_SSH").is_some() => return None,
                None => "ssh".into(),
            }
        }
    };
    let program = command.split_whitespace().next()?.trim_matches(['\'', '"']);
    (Path::new(program).file_name()? == "ssh").then_some(command)
}

/// An ssh that asks nobody, for git.
pub struct Unasked {
    pub command: String,
    /// The key agent may ask the person, so it is left out: a login that fails may be good with it.
    pub without_agent: bool,
}

/// `None`: no address of `urls` is one of ssh, or git runs another program than plain ssh here, which is left as it is.
pub fn unasked(dir: &Path, urls: &[&str], limit: Limit) -> Option<Unasked> {
    let hosts: Vec<String> = urls.iter().filter_map(|u| ssh_host(u)).collect();
    let ssh = if hosts.is_empty() { None } else { plain_ssh(dir, limit) }?;
    let without_agent = hosts.iter().any(|host| {
        let mut how = Command::new("ssh");
        how.args(["-G", "--", host]);
        quiet(&mut how);
        let said = limit.run(&mut how).text().unwrap_or_default();
        let agent = said.lines().find_map(|l| l.strip_prefix("identityagent ")).unwrap_or("SSH_AUTH_SOCK");
        let socket = if agent == "SSH_AUTH_SOCK" { std::env::var(agent).unwrap_or_default() } else { agent.into() };
        may_ask(&socket)
    });
    let mut command = format!("{ssh} -o BatchMode=yes -o ConnectTimeout=2 -o ControlMaster=no -o UpdateHostKeys=no");
    if without_agent {
        command.push_str(" -o IdentityAgent=none");
    }
    Some(Unasked { command, without_agent })
}

/// Ask `to` (the name of a remote, or an address) for its HEAD.
fn reach(dir: &Path, to: &str, url: &str, limit: Limit) -> Reach {
    let mut c = git(dir);
    c.args(["-c", "credential.interactive=never", "ls-remote", "--quiet", "--", to, "HEAD"]);
    let ssh = unasked(dir, &[url], limit);
    if let Some(ssh) = &ssh {
        c.env("GIT_SSH_COMMAND", &ssh.command);
    }
    match limit.run(&mut c) {
        Ran::Done { ok: true, .. } => Reach::Reached,
        Ran::Done { err, .. } => match sorted(&String::from_utf8_lossy(&err), url) {
            Reach::Auth if ssh.is_some_and(|s| s.without_agent) => Reach::MayAsk,
            r => r,
        },
        Ran::Timeout => Reach::Timeout,
        Ran::Missing => Reach::Unknown,
    }
}

/// The words for a remote. `to`: how a command names it.
fn reach_check(id: &str, what: &str, to: &str, url: &str, found: Option<Reach>) -> Check {
    const R: &str = "repository";
    let (at, ask) = (shown_url(url), format!("git ls-remote {} HEAD", sh_quote(to)));
    let login = match (ssh_host(url), at_host(url)) {
        (Some(h), _) => format!("ssh -T {}", sh_quote(&h)),
        (None, Some(g)) if g.host == "github.com" => "gh auth login --hostname github.com".into(),
        _ => ask.clone(),
    };
    let found = found.unwrap_or(Reach::Timeout);
    let word = found.word();
    match found {
        Reach::Reached => Check::ok(id, R, word, format!("{what} ({at}) can be read")),
        Reach::Offline => {
            let why = format!(
                "the machine of {what} ({at}) cannot be reached: check the network, a VPN or a proxy, then ask again"
            );
            Check::blocker(id, R, word, why).because(Cause::Network).run(ask)
        }
        Reach::Auth => {
            let why = format!("{what} ({at}) does not accept the login of this machine, or there is none: log in");
            Check::blocker(id, R, word, why).because(Cause::Auth).run(login)
        }
        Reach::HostKey => {
            let why = format!(
                "the key of the machine of {what} ({at}) is not known here, or it is another one than before: compare it with \
                 the one its owner publishes before you accept it"
            );
            Check::blocker(id, R, word, why).because(Cause::Auth).run(login)
        }
        Reach::Missing => {
            let why =
                format!("there is no repository at the address of {what} ({at}): correct the address or make it again");
            Check::blocker(id, R, word, why).run(ask)
        }
        Reach::MissingOrDenied => {
            let why = format!(
                "the host says that {what} ({at}) is not there; it says the same of a private one this login may not see: \
                 check the address, then the login"
            );
            Check::blocker(id, R, word, why).run(ask).run(login)
        }
        Reach::MayAsk => {
            let why = format!("{what} ({at}) needs a key of an agent that may ask you first, so it was not tried");
            Check::incomplete(id, R, word, why).run(ask)
        }
        Reach::Timeout => Check::timed_out(id, R, &format!("{what} ({at})")).run(ask),
        Reach::Unknown => {
            let why =
                format!("{what} ({at}) cannot be read, and what git says fits no known reason: the command shows it");
            Check::incomplete(id, R, word, why).run(ask)
        }
    }
}

// ---- who can see it ----

/// Who can see a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// It is on this machine or a path: no host to ask.
    Path,
    Public,
    Private,
    /// The host is not one `gh` can ask, or `gh` is not here.
    NoProvider,
    /// `gh` is not logged in to it.
    NoLogin,
    /// The host does not say, or not in a way that can only mean one thing.
    Unknown,
    Timeout,
}

/// The repository an address names at its host. What follows the path may open it (`?token=`) and is no part of a name.
fn at_host(url: &str) -> Option<GhRepo> {
    let at = parse_remote_url(url.split(['?', '#']).next()?)?;
    let plain = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) && !s.starts_with('-');
    (plain(&at.host) && plain(&at.repo)).then_some(at)
}

fn seen(dir: &Path, url: &str, limit: Limit) -> Seen {
    if is_local(url) {
        return Seen::Path;
    }
    let Some(mut at) = at_host(url) else { return Seen::NoProvider };
    if let Some(host) = ssh_host(url)
        && at.host != "github.com"
    {
        // a Host of ~/.ssh/config
        let mut c = Command::new("ssh");
        c.args(["-G", "--", &host]);
        quiet(&mut c);
        let said = limit.run(&mut c).text().unwrap_or_default();
        if let Some(h) = said.lines().find_map(|l| l.strip_prefix("hostname ")) {
            at.host = h.trim().to_string();
        }
    }
    let gh = spruce_vcs_core::pr::Gh::from_env();
    let mut c = Command::new(&gh.program);
    c.current_dir(dir).envs(gh.env.iter().map(|(k, v)| (k, v)));
    c.args(["api", "--hostname", &at.host, &format!("repos/{}", at.repo)]);
    quiet(&mut c);
    match limit.run(&mut c) {
        Ran::Missing => Seen::NoProvider,
        Ran::Timeout => Seen::Timeout,
        Ran::Done { ok: true, out, .. } => {
            let v: Value = serde_json::from_slice(&out).unwrap_or_default();
            match (v["visibility"].as_str(), v["private"].as_bool()) {
                (Some("public"), Some(false) | None) | (None, Some(false)) => Seen::Public,
                (Some("private" | "internal"), Some(true) | None) | (None, Some(true)) => Seen::Private,
                _ => Seen::Unknown,
            }
        }
        // (4: gh needs a login)
        Ran::Done { code: Some(4), .. } => Seen::NoLogin,
        Ran::Done { err, .. } => {
            let err = String::from_utf8_lossy(&err).to_ascii_lowercase();
            if err.contains("gh auth login") || err.contains("http 401") { Seen::NoLogin } else { Seen::Unknown }
        }
    }
}

/// Of several addresses: public when one is, private when all are.
fn seen_all(dir: &Path, urls: &[String], limit: Limit) -> Seen {
    let all: Vec<Seen> = urls.iter().map(|u| seen(dir, u, limit)).collect();
    if all.contains(&Seen::Public) {
        return Seen::Public;
    }
    let unsure = all.iter().find(|s| !matches!(s, Seen::Private | Seen::Path));
    unsure.or(all.iter().find(|s| **s == Seen::Private)).or(all.first()).copied().unwrap_or(Seen::Unknown)
}

fn seen_check(id: &str, what: &str, urls: &[String], found: Option<Seen>) -> Check {
    const R: &str = "repository";
    let at = urls.iter().map(|u| shown_url(u)).collect::<Vec<_>>().join(", ");
    let gh = urls.iter().find_map(|u| at_host(u));
    let unsure = |outcome, why: String| {
        let c = Check::incomplete(id, R, outcome, format!("{why}; until you know, take it for public"));
        match &gh {
            Some(g) => {
                c.run(format!("gh api --hostname {} repos/{} --jq .visibility", sh_quote(&g.host), sh_quote(&g.repo)))
            }
            None => c,
        }
    };
    match found.unwrap_or(Seen::Timeout) {
        Seen::Path => {
            Check::not_applicable(id, R, format!("{what} is at a path: the rights to its folder say who sees it"))
        }
        Seen::Public => Check::ok(id, R, "public", format!("everybody can read {what} ({at})")),
        Seen::Private => Check::ok(id, R, "private", format!("only those with access can read {what} ({at})")),
        Seen::NoLogin => {
            let c = unsure("no_login", format!("gh is not logged in to the host of {what} ({at})"));
            match &gh {
                Some(g) => Check { commands: vec![format!("gh auth login --hostname {}", sh_quote(&g.host))], ..c },
                None => c,
            }
        }
        Seen::NoProvider => {
            unsure("no_provider", format!("nothing here can ask the host of {what} ({at}) who sees it"))
        }
        Seen::Unknown => unsure("unknown", format!("the host does not say who sees {what} ({at})")),
        Seen::Timeout => unsure("timeout", format!("the host of {what} ({at}) did not answer in time")),
    }
}

// ---- both repositories ----

pub fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// The address of the separate journal repository, when there is one in use.
pub fn journal_url(repo: &Value) -> Option<String> {
    let j = &repo["journal"];
    if j["enabled"] != true { None } else { j["active"]["url"].as_str().map(String::from) }
}

pub fn probes(facts: &Shared, repo: &Value, root: &Path) -> Vec<Probe> {
    let mut all = vec![];
    if repo["has_remote"] == true {
        let name = repo["remote"].as_str().unwrap_or_default().to_string();
        let url = strings(&repo["fetch_urls"]).into_iter().next().unwrap_or_default();
        let (at, to) = (root.to_path_buf(), root.to_path_buf());
        all.push(asks(facts, move |l| reach(&at, &name, &url, l), |f, v| f.project = Some(v)));
        let urls = strings(&repo["push_urls"]);
        all.push(asks(facts, move |l| seen_all(&to, &urls, l), |f, v| f.project_seen = Some(v)));
        if repo["spruce"] == true {
            let (at, urls) = (root.to_path_buf(), strings(&repo["push_urls"]));
            all.push(asks(facts, move |l| publications::ask(&at, &urls, l), |f, v| f.publications = v));
        }
    }
    if let Some(url) = journal_url(repo) {
        let (at, to, same) = (root.to_path_buf(), root.to_path_buf(), url.clone());
        all.push(asks(facts, move |l| reach(&at, &url, &url, l), |f, v| f.journal_remote = Some(v)));
        all.push(asks(facts, move |l| seen(&to, &same, l), |f, v| f.journal_seen = Some(v)));
    }
    all
}

pub fn checks(f: &Facts) -> Vec<Check> {
    const R: &str = "repository";
    let mut all = vec![];
    let none = Value::Null;
    let repo = f.repo().unwrap_or(&none);
    // in a repository spruce does not manage nothing of spruce waits for its remote
    let most = if f.is_spruce() { Severity::Blocker } else { Severity::Warning };
    if repo["has_remote"] == true {
        let name = repo["remote"].as_str().unwrap_or_default();
        let url = strings(&repo["fetch_urls"]).into_iter().next().unwrap_or_default();
        all.push(reach_check("remote.project", "the project's remote", name, &url, f.project).at_most(most));
        let urls = strings(&repo["push_urls"]);
        all.push(seen_check("visibility.project", "the project's repository", &urls, f.seen_by()));
    } else {
        let why = if f.repo().is_some() { "this repository has no remote" } else { "there is no repository here" };
        all.extend(["remote.project", "visibility.project"].map(|id| Check::not_applicable(id, R, why)));
    }
    match journal_url(repo) {
        Some(url) => {
            let what = "the journal repository";
            all.push(reach_check("remote.journal", what, &shown_url(&url), &url, f.journal_remote).at_most(most));
            let mut seen = seen_check("visibility.journal", what, &[url], f.journal_seen);
            if seen.outcome == "public" {
                seen.severity = Severity::Warning;
                seen.reason.push_str(": make it private at its host, or journals of agents are for everybody");
                seen.commands.push(format!("{} journal sources", me(f)));
            }
            all.push(seen);
        }
        None => {
            let why = "journals have no repository of their own in use here";
            all.extend(["remote.journal", "visibility.journal"].map(|id| Check::not_applicable(id, R, why)));
        }
    }
    all.push(signing_check(f));
    all
}

// ---- signing ----

/// Whether git could sign a commit here now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signing {
    /// `commit.gpgsign`.
    required: bool,
    format: &'static str,
    key: Key,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    Unconfigured,
    Ready,
    /// It is there, and its passphrase is needed first; ssh: the file.
    Locked(Option<PathBuf>),
    Missing(&'static str),
    Unknown(&'static str),
    Timeout,
}

fn yes(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "true" | "yes" | "on") || v.parse::<i64>().is_ok_and(|n| n != 0)
}

pub fn signing(dir: &Path, limit: Limit) -> Signing {
    let mut c = git(dir);
    c.args(["config", "-z", "--get-regexp", r"^(commit\.gpgsign|user\.(signingkey|email)|gpg\..*)$"]);
    let mut s = Signing { required: false, format: "openpgp", key: Key::Unknown("git's config cannot be read") };
    let out = match limit.run(&mut c) {
        Ran::Done { code: Some(1), .. } => String::new(),
        Ran::Timeout => return Signing { key: Key::Timeout, ..s },
        r => match r.text() {
            Some(t) => t,
            None => return s,
        },
    };
    // (a key without a value means true)
    let all: Vec<(&str, &str)> =
        out.split('\0').filter(|e| !e.is_empty()).map(|e| e.split_once('\n').unwrap_or((e, "true"))).collect();
    let get = |k: &str| all.iter().rev().find(|(n, _)| *n == k).map(|(_, v)| *v).filter(|v| !v.is_empty());
    s.required = get("commit.gpgsign").is_some_and(yes);
    let key = get("user.signingkey");
    if key.is_none() && !s.required {
        s.key = Key::Unconfigured;
        return s;
    }
    s.key = match get("gpg.format").unwrap_or("openpgp") {
        "openpgp" => {
            let program = get("gpg.openpgp.program").or(get("gpg.program")).unwrap_or("gpg");
            match key.or(get("user.email")) {
                Some(k) => openpgp(program, k, limit),
                None => Key::Missing("neither user.signingkey nor user.email says which key"),
            }
        }
        "ssh" => {
            s.format = "ssh";
            let program = get("gpg.ssh.program").unwrap_or("ssh-keygen");
            match key {
                Some(k) => ssh(dir, program, k, limit),
                None if get("gpg.ssh.defaultkeycommand").is_some() => {
                    Key::Unknown("a command of the config chooses the key, and it was not run")
                }
                None => Key::Missing("user.signingkey does not say which key"),
            }
        }
        "x509" => {
            s.format = "x509";
            Key::Unknown("X.509 keys cannot be asked about without signing")
        }
        _ => {
            s.format = "other";
            Key::Unknown("gpg.format has a value spruce does not know")
        }
    };
    s
}

fn named(program: &str, name: &str) -> bool {
    Path::new(program).file_name().is_some_and(|n| n.to_string_lossy().starts_with(name))
}

fn there_is(program: &str) -> bool {
    if program.contains('/') { machine::is_executable(Path::new(program)) } else { machine::in_path(program).is_some() }
}

fn home_path(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

/// The public keys are asked of gpg, whether the secret one is open of an agent that already runs: neither is started,
/// and no key ring is made.
fn openpgp(program: &str, key: &str, limit: Limit) -> Key {
    let program = home_path(program);
    let program = program.to_string_lossy();
    if !there_is(&program) {
        return Key::Missing("the program that signs is not here");
    }
    if !named(&program, "gpg") {
        return Key::Unknown("another program than gpg signs");
    }
    let home = std::env::var_os("GNUPGHOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let home = home.unwrap_or_else(|| home_path("~/.gnupg"));
    if !home.is_dir() {
        return Key::Missing("gpg has no keys here");
    }
    let mut c = Command::new(program.as_ref());
    c.args(["--batch", "--no-tty", "--no-autostart", "--no-auto-check-trustdb", "--trust-model", "always"]);
    c.args(["--with-colons", "--with-keygrip", "--list-keys", "--", key.trim_end_matches('!')]);
    quiet(&mut c);
    let out = match limit.run(&mut c) {
        Ran::Timeout => return Key::Timeout,
        Ran::Missing => return Key::Missing("the program that signs is not here"),
        Ran::Done { ok: false, .. } => return Key::Missing("gpg does not have the key"),
        Ran::Done { out, .. } => String::from_utf8_lossy(&out).into_owned(),
    };
    let (mut grips, mut signs) = (vec![], false);
    for l in out.lines() {
        let part: Vec<&str> = l.split(':').collect();
        let at = |n: usize| part.get(n).copied().unwrap_or_default();
        match at(0) {
            "pub" | "sub" => signs = at(11).contains('s') && !matches!(at(1), "e" | "r" | "d" | "i"),
            "grp" if signs => grips.push(at(9).to_string()),
            _ => {}
        }
    }
    grips.retain(|g| !g.is_empty() && g.chars().all(|c| c.is_ascii_hexdigit()));
    if grips.is_empty() {
        return Key::Missing("the key has expired, was revoked or is not one that signs");
    }
    let mut c = Command::new(Path::new(program.as_ref()).with_file_name("gpg-connect-agent"));
    c.args(["--no-autostart", "KEYINFO --list", "/bye"]);
    quiet(&mut c);
    let agent = match limit.run(&mut c) {
        Ran::Timeout => return Key::Timeout,
        r => r.text().unwrap_or_default(),
    };
    let mut found = vec![];
    for g in &grips {
        // S KEYINFO <grip> <type> <serial> <id> <cached> <protection> ...
        let told = agent.lines().map(|l| l.split_whitespace().collect::<Vec<_>>());
        let told = told.into_iter().find(|w| w.len() > 7 && w[1] == "KEYINFO" && w[2].eq_ignore_ascii_case(g));
        found.push(match told {
            Some(w) if w[3] == "T" => Key::Unknown("the key is on a card, which was not asked"),
            Some(w) if w[6] == "1" || w[7] == "C" => Key::Ready,
            Some(w) if w[7] == "P" => Key::Locked(None),
            Some(_) => Key::Unknown("the agent does not say whether the key is open"),
            None => match std::fs::read(home.join("private-keys-v1.d").join(format!("{g}.key"))) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Key::Missing("gpg has only the public half of the key")
                }
                Err(_) => Key::Unknown("the folder of the secret keys cannot be read"),
                Ok(b) => kept_as(&b),
            },
        });
    }
    // git takes the newest that signs; any that is ready is good news, else what is nearest to it
    let rank = |k: &Key| match k {
        Key::Ready => 0,
        Key::Locked(_) => 1,
        Key::Unknown(_) => 2,
        _ => 3,
    };
    found.into_iter().min_by_key(rank).unwrap_or(Key::Unknown("nothing is known of the key"))
}

/// How a secret key of gpg's is kept, from the word its file begins with.
fn kept_as(file: &[u8]) -> Key {
    let has = |w: &str| file.windows(w.len()).any(|x| x == w.as_bytes());
    if has("shadowed-private-key") {
        Key::Unknown("the key is on a card, which was not asked")
    } else if has("protected-private-key") {
        Key::Locked(None)
    } else if has("private-key") {
        Key::Ready
    } else {
        Key::Unknown("the file of the secret key is of an unknown kind")
    }
}

/// `ssh-ed25519 AAAA...` of a public key: its two first words.
fn public(line: &str) -> Option<(&str, &str)> {
    let mut words = line.split_whitespace();
    let kind = words.next().filter(|k| k.starts_with("ssh-") || k.starts_with("ecdsa-") || k.starts_with("sk-"))?;
    Some((kind, words.next()?))
}

fn ssh(dir: &Path, program: &str, key: &str, limit: Limit) -> Key {
    if !there_is(program) {
        return Key::Missing("the program that signs is not here");
    }
    if !named(program, "ssh-keygen") {
        return Key::Unknown("another program than ssh-keygen signs");
    }
    let literal = key.strip_prefix("key::").or(public(key).map(|_| key));
    let (wanted, private) = match literal {
        Some(k) => (Some(k.to_string()), None),
        None => {
            let path = dir.join(home_path(key));
            let Ok(text) = std::fs::read(&path) else {
                return Key::Missing("the file user.signingkey names cannot be read");
            };
            let text = String::from_utf8_lossy(&text).into_owned();
            if public(&text).is_some() {
                let bare = path.to_string_lossy().strip_suffix(".pub").map(PathBuf::from);
                (Some(text), bare.filter(|p| p.is_file()))
            } else {
                let mut beside = path.clone().into_os_string();
                beside.push(".pub");
                (std::fs::read_to_string(beside).ok().filter(|t| public(t).is_some()), Some(path))
            }
        }
    };
    if wanted.as_deref().and_then(public).is_some_and(|(kind, _)| kind.starts_with("sk-")) {
        return Key::Unknown("the key is on a device that has to be touched");
    }
    let mut c = Command::new("ssh-add");
    c.arg("-L");
    quiet(&mut c);
    // 1: it has no keys, 2: there is no agent
    let (held, agent) = match limit.run(&mut c) {
        Ran::Done { ok, code, out, .. } => (String::from_utf8_lossy(&out).into_owned(), ok || code == Some(1)),
        Ran::Timeout => return Key::Timeout,
        Ran::Missing => (String::new(), false),
    };
    if let Some(want) = wanted.as_deref().and_then(public)
        && held.lines().any(|l| public(l) == Some(want))
    {
        return Key::Ready;
    }
    let Some(private) = private else {
        return Key::Missing(if agent {
            "the ssh agent does not have the key, and there is no file with its private half"
        } else {
            "no ssh agent answers, and there is no file with the private half of the key"
        });
    };
    let mut c = Command::new(program);
    c.args(["-y", "-P", "", "-f"]).arg(&private);
    quiet(&mut c);
    match limit.run(&mut c) {
        Ran::Done { ok: true, .. } => Key::Ready,
        Ran::Done { err, .. } => {
            let err = String::from_utf8_lossy(&err).to_ascii_lowercase();
            if err.contains("passphrase") {
                match (wanted, held.trim().is_empty()) {
                    // an agent has keys, and which one this is cannot be told
                    (None, false) => Key::Unknown("the key needs its passphrase, unless the ssh agent has it"),
                    _ => Key::Locked(Some(private)),
                }
            } else if err.contains("permissions") {
                Key::Unknown("others may read the file of the key: ssh refuses it until only you can")
            } else {
                Key::Unknown("ssh-keygen cannot read the file of the key")
            }
        }
        Ran::Timeout => Key::Timeout,
        Ran::Missing => Key::Missing("the program that signs is not here"),
    }
}

fn signing_check(f: &Facts) -> Check {
    const ID: &str = "signing";
    let scope = if f.repo().is_some() { "repository" } else { "global" };
    let config = r"git config --show-origin --name-only --get-regexp '^(commit\.gpgsign|user\.signingkey|gpg\.)'";
    let Some(s) = &f.signing else { return Check::timed_out(ID, scope, "git").run(config) };
    let kind = match s.format {
        "ssh" => "ssh",
        "x509" => "X.509",
        "openpgp" => "OpenPGP",
        _ => "signing",
    };
    let asked = if s.required { "git signs every commit here" } else { "commits are not signed unless asked" };
    match &s.key {
        Key::Unconfigured => Check::ok(ID, scope, "unconfigured", "no commit is signed, and none has to be"),
        Key::Ready => Check::ok(ID, scope, "ready", format!("the {kind} key can sign now; {asked}")),
        Key::Locked(file) => {
            let why = format!(
                "the {kind} key is there and needs its passphrase first, which an agent that runs alone cannot give; {asked}"
            );
            let unlock = match file {
                Some(p) => format!("ssh-add {}", arg(p)),
                None => "echo test | gpg --clearsign > /dev/null".into(),
            };
            Check::warning(ID, scope, "locked", why).run(unlock)
        }
        Key::Missing(why) => {
            let why = format!("{why}; {asked}");
            let kind = if s.required { Check::blocker } else { Check::warning };
            kind(ID.to_string(), scope, "missing", why).run(config)
        }
        Key::Unknown(why) => Check::incomplete(ID, scope, "unknown", format!("{why}; {asked}")).run(config),
        Key::Timeout => Check::timed_out(ID, scope, "the store of the signing key").run(config),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_tools_say_is_sorted() {
        for (says, want) in [
            ("ssh: Could not resolve hostname x: Name or service not known", Reach::Offline),
            ("fatal: unable to access 'https://x/': Could not resolve host: x", Reach::Offline),
            ("ssh: connect to host x port 22: Connection refused", Reach::Offline),
            ("ssh: connect to host x port 22: Connection timed out", Reach::Timeout),
            (
                "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
                Reach::Auth,
            ),
            ("fatal: could not read Username for 'https://github.com': terminal prompts disabled", Reach::Auth),
            ("fatal: Authentication failed for 'https://x/'", Reach::Auth),
            ("Host key verification failed.\nfatal: Could not read from remote repository.", Reach::HostKey),
            ("ERROR: Repository not found.\nfatal: Could not read from remote repository.", Reach::MissingOrDenied),
            ("fatal: repository 'https://github.com/o/r/' not found", Reach::MissingOrDenied),
            ("fatal: '/x' does not appear to be a git repository", Reach::Missing),
            ("fatal: Could not read from remote repository.", Reach::Unknown),
            ("SECRET", Reach::Unknown),
        ] {
            assert_eq!(sorted(says, "git@github.com:o/r.git"), want, "{says}");
        }
        assert_eq!(sorted("fatal: repository '/x' not found", "/x"), Reach::Missing);
    }

    #[test]
    fn hosts_of_ssh_addresses() {
        for (url, want) in [
            ("git@github.com:o/r.git", Some("git@github.com")),
            ("ssh://git@host:22/o/r", Some("git@host")),
            ("ssh://git:SECRET@host/o/r", Some("host")),
            ("work:o/r", Some("work")),
            ("https://host/o/r", None),
            ("/a/b:c", None),
            ("-oProxyCommand=x:o/r", None),
            ("ssh://-oProxyCommand=x/o/r", None),
        ] {
            assert_eq!(ssh_host(url).as_deref(), want, "{url}");
        }
        assert!(is_local("/a/b") && is_local("../b") && is_local("file:///a") && !is_local("https://x/y"));
    }

    #[test]
    fn agents_that_ask() {
        assert!(may_ask("/Users/x/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock"));
        assert!(may_ask("/run/user/1000/gnupg/S.gpg-agent.ssh"));
        assert!(!may_ask("/tmp/ssh-XXXX/agent.12") && !may_ask("none"));
    }
}
