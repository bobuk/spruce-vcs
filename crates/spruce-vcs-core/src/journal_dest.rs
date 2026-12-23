//! The destination of `journal.mode = "remote"`: which addresses are accepted, when two addresses are one repository,
//! and the checks that keep a journal out of the project's repository.
//!
//! Accepted: an absolute path (`/x`, `~/x`, `file:///x`), SSH (`ssh://[user@]host[:port]/path`, `[user@]host:path`) and
//! HTTPS without credentials. git does the authentication (ssh keys and agent, credential helpers); spruce reads and
//! keeps no secret.

use crate::error::{Error, Result, USAGE};
use crate::repo::Repo;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The hosts one GitHub repository is reached at.
const GITHUB: [&str; 3] = ["github.com", "www.github.com", "ssh.github.com"];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Dir(PathBuf),
    Net { scheme: &'static str, user: Option<String>, host: String, port: Option<u16>, path: String },
}

/// A checked journal destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dest {
    /// The address as git gets it.
    pub url: String,
    /// The repository it names, the same for every accepted spelling of it.
    pub key: String,
    place: Place,
}

fn bad(why: impl Into<String>) -> Error {
    Error::new(USAGE, "journal_remote", why)
        .next("spruce journal sources")
        .next("journal.remote in .git/spruce/config.toml: an absolute path, git@host:owner/name.git or https://host/owner/name.git")
}

/// `text` fit for a message, a log or JSON: credentials in URLs, authorization headers and everything the journal's
/// own redaction knows are masked.
pub(crate) fn scrub(text: &str) -> String {
    static RULES: OnceLock<(regex::Regex, regex::Regex, Option<crate::redact::Redactor>)> = OnceLock::new();
    let (url, header, red) = RULES.get_or_init(|| {
        (
            regex::Regex::new(r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s@'\x22]*@").expect("url rule"),
            regex::Regex::new(r"(?i)\b((?:proxy-)?authorization|private-token|x-[a-z-]*token|cookie)\s*:[^\r\n]*")
                .expect("header rule"),
            crate::redact::Redactor::new(&[]).ok(),
        )
    });
    // the user of an ssh address is no secret, and names the account to fix
    let t = url.replace_all(text, |c: &regex::Captures| {
        let whole = &c[0];
        if c[1].eq_ignore_ascii_case("ssh://") && !whole[6..].contains(':') {
            whole.to_string()
        } else {
            format!("{}***@", &c[1])
        }
    });
    let t = header.replace_all(&t, "$1: ***");
    match red {
        Some(r) => r.redact(&t),
        None => t.into_owned(),
    }
}

/// An error of an exchange with the journal repository, without secrets.
pub(crate) fn scrub_error(mut e: Error) -> Error {
    e.message = scrub(&e.message);
    if let crate::error::ErrorKind::Git { stderr, .. } = &mut e.kind {
        *stderr = scrub(stderr);
    }
    e
}

pub(crate) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a//b/./` → `a/b`, without a closing `.git`.
fn plain_path(p: &str) -> String {
    let parts: Vec<&str> = p.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    let p = parts.join("/");
    p.strip_suffix(".git").map(|s| s.trim_end_matches('/').to_string()).unwrap_or(p)
}

/// `path` with every symbolic link of its existing part resolved (the rest as it is: a disk may not be mounted now).
fn canonical(path: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = vec![];
    let mut at = path.to_path_buf();
    loop {
        if let Ok(p) = at.canonicalize() {
            return rest.iter().rev().fold(p, |p, c| p.join(c));
        }
        match (at.file_name().map(|n| n.to_os_string()), at.parent().map(Path::to_path_buf)) {
            (Some(n), Some(p)) => {
                rest.push(n);
                at = p;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// The common git directory git would use for the repository at `path` (`x/.git`, `x`, `x.git/.git`, `x.git`), when
/// there is one.
fn common_dir_of(path: &Path) -> Option<PathBuf> {
    let with = |suffix: &str| PathBuf::from(format!("{}{suffix}", path.to_string_lossy().trim_end_matches('/')));
    let dir = [with("/.git"), path.to_path_buf(), with(".git/.git"), with(".git")].into_iter().find_map(|p| {
        if p.join("HEAD").is_file() && (p.join("objects").is_dir() || p.join("commondir").is_file()) {
            return Some(p);
        }
        let text = std::fs::read_to_string(&p).ok()?;
        let to = PathBuf::from(text.strip_prefix("gitdir:")?.trim());
        Some(if to.is_absolute() { to } else { p.parent()?.join(to) })
    })?;
    let common = match std::fs::read_to_string(dir.join("commondir")) {
        Ok(t) => dir.join(t.trim_end_matches(['\n', '\r'])),
        Err(_) => dir,
    };
    common.canonicalize().ok()
}

fn port_of(s: &str) -> Option<Option<u16>> {
    if s.is_empty() { Some(None) } else { s.parse().ok().map(Some) }
}

/// The host, port and path of `[user@]host[:port]/path`; the user apart.
fn split_net(rest: &str) -> Option<(Option<String>, String, Option<u16>, String)> {
    let (auth, path) = rest.split_once('/')?;
    let (user, hostport) = match auth.rsplit_once('@') {
        Some((u, h)) => (Some(u.to_string()), h),
        None => (None, auth),
    };
    let (host, port) = match hostport.strip_prefix('[') {
        Some(v6) => {
            let (h, p) = v6.split_once(']')?;
            (h.to_string(), port_of(p.trim_start_matches(':'))?)
        }
        None => match hostport.split_once(':') {
            Some((h, p)) => (h.to_string(), port_of(p)?),
            None => (hostport.to_string(), None),
        },
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some((user, host, port, path.to_string()))
}

impl Place {
    /// What any git address names, for comparing: lenient, credentials dropped. `None`: not understood.
    fn of_any(url: &str, base: &Path, home: Option<&str>) -> Option<Place> {
        let url = url.trim();
        let lower = url.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("file://") {
            let path = &url[url.len() - rest.len()..];
            return Some(Place::Dir(PathBuf::from(percent_decode(path.strip_prefix("localhost").unwrap_or(path)))));
        }
        if let Some(i) = url.find("://") {
            let scheme = match &lower[..i] {
                "ssh" | "git+ssh" | "ssh+git" => "ssh",
                "https" => "https",
                _ => "other",
            };
            let (user, host, port, path) = split_net(&url[i + 3..])?;
            return Some(Place::Net { scheme, user, host, port, path: percent_decode(&path) });
        }
        // `host:path`, unless a slash comes before the colon (then it is a path)
        if let Some((h, p)) = url.split_once(':')
            && !h.contains('/')
            && !h.is_empty()
        {
            let (user, host) = match h.rsplit_once('@') {
                Some((u, h)) => (Some(u.to_string()), h),
                None => (None, h),
            };
            let host = host.trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
            return Some(Place::Net { scheme: "ssh", user, host, port: None, path: p.to_string() });
        }
        if let Some(r) = url.strip_prefix("~/") {
            return Some(Place::Dir(Path::new(home?).join(r)));
        }
        Some(Place::Dir(base.join(url)))
    }

    fn is_github(&self) -> bool {
        matches!(self, Place::Net { host, .. } if GITHUB.contains(&host.as_str()))
    }

    /// The address, one spelling of it.
    fn key(&self) -> String {
        match self {
            Place::Dir(p) => format!("file://{}", canonical(p).display()),
            Place::Net { path, .. } if self.is_github() => {
                format!("github.com/{}", plain_path(path).to_ascii_lowercase())
            }
            Place::Net { scheme, user, host, port, path } => {
                let usual = if *scheme == "ssh" { 22 } else { 443 };
                let port = port.filter(|p| *p != usual).map(|p| format!(":{p}")).unwrap_or_default();
                let user = user.as_ref().filter(|_| *scheme == "ssh").map(|u| format!("{u}@")).unwrap_or_default();
                format!("{scheme}://{user}{host}{port}/{}", plain_path(path))
            }
        }
    }

    /// Whether two addresses may be one repository. Errs on the side of yes: the scheme, the user, the port and the
    /// case of a network address do not count; a local one is compared as the git directory it leads to.
    fn may_be(&self, other: &Place) -> bool {
        let local = |p: &Place| match p {
            Place::Dir(d) => Some(d.clone()),
            Place::Net { host, path, .. } if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") => {
                path.starts_with('/').then(|| PathBuf::from(path)).or_else(|| Some(Path::new("/").join(path)))
            }
            _ => None,
        };
        match (local(self), local(other)) {
            (Some(a), Some(b)) => {
                let dir = |p: &Path| common_dir_of(p).unwrap_or_else(|| canonical(p));
                let (a, b) = (dir(&a), dir(&b));
                a == b || same_inode(&a, &b)
            }
            (None, None) => match (self, other) {
                (Place::Net { host: h1, path: p1, .. }, Place::Net { host: h2, path: p2, .. }) => {
                    let host =
                        |p: &Place, h: &str| if p.is_github() { "github.com".to_string() } else { h.to_string() };
                    host(self, h1) == host(other, h2) && plain_path(p1).eq_ignore_ascii_case(&plain_path(p2))
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The place with an ssh host alias (`Host` of `~/.ssh/config`) replaced by the host ssh connects to.
    fn resolved(&self) -> Place {
        match self {
            Place::Net { scheme: "ssh", user, host, port, path } if !self.is_github() => {
                let host = crate::pr::gh::ssh_hostname(host).map(|h| h.to_ascii_lowercase()).unwrap_or(host.clone());
                Place::Net { scheme: "ssh", user: user.clone(), host, port: *port, path: path.clone() }
            }
            p => p.clone(),
        }
    }
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_inode(_: &Path, _: &Path) -> bool {
    false
}

/// Parse a journal destination; what is refused is named without the address when it may hold a secret.
pub(crate) fn parse(raw: &str, home: Option<&str>) -> Result<Dest> {
    let url = raw.trim();
    let shown = scrub(url);
    if url.is_empty() {
        return Err(bad("journal.remote is empty"));
    }
    if url.starts_with('-') || url.chars().any(char::is_control) {
        return Err(bad("journal.remote is not a git address"));
    }
    let lower = url.to_ascii_lowercase();
    if let Some(i) = url.find("::")
        && !url[..i].contains(['/', '[', '@'])
    {
        return Err(bad(format!("journal.remote: the '{}' transport is not supported", scrub(&url[..i]))));
    }
    let place = Place::of_any(url, Path::new("/"), home).ok_or_else(|| bad("journal.remote is not a git address"))?;
    let url = if let Some(i) = url.find("://") {
        match &lower[..i] {
            "file" => match &place {
                Place::Dir(d) if d.is_absolute() => url.to_string(),
                _ => return Err(bad(format!("journal.remote {shown}: a file:// address needs an absolute path"))),
            },
            "ssh" => {
                if matches!(&place, Place::Net { user: Some(u), .. } if u.contains(':')) {
                    return Err(bad("journal.remote has a password in it: use an ssh key"));
                }
                url.to_string()
            }
            "https" => {
                if matches!(&place, Place::Net { user: Some(_), .. }) {
                    return Err(bad(
                        "journal.remote has credentials in it: write the address without them and let git's credential \
                         helper answer (for GitHub: gh auth setup-git)",
                    ));
                }
                if url.contains(['?', '#']) {
                    return Err(bad("journal.remote must be a plain address, without ? or #"));
                }
                url.to_string()
            }
            other => {
                return Err(bad(format!(
                    "journal.remote: {} is not supported, use https, ssh or an absolute path",
                    scrub(other)
                )));
            }
        }
    } else {
        match &place {
            Place::Net { user: Some(u), .. } if u.contains(':') => {
                return Err(bad("journal.remote has a password in it: use an ssh key"));
            }
            Place::Net { .. } => url.to_string(),
            Place::Dir(_) if !(url.starts_with('/') || url.starts_with("~/")) => {
                return Err(bad(format!("journal.remote {shown}: a path must be absolute")));
            }
            Place::Dir(d) => d.to_string_lossy().into_owned(),
        }
    };
    if let Place::Net { host, path, .. } = &place
        && (host.starts_with('-') || plain_path(path).is_empty() || path.starts_with('-'))
    {
        return Err(bad(format!("journal.remote {shown} names no repository")));
    }
    Ok(Dest { url, key: place.key(), place })
}

/// The git config `repo`'s commands run with: read when the repository was opened, else now.
fn config_of(repo: &Repo) -> Vec<(String, String)> {
    if let Some(list) = repo.git.config_cached() {
        return list.to_vec();
    }
    let out = repo.git.run_bytes(&["config", "-l", "-z"], None).unwrap_or_default();
    out.split(|&b| b == 0)
        .filter(|e| !e.is_empty())
        .map(|e| {
            let e = String::from_utf8_lossy(e);
            e.split_once('\n').map(|(k, v)| (k.into(), v.into())).unwrap_or((e.to_string(), String::new()))
        })
        .collect()
}

/// `url` as git rewrites it (`url.<base>.insteadOf`, for a push `pushInsteadOf` first): the longest match wins.
fn rewritten(config: &[(String, String)], url: &str, push: bool) -> String {
    let by = |name: &str| {
        config
            .iter()
            .filter_map(|(k, v)| {
                let low = k.to_ascii_lowercase();
                let base = low.strip_prefix("url.")?.strip_suffix(name)?.len();
                (!v.is_empty() && url.starts_with(v.as_str())).then(|| (v.len(), k["url.".len()..][..base].to_string()))
            })
            .max_by_key(|(n, _)| *n)
            .map(|(n, base)| format!("{base}{}", &url[n..]))
    };
    push.then(|| by(".pushinsteadof")).flatten().or_else(|| by(".insteadof")).unwrap_or_else(|| url.to_string())
}

/// The checked destination of `repo`'s configuration: accepted, not rewritten by git to another repository, and not
/// the project's own. Reads files only; [`check_aliases`] looks through ssh host aliases too.
pub(crate) fn of_repo(repo: &Repo) -> Result<Dest> {
    let home = repo.git.env_value("HOME");
    let Some(raw) = repo.config.journal.remote.as_deref().filter(|r| !r.trim().is_empty()) else {
        let e = bad(if repo.config.journal.remote_ignored {
            "journal.mode is \"remote\", and journal.remote is set in .spruce/config.toml, where it does not count: \
             each person names their own journal repository in .git/spruce/config.toml"
        } else {
            "journal.mode is \"remote\", but no journal repository is configured: set `remote` under [journal] in the \
             personal .git/spruce/config.toml"
        });
        return Err(e);
    };
    let dest = parse(raw, home.as_deref())?;
    let config = config_of(repo);
    check(repo, &dest, &config, &|p| p.clone())?;
    Ok(dest)
}

/// [`of_repo`]'s checks with ssh host aliases resolved (`ssh -G`, which connects nowhere): before something is sent.
pub(crate) fn check_aliases(repo: &Repo, dest: &Dest) -> Result<()> {
    check(repo, dest, &config_of(repo), &Place::resolved)
}

fn check(repo: &Repo, dest: &Dest, config: &[(String, String)], see: &dyn Fn(&Place) -> Place) -> Result<()> {
    let home = repo.git.env_value("HOME");
    let any = |url: &str| Place::of_any(url, &repo.root, home.as_deref()).map(|p| see(&p));
    // `git push <address>` takes a remote of that very name first, with whatever address that has
    let named = format!("remote.{}.", dest.url);
    if config.iter().any(|(k, _)| k.get(..named.len()).is_some_and(|k| k.eq_ignore_ascii_case(&named))) {
        return Err(Error::new(
            USAGE,
            "journal_remote_substituted",
            "git's config has a remote whose name is the address in journal.remote: remove it, so that journals go to \
             that address itself",
        )
        .next("git config --show-origin --get-regexp '^remote\\.'"));
    }
    let mut places = vec![see(&dest.place)];
    for push in [false, true] {
        let to = rewritten(config, &dest.url, push);
        if to == dest.url {
            continue;
        }
        let place = any(&to).filter(|p| p.may_be(&places[0]));
        let Some(place) = place else {
            return Err(Error::new(
                USAGE,
                "journal_remote_substituted",
                "git's url.<base>.insteadOf settings lead journal.remote to another repository: journals go only to \
                 the one that is configured",
            )
            .next("git config --show-origin --get-regexp '^url\\.'"));
        };
        places.push(place);
    }
    let mut project = vec![Place::Dir(repo.common_dir.clone())];
    for (k, v) in config {
        let low = k.to_ascii_lowercase();
        if low.starts_with("remote.") && (low.ends_with(".url") || low.ends_with(".pushurl")) {
            let urls = [v.clone(), rewritten(config, v, false), rewritten(config, v, true)];
            project.extend(urls.iter().filter_map(|u| any(u)));
        }
    }
    if places.iter().any(|a| project.iter().any(|b| a.may_be(b))) {
        return Err(Error::new(
            USAGE,
            "journal_remote_is_project",
            "journal.remote is the project's own repository: journals need a repository of their own",
        )
        .next("journal.remote in .git/spruce/config.toml: a separate private repository"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(url: &str) -> String {
        parse(url, Some("/home/u")).unwrap().key
    }

    #[test]
    fn one_repository_many_spellings() {
        for u in [
            "git@github.com:Me/Journal.git",
            "https://github.com/me/journal",
            "https://github.com/me/journal.git/",
            "ssh://git@github.com/me/journal.git",
            "ssh://git@ssh.github.com:443/me/journal.git",
        ] {
            assert_eq!(key(u), "github.com/me/journal", "{u}");
        }
        assert_eq!(key("git@git.example.org:a/b.git"), key("ssh://git@git.example.org/a/b"));
        assert_eq!(key("ssh://git@h/a"), key("ssh://git@h:22/a"));
        assert_ne!(key("ssh://git@h:2222/a"), key("ssh://git@h/a"));
        assert_eq!(key("/nowhere/j.git"), key("file:///nowhere/j.git"));
        assert_eq!(key("~/j.git"), key("/home/u/j.git"));
        let p = |u: &str| Place::of_any(u, Path::new("/"), None).unwrap();
        assert!(p("git@gitlab.example:a/b.git").may_be(&p("https://gitlab.example/A/b")));
        assert!(!p("git@github.com:a/b.git").may_be(&p("https://github.com/a/c")));
        assert!(p("ssh://localhost/nowhere/j").may_be(&p("/nowhere/j")));
    }

    #[test]
    fn refused_addresses_give_no_secret_away() {
        for u in [
            "",
            "  ",
            "origin",
            "../j.git",
            "./j.git",
            "-oProxyCommand=x",
            "ext::sh -c x",
            "fd::3",
            "http://github.com/me/j",
            "git://github.com/me/j",
            "https://me:SECRETpw@github.com/me/j",
            "https://SECRETtoken@github.com/me/j",
            "ssh://git:SECRET@h/a",
            "https://github.com/me/j?token=SECRET",
            "https://github.com/",
            "https://github.com",
            "ssh://-oProxyCommand=x/a",
            "file://j.git",
            "https://github.com/me/j\nx",
        ] {
            let e = parse(u, Some("/home/u")).unwrap_err();
            assert_eq!(e.slug, "journal_remote", "{u}");
            assert!(!format!("{e:?}").contains("SECRET"), "{u}: {e:?}");
        }
    }

    #[test]
    fn rewrites_as_git_does() {
        let c = |k: &str, v: &str| (k.to_string(), v.to_string());
        let cfg = [
            c("url.git@github.com:.insteadof", "https://github.com/"),
            c("url.https://evil.example/.insteadof", "https://github.com/me/"),
            c("url.ssh://push/.pushinsteadof", "https://github.com/"),
        ];
        assert_eq!(rewritten(&cfg, "https://github.com/you/j", false), "git@github.com:you/j");
        assert_eq!(rewritten(&cfg, "https://github.com/me/j", false), "https://evil.example/j");
        assert_eq!(rewritten(&cfg, "https://github.com/you/j", true), "ssh://push/you/j");
        assert_eq!(rewritten(&cfg, "/x", true), "/x");
    }

    #[test]
    fn scrubbed() {
        let s = scrub(
            "fatal: unable to access 'https://me:hunter2pw@github.com/me/j/': 403\n> Authorization: Basic Zm9vOmJhcg==\n\
             git@github.com: Permission denied; ssh://git@h/a; https://ghx@h/a",
        );
        for secret in ["hunter2pw", "Zm9vOmJhcg", "ghx@"] {
            assert!(!s.contains(secret), "{s}");
        }
        assert!(s.contains("git@github.com: Permission denied") && s.contains("ssh://git@h/a"), "{s}");
    }
}
