//! Talking to GitHub through the user's `gh` (its login; spruce keeps no token): REST calls with `gh api`, and the
//! repository a git remote points at.

use crate::error::{Error, ErrorKind, GENERAL, NETWORK, Result, USAGE};
use crate::repo::Repo;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The `gh` program spruce runs, and extra environment for it (`Default`: `gh` from `PATH`, no extra environment).
#[derive(Clone, Debug)]
pub struct Gh {
    pub program: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Default for Gh {
    fn default() -> Self {
        Gh { program: PathBuf::from("gh"), env: vec![] }
    }
}

impl Gh {
    /// The one the `spruce` program runs: `$SPRUCE_GH`, else `gh` from `PATH`.
    pub fn from_env() -> Gh {
        let named = std::env::var_os("SPRUCE_GH").filter(|p| !p.is_empty());
        named.map_or_else(Gh::default, |p| Gh { program: PathBuf::from(p), env: vec![] })
    }
}

/// A GitHub repository: the host (`github.com`, or a GitHub Enterprise host) and `owner/name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhRepo {
    pub host: String,
    pub repo: String,
}

impl GhRepo {
    /// `[HOST/]OWNER/NAME` as `gh --repo` takes it.
    pub fn arg(&self) -> String {
        if self.host == "github.com" { self.repo.clone() } else { format!("{}/{}", self.host, self.repo) }
    }

    pub fn name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }
}

fn gh_error(args: &[&str], stderr: &str) -> Error {
    let msg = stderr.trim();
    let low = msg.to_lowercase();
    let what = args.iter().take(3).copied().collect::<Vec<_>>().join(" ");
    let message = format!("gh {what}: {}", if msg.is_empty() { "failed" } else { msg });
    if low.contains("gh auth login") || low.contains("not logged in") || low.contains("authentication") {
        return Error::of(ErrorKind::Auth, "gh_auth", message).next("gh auth login");
    }
    // ("Could not resolve to a node" is GitHub's answer about something that is not there)
    let offline = [
        "could not resolve host",
        "error connecting to",
        "connection refused",
        "network is unreachable",
        "timeout",
        "no such host",
    ];
    if offline.iter().any(|w| low.contains(w)) {
        return Error::new(NETWORK, "gh_offline", message);
    }
    Error::new(GENERAL, "gh", message)
}

impl Gh {
    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(&self.program);
        c.args(args).current_dir(dir).envs(self.env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null());
        c
    }

    fn missing(&self) -> Error {
        Error::new(USAGE, "gh_missing", format!("cannot run {}: GitHub CLI is needed", self.program.display()))
            .next("install gh (https://cli.github.com) and run `gh auth login`")
    }

    /// Run gh in `dir`; its stdout.
    pub fn run(&self, dir: &Path, args: &[&str]) -> Result<String> {
        let out = self.command(dir, args).output().map_err(|_| self.missing())?;
        if !out.status.success() {
            return Err(gh_error(args, &String::from_utf8_lossy(&out.stderr)));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn host_args<'a>(host: &'a str, args: &mut Vec<&'a str>) {
        if host != "github.com" && !host.is_empty() {
            args.extend(["--hostname", host]);
        }
    }

    /// `gh api PATH`: one JSON document.
    pub fn api(&self, dir: &Path, host: &str, path: &str) -> Result<Value> {
        let mut args = vec!["api"];
        Self::host_args(host, &mut args);
        args.push(path);
        let out = self.run(dir, &args)?;
        serde_json::from_str(&out).map_err(|e| Error::new(GENERAL, "gh_output", format!("gh api {path}: {e}")))
    }

    /// `gh api --paginate PATH`: the pages' arrays as one list. Pages that are objects (`{"check_runs": [...]}`)
    /// give the array under `key`.
    pub fn api_pages(&self, dir: &Path, host: &str, path: &str, key: Option<&str>) -> Result<Vec<Value>> {
        let mut args = vec!["api", "--paginate"];
        Self::host_args(host, &mut args);
        args.push(path);
        let out = self.run(dir, &args)?;
        let mut items = vec![];
        // pages come one after another (`[...][...]`), not as one document
        for page in serde_json::Deserializer::from_str(&out).into_iter::<Value>() {
            let page = page.map_err(|e| Error::new(GENERAL, "gh_output", format!("gh api {path}: {e}")))?;
            match (page, key) {
                (Value::Array(a), _) => items.extend(a),
                (Value::Object(mut o), Some(k)) => {
                    if let Some(Value::Array(a)) = o.remove(k) {
                        items.extend(a);
                    }
                }
                _ => {}
            }
        }
        Ok(items)
    }

    /// `gh api -X POST PATH -f k=v ...`: the created object.
    pub fn api_post(&self, dir: &Path, host: &str, path: &str, fields: &[(&str, &str)]) -> Result<Value> {
        self.api_post_typed(dir, host, path, fields, &[])
    }

    /// `api_post` with fields that go as JSON numbers or booleans (`-F`) too.
    pub fn api_post_typed(
        &self,
        dir: &Path,
        host: &str,
        path: &str,
        fields: &[(&str, &str)],
        typed: &[(&str, &str)],
    ) -> Result<Value> {
        let kv: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let tv: Vec<String> = typed.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut args = vec!["api", "-X", "POST"];
        Self::host_args(host, &mut args);
        args.push(path);
        for f in &kv {
            args.extend(["-f", f.as_str()]);
        }
        for f in &tv {
            args.extend(["-F", f.as_str()]);
        }
        let out = self.run(dir, &args)?;
        serde_json::from_str(&out).map_err(|e| Error::new(GENERAL, "gh_output", format!("gh api {path}: {e}")))
    }

    /// `gh api -X PATCH PATH -f key=value`: the changed object.
    pub fn api_patch(&self, dir: &Path, host: &str, path: &str, key: &str, value: &str) -> Result<Value> {
        let field = format!("{key}={value}");
        let mut args = vec!["api", "-X", "PATCH"];
        Self::host_args(host, &mut args);
        args.extend([path, "-f", &field]);
        let out = self.run(dir, &args)?;
        serde_json::from_str(&out).map_err(|e| Error::new(GENERAL, "gh_output", format!("gh api {path}: {e}")))
    }

    /// The login `gh` works as. (GraphQL also tells it to the token of an app, which has no `user`.)
    pub fn viewer(&self, dir: &Path, host: &str) -> Result<String> {
        let v = self.graphql(dir, host, "query{viewer{login}}", &[], &[])?;
        let login = v["viewer"]["login"].as_str().filter(|l| !l.is_empty()).map(String::from);
        login.ok_or_else(|| Error::new(GENERAL, "gh_output", "GitHub did not say who gh is logged in as"))
    }

    /// `gh api graphql -f query=Q -f k=v ... -F k=n ...`: the `data` object. `strings` go as they are (`-f`),
    /// `typed` as JSON numbers or booleans (`-F`).
    pub fn graphql(
        &self,
        dir: &Path,
        host: &str,
        query: &str,
        strings: &[(&str, &str)],
        typed: &[(&str, &str)],
    ) -> Result<Value> {
        let q = format!("query={query}");
        let kv = |l: &[(&str, &str)]| l.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>();
        let (fs, ts) = (kv(strings), kv(typed));
        let mut args = vec!["api", "graphql"];
        Self::host_args(host, &mut args);
        args.extend(["-f", q.as_str()]);
        for f in &fs {
            args.extend(["-f", f.as_str()]);
        }
        for f in &ts {
            args.extend(["-F", f.as_str()]);
        }
        let out = self.run(dir, &args)?;
        let v: Value =
            serde_json::from_str(&out).map_err(|e| Error::new(GENERAL, "gh_output", format!("gh api graphql: {e}")))?;
        Ok(v["data"].clone())
    }

    /// The bytes at `url` through `gh api` (so GitHub hosts get the user's login), at most `cap` bytes. `Err`: why
    /// not (`too_big`, or what gh said).
    pub fn download(&self, dir: &Path, url: &str, cap: u64) -> std::result::Result<Vec<u8>, String> {
        let mut child = self
            .command(dir, &["api", "-H", "Accept: */*", url])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run gh: {e}"))?;
        let mut data = vec![];
        let read = child.stdout.take().map(|o| o.take(cap + 1).read_to_end(&mut data));
        if data.len() as u64 > cap {
            let _ = child.kill();
            let _ = child.wait();
            return Err("too_big".into());
        }
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        match (read, status.success()) {
            (Some(Ok(_)), true) => Ok(data),
            _ => Err(err.trim().lines().next().unwrap_or("download failed").to_string()),
        }
    }
}

/// `owner/name` of a GitHub URL path (`/owner/name.git`, `owner/name`, `/owner/name/pull/7`), and what follows.
fn split_path(path: &str) -> Option<(String, Vec<&str>)> {
    let mut parts = path.trim_matches('/').split('/').filter(|p| !p.is_empty());
    let owner = parts.next()?;
    let name = parts.next()?.trim_end_matches(".git");
    if name.is_empty() {
        return None;
    }
    Some((format!("{owner}/{name}"), parts.collect()))
}

/// The GitHub repository of a git remote URL (`https://github.com/o/n.git`, `git@github.com:o/n.git`,
/// `ssh://git@host/o/n`); `None` for a local path or anything without a host.
pub fn parse_remote_url(url: &str) -> Option<GhRepo> {
    let u = gix_url::parse(url.trim()).ok()?;
    let host = u.host()?.to_string();
    let path = String::from_utf8_lossy(&u.path).into_owned();
    let (repo, _) = split_path(&path)?;
    Some(GhRepo { host, repo })
}

/// A pull request URL (`https://github.com/o/n/pull/12`): its repository and number.
pub fn parse_pr_url(url: &str) -> Option<(GhRepo, u64)> {
    let u = gix_url::parse(url.trim()).ok()?;
    let host = u.host()?.to_string();
    let path = String::from_utf8_lossy(&u.path).into_owned();
    let (repo, rest) = split_path(&path)?;
    match rest.as_slice() {
        ["pull", n, ..] | ["pulls", n, ..] => Some((GhRepo { host, repo }, n.parse().ok()?)),
        _ => None,
    }
}

/// The GitHub repository behind `remote`: from its URL, else as `gh repo view` sees this clone.
pub fn repo_of_remote(repo: &Repo, gh: &Gh, remote: &str) -> Result<GhRepo> {
    let url = repo.git.run(&["remote", "get-url", remote]).map_err(|_| {
        Error::new(USAGE, "no_remote", format!("remote '{remote}' is not configured")).next("git remote -v")
    })?;
    if let Some(mut r) = parse_remote_url(&url) {
        // an ssh host alias (`git@github-work:o/n.git`, a Host of ~/.ssh/config): its real host name
        if is_ssh(&url)
            && r.host != "github.com"
            && let Some(h) = ssh_hostname(&r.host)
        {
            r.host = h;
        }
        return Ok(r);
    }
    let v: Value = serde_json::from_str(&gh.run(&repo.root, &["repo", "view", "--json", "nameWithOwner,url"])?)
        .map_err(|e| Error::new(GENERAL, "gh_output", format!("gh repo view: {e}")))?;
    let name = v["nameWithOwner"].as_str().unwrap_or_default().to_string();
    let host = v["url"].as_str().and_then(parse_remote_url).map(|r| r.host).unwrap_or_else(|| "github.com".into());
    if name.is_empty() {
        return Err(Error::new(USAGE, "not_github", format!("remote '{remote}' is not a GitHub repository")));
    }
    Ok(GhRepo { host, repo: name })
}

fn is_ssh(url: &str) -> bool {
    gix_url::parse(url.trim()).is_ok_and(|u| u.scheme == gix_url::Scheme::Ssh)
}

/// The `hostname` ssh would connect to for `alias` (`ssh -G`, which reads the config and connects nowhere).
pub(crate) fn ssh_hostname(alias: &str) -> Option<String> {
    if alias.starts_with('-') {
        return None;
    }
    let out = std::process::Command::new("ssh").args(["-G", alias]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    parse_ssh_g(&String::from_utf8_lossy(&out.ok().filter(|o| o.status.success())?.stdout))
}

/// `hostname` of `ssh -G` output.
pub(crate) fn parse_ssh_g(out: &str) -> Option<String> {
    out.lines().find_map(|l| l.strip_prefix("hostname ")).map(|h| h.trim().to_string()).filter(|h| !h.is_empty())
}

/// The URL to push to `owner/name` (a fork) in the scheme of `upstream_url`: ssh (same user and host alias, so
/// the user's ssh setup fits) when the upstream is ssh, https otherwise.
pub fn fork_url(upstream_url: &str, host: &str, owner: &str, name: &str) -> String {
    match gix_url::parse(upstream_url.trim()) {
        Ok(u) if u.scheme == gix_url::Scheme::Ssh && u.host().is_some() => {
            let user = u.user().unwrap_or("git");
            let h = u.host().unwrap_or(host);
            match u.port {
                Some(p) => format!("ssh://{user}@{h}:{p}/{owner}/{name}.git"),
                None => format!("{user}@{h}:{owner}/{name}.git"),
            }
        }
        Ok(u) if u.host().is_some() => format!("https://{}/{owner}/{name}.git", u.host().unwrap_or(host)),
        _ => format!("https://{host}/{owner}/{name}.git"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_aliases_and_fork_urls() {
        assert_eq!(parse_ssh_g("user git\nhostname github.com\nport 22\n"), Some("github.com".into()));
        assert_eq!(parse_ssh_g("user git\n"), None);
        assert!(
            is_ssh("git@github-work:o/n.git")
                && is_ssh("ssh://git@github.com/o/n")
                && !is_ssh("https://github.com/o/n")
        );
        assert_eq!(fork_url("git@github-work:o/n.git", "github.com", "me", "n"), "git@github-work:me/n.git");
        assert_eq!(fork_url("ssh://git@ghe.x:2222/o/n", "ghe.x", "me", "n"), "ssh://git@ghe.x:2222/me/n.git");
        assert_eq!(fork_url("https://github.com/o/n.git", "github.com", "me", "n"), "https://github.com/me/n.git");
        assert_eq!(fork_url("/tmp/remote.git", "github.com", "me", "n"), "https://github.com/me/n.git");
    }

    #[test]
    fn remote_urls() {
        let gh = |h: &str, r: &str| Some(GhRepo { host: h.into(), repo: r.into() });
        assert_eq!(parse_remote_url("https://github.com/bobuk/spruce-vcs.git"), gh("github.com", "bobuk/spruce-vcs"));
        assert_eq!(parse_remote_url("git@github.com:bobuk/spruce-vcs.git"), gh("github.com", "bobuk/spruce-vcs"));
        assert_eq!(parse_remote_url("ssh://git@ghe.example.com/a/b"), gh("ghe.example.com", "a/b"));
        assert_eq!(parse_remote_url("/tmp/remote.git"), None);
        assert_eq!(
            parse_pr_url("https://github.com/o/n/pull/12/files"),
            Some((GhRepo { host: "github.com".into(), repo: "o/n".into() }, 12))
        );
        assert_eq!(parse_pr_url("https://github.com/o/n/issues/12"), None);
    }
}
