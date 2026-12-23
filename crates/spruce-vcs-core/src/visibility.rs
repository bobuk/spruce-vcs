//! Who can read what a push sends. A [`Destination`] is where a push of a remote really goes: every push URL of it, after
//! `pushurl`, `url.<base>.insteadOf` and `pushInsteadOf`. It is private only when all of them are repositories on
//! github.com that the user's `gh` says are private, asked now. Everything else is public or unknown, and unknown is
//! handled as public: another host, a local path, no `gh`, no answer in time, an answer that is not understood.

use crate::repo::Repo;
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// How long `gh` may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
    Unknown,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Public => "public",
            Visibility::Private => "private",
            Visibility::Unknown => "unknown",
        }
    }
}

/// Where a push goes, and who can read it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Destination {
    /// The URLs a push sends to, as git resolves them. They may hold a password: [`Destination::json`] masks it.
    pub urls: Vec<String>,
    /// `owner/name` on github.com, when that is what was asked about.
    pub repository: Option<String>,
    pub visibility: Visibility,
    /// Why it is unknown.
    pub reason: Option<String>,
}

impl Destination {
    /// Nobody but the people its owner let in can read it: known for sure.
    pub fn is_private(&self) -> bool {
        self.visibility == Visibility::Private
    }

    pub fn json(&self) -> Value {
        let urls: Vec<String> = self.urls.iter().map(|u| crate::journal_dest::scrub(u)).collect();
        json!({ "visibility": self.visibility.as_str(), "repository": self.repository, "reason": self.reason,
                "push_urls": urls })
    }

    fn unknown(urls: Vec<String>, repository: Option<String>, reason: impl Into<String>) -> Destination {
        Destination { urls, repository, visibility: Visibility::Unknown, reason: Some(reason.into()) }
    }
}

/// Who can read what goes to `urls`.
pub(crate) fn ask(repo: &Repo, urls: Vec<String>) -> Destination {
    let mut found: Option<Destination> = None;
    for url in &urls {
        let one = match github(url) {
            None => Destination::unknown(vec![], None, "not a github.com repository"),
            Some(name) => match gh(repo, &name) {
                Ok(visibility) => Destination { urls: vec![], repository: Some(name), visibility, reason: None },
                Err(why) => Destination::unknown(vec![], Some(name), why),
            },
        };
        // the one that most people can read, or that says least, speaks for all
        let open = |d: &Destination| match d.visibility {
            Visibility::Private => 0,
            Visibility::Unknown => 1,
            Visibility::Public => 2,
        };
        if found.as_ref().is_none_or(|f| open(&one) > open(f)) {
            found = Some(one);
        }
    }
    match found {
        Some(d) => Destination { urls, ..d },
        None => Destination::unknown(vec![], None, "its push URL cannot be read"),
    }
}

/// The URLs `git push <remote>` sends to, from the config as it is now (a handle may be older than the last
/// `git remote set-url`). Empty: they cannot be told.
pub(crate) fn urls(repo: &Repo, remote: &str) -> Vec<String> {
    let config = crate::gitfiles::config(&repo.git_dir, &repo.common_dir, repo.git.envs());
    if let Some(urls) = config.and_then(|c| push_urls(&c, remote)) {
        return urls;
    }
    let out = repo.git.run(&["remote", "get-url", "--push", "--all", remote]).unwrap_or_default();
    out.lines().filter(|l| !l.is_empty()).map(String::from).collect()
}

/// git's own rules (`remote.c`): `pushurl` with `insteadOf`; without one, `url` with `pushInsteadOf`, else with
/// `insteadOf`. The longest prefix wins, the first of equal ones. `None`: only git can tell.
fn push_urls(config: &[(String, String)], remote: &str) -> Option<Vec<String>> {
    let values = |key: &str| -> Vec<&str> {
        let key = format!("remote.{remote}.{key}");
        config.iter().filter(|(k, _)| *k == key).map(|(_, v)| v.as_str()).collect()
    };
    let (url, pushurl) = (values("url"), values("pushurl"));
    // (an empty value clears the list in newer versions of git only; without a URL, old files may name one)
    if url.is_empty() || url.iter().chain(&pushurl).any(|u| u.is_empty()) {
        return None;
    }
    let rules = |key: &str| -> Vec<(&str, &str)> {
        let of = |(k, v): &'_ (String, String)| k.starts_with("url.") && k.ends_with(key) && !v.is_empty();
        let list = config.iter().filter(|e| of(e));
        list.map(|(k, v)| (&k["url.".len()..k.len() - key.len()], v.as_str())).collect()
    };
    let rewrite = |url: &str, rules: &[(&str, &str)]| -> Option<String> {
        let mut best: Option<(&str, &str)> = None;
        for (base, prefix) in rules.iter().filter(|(_, p)| url.starts_with(p)) {
            if best.is_none_or(|(_, b)| prefix.len() > b.len()) {
                best = Some((base, prefix));
            }
        }
        best.map(|(base, prefix)| format!("{base}{}", &url[prefix.len()..]))
    };
    let instead = rules(".insteadof");
    let plain = |u: &&str| rewrite(u, &instead).unwrap_or_else(|| u.to_string());
    if !pushurl.is_empty() {
        return Some(pushurl.iter().map(plain).collect());
    }
    let push = rules(".pushinsteadof");
    let pushed: Vec<String> = url.iter().filter_map(|u| rewrite(u, &push)).collect();
    Some(if pushed.is_empty() { url.iter().map(plain).collect() } else { pushed })
}

/// `owner/name` of a URL that git takes to a repository on github.com. Anything out of the ordinary is not one: a host
/// alias of ssh, a helper (`ext::`), a port, a query, `..` in the path.
fn github(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let scheme = ["https://", "http://", "ssh://", "git+ssh://", "ssh+git://", "git://"];
    let (host, path) = match scheme.iter().find(|s| lower.starts_with(**s)) {
        Some(s) => url[s.len()..].split_once('/')?,
        None if url.contains("://") || url.contains("::") => return None,
        // `[user@]host:path`; a slash before the colon makes it a path
        None => url.split_once(':').filter(|(host, _)| !host.contains('/'))?,
    };
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h).to_ascii_lowercase();
    let host = host.strip_suffix(":443").or_else(|| host.strip_suffix(":22")).unwrap_or(&host);
    if !["github.com", "www.github.com", "ssh.github.com"].contains(&host) {
        return None;
    }
    let path = path.trim_matches('/');
    let (owner, name) = path.split_once('/')?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let good = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['.', '-'])
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    // (`owner/.github` is an ordinary name)
    (good(owner) && (good(name) || name == ".github")).then(|| format!("{owner}/{name}"))
}

/// Ask `gh` whether a repository on github.com is private. An error says why that is not known.
fn gh(repo: &Repo, name: &str) -> Result<Visibility, String> {
    let mut c = std::process::Command::new("gh");
    // the host too: `GH_HOST` must not send the question elsewhere
    c.args(["repo", "view", &format!("github.com/{name}"), "--json", "nameWithOwner,visibility"]);
    c.current_dir(&repo.root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    c.envs(repo.opts.git_env.iter().map(|(k, v)| (k, v)));
    c.env("GH_PROMPT_DISABLED", "1").env("GH_NO_UPDATE_NOTIFIER", "1").env("NO_COLOR", "1").env_remove("GH_FORCE_TTY");
    let out = run(c, PATIENCE)?;
    let answer: Value = serde_json::from_slice(&out).map_err(|_| "gh gave an answer that is not understood")?;
    let (Some(found), Some(visibility)) = (answer["nameWithOwner"].as_str(), answer["visibility"].as_str()) else {
        return Err("gh gave an answer that is not understood".into());
    };
    if !found.eq_ignore_ascii_case(name) {
        // (renamed or moved: a push to the old name may still arrive, but the answer is not about what was asked)
        return Err("gh answered about another repository: the remote's URL is out of date".into());
    }
    match visibility.to_ascii_uppercase().as_str() {
        "PUBLIC" => Ok(Visibility::Public),
        "PRIVATE" => Ok(Visibility::Private),
        "INTERNAL" => Err("everyone in its enterprise can read it".into()),
        _ => Err("gh gave an answer that is not understood".into()),
    }
}

/// The output of a program that ends well within `patience`; it and what it started are stopped after that.
fn run(mut c: std::process::Command, patience: Duration) -> Result<Vec<u8>, String> {
    use std::io::Read;
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let start = Instant::now();
    let mut child = crate::git::spawn(&mut c).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "gh is not installed",
        _ => "gh cannot be run",
    })?;
    let stdout = child.stdout.take();
    let (tx, rx) = std::sync::mpsc::channel();
    // (not waited for: something gh left behind may keep the pipe open)
    std::thread::spawn(move || {
        let mut text = vec![];
        let read = stdout.map(|s| s.take(64 * 1024).read_to_end(&mut text));
        let _ = tx.send(matches!(read, Some(Ok(_))).then_some(text));
    });
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < patience => std::thread::sleep(pause),
            _ => break None,
        }
        pause = (pause * 2).min(Duration::from_millis(20));
    };
    let left = patience.saturating_sub(start.elapsed()).max(Duration::from_millis(50));
    let text = status.and_then(|_| rx.recv_timeout(left).ok());
    if text.is_none() {
        stop(child.id());
        let _ = child.kill();
        let _ = child.wait();
    }
    match (status, text.flatten()) {
        (None, _) | (_, None) => Err(format!("gh did not answer in {} s", patience.as_secs())),
        (Some(s), _) if !s.success() => Err("gh could not say (is it logged in?)".into()),
        (_, Some(text)) => Ok(text),
    }
}

/// Stop the process group of `pid`.
fn stop(pid: u32) {
    if cfg!(unix) {
        let mut c = std::process::Command::new("kill");
        c.args(["-KILL", "--", &format!("-{pid}")]);
        let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    } else {
        crate::fsmonitor::kill(pid, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_on_github() {
        let some = |s: &str| Some(s.to_string());
        for url in [
            "https://github.com/o/n",
            "https://github.com/o/n.git",
            "https://user:token@github.com/o/n.git/",
            "git@github.com:o/n.git",
            "github.com:o/n",
            "ssh://git@github.com/o/n.git",
            "ssh://git@ssh.github.com:443/o/n.git",
            "HTTPS://GitHub.com/o/n",
        ] {
            assert_eq!(github(url), some("o/n"), "{url}");
        }
        for url in [
            "/srv/github.com/o/n.git",
            "../o/n.git",
            "file:///github.com/o/n",
            "ext::ssh github.com o/n",
            "https::https://github.com/o/n",
            "https://github.com.evil.org/o/n",
            "https://github.com@evil.org/o/n",
            "https://ghe.example.com/o/n",
            "git@github-work:o/n.git",
            "https://github.com/o",
            "https://github.com/o/n/x",
            "https://github.com/o/../n",
            "https://github.com/o/n?x=1",
            "./github.com:o/n",
            "",
        ] {
            assert_eq!(github(url), None, "{url}");
        }
    }

    #[test]
    fn push_urls_are_the_ones_of_git() {
        let dir = tempfile::tempdir().unwrap();
        let git = crate::git::Git::new(dir.path())
            .with_env("GIT_CONFIG_GLOBAL", "/dev/null")
            .with_env("GIT_CONFIG_NOSYSTEM", "1");
        git.run(&["init", "-q"]).unwrap();
        let check = |set: &[(&str, &str)]| {
            let file = dir.path().join(".git/config");
            std::fs::write(&file, "[core]\n\trepositoryformatversion = 0\n").unwrap();
            for (k, v) in set {
                git.run(&["config", "--add", k, v]).unwrap();
            }
            let want = git.run(&["remote", "get-url", "--push", "--all", "origin"]).unwrap();
            let config = crate::gitfiles::parse(&std::fs::read(&file).unwrap()).unwrap();
            let got = push_urls(&config, "origin").unwrap();
            assert_eq!(got, want.lines().collect::<Vec<_>>(), "{set:?}");
        };
        let url = ("remote.origin.url", "gh:o/n.git");
        let two = ("remote.origin.url", "/srv/n.git");
        let push = ("remote.origin.pushurl", "gh:p/n.git");
        let short = ("url.https://github.com/.insteadOf", "gh:");
        let long = ("url.git@github.com:x/.insteadOf", "gh:o/");
        let same = ("url.https://other.org/.insteadOf", "gh:");
        let only = ("url.ssh://git@github.com/.pushInsteadOf", "gh:");
        for set in [
            &[url][..],
            &[url, two],
            &[url, push],
            &[url, short],
            &[url, short, long],
            &[url, long, short],
            &[url, short, same],
            &[url, only],
            &[url, only, short],
            &[url, two, only],
            &[url, push, only],
            &[url, push, only, short],
        ] {
            check(set);
        }
        assert_eq!(push_urls(&[], "origin"), None);
        assert_eq!(push_urls(&[("remote.origin.url".into(), String::new())], "origin"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_does_not_end_is_stopped() {
        let sh = |script: &str| {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            run(c, Duration::from_millis(400))
        };
        assert_eq!(sh("echo yes"), Ok(b"yes\n".to_vec()));
        assert!(sh("exit 3").unwrap_err().contains("could not say"));
        let start = Instant::now();
        assert!(sh("sleep 30").unwrap_err().contains("did not answer"));
        assert!(sh("sleep 30 & echo yes").unwrap_err().contains("did not answer"), "a child keeps the pipe");
        assert!(start.elapsed() < Duration::from_secs(10));
        let mut none = std::process::Command::new("spruce-no-such-program");
        assert!(
            run(
                {
                    none.stdout(Stdio::piped());
                    none
                },
                PATIENCE
            )
            .unwrap_err()
            .contains("not installed")
        );
    }
}
