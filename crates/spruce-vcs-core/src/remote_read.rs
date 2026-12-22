//! Reading files without a clone: `spruce ls` and `spruce cat`, of this repository or (`--remote`) of any git
//! repository.
//!
//! A remote is read through a cache: a bare partial clone per URL (`<cache root>/<hash of the URL>`), set up with
//! `--filter=blob:none`. A read asks the remote for its refs (`git ls-remote`), fetches just the ref it needs when
//! the cache does not have that commit yet (commits and trees, no file contents), and fetches the blobs it reads on
//! demand, many in one request. A commit already in the cache, given by its full id, is read without the network.
//!
//! Concurrent calls take a lock file next to the cache (`<hash>.lock`), and a new cache is set up in a temporary
//! directory and renamed into place, so a killed process never leaves a half-made one behind.
//!
//! The cache root is the caller's choice (the CLI follows the platform convention); nothing here reads the
//! environment.

use crate::error::{Error, ErrorKind, NETWORK, Result, USAGE};
use crate::git::Git;
use crate::output::Out;
use crate::repo::Repo;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long to wait for another process that holds a cache's lock.
const LOCK_WAIT: Duration = Duration::from_secs(120);
/// A lock file older than this is left over from a killed process.
const LOCK_STALE: Duration = Duration::from_secs(600);
/// Where fetched refs are kept in a cache: `refs/cache/<the remote's ref name>` (keeps their objects reachable).
const CACHE_REFS: &str = "refs/cache/";

/// One entry of a tree.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `100644`, `100755`, `120000` (symlink), `040000` (directory), `160000` (submodule).
    pub mode: String,
    /// `blob`, `tree` or `commit` (a submodule).
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    /// Size in bytes of a blob; `None` for trees and submodules.
    pub size: Option<u64>,
    /// From the root of the repository.
    pub path: String,
}

/// What a revision argument resolved to.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// As given (or the default: `main`).
    pub rev: String,
    /// The full ref it named (`refs/heads/main`, `refs/marks/prod`), `None` for a commit id.
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    pub commit: String,
}

/// A file read with [`Source::cat`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub at: Resolved,
    pub path: String,
    pub mode: String,
    pub id: String,
    pub data: Vec<u8>,
}

impl File {
    /// Not valid UTF-8, or has a NUL byte.
    pub fn is_binary(&self) -> bool {
        self.data.contains(&0) || std::str::from_utf8(&self.data).is_err()
    }
}

/// The cache of one remote, locked for as long as it is open.
pub struct Remote {
    pub url: String,
    /// The bare repository.
    pub dir: PathBuf,
    /// Never fetches by itself (`GIT_NO_LAZY_FETCH`): every fetch is an explicit `git fetch`, so a network failure
    /// is reported as one.
    git: Git,
    /// (boxed: `Git` is large, and `Source` holds a `Remote`)
    fetch_git: Box<Git>,
    /// Set up by this call: removed again when nothing was fetched into it (a wrong URL leaves nothing behind).
    created: bool,
    _lock: Lock,
}

impl Drop for Remote {
    fn drop(&mut self) {
        if self.created && self.git.run(&["for-each-ref", "--count=1", CACHE_REFS]).is_ok_and(|s| s.is_empty()) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// What `ls` and `cat` read: this repository, or a remote through its cache.
pub enum Source<'a> {
    Repo(&'a Repo),
    Remote(Remote),
}

/// The URL a `--remote` argument names: a remote of `repo` (`origin`) by its URL, a URL as it is (`https://…`,
/// `git@host:path`, `file://…`), or a local path made absolute (from `cwd`) as a `file://` URL.
pub fn remote_url(repo: Option<&Repo>, arg: &str, cwd: &Path) -> String {
    if let Some(r) = repo
        && !arg.starts_with('-')
        && let Ok(url) = r.git.run(&["remote", "get-url", arg])
        && !url.is_empty()
    {
        // a remote's local path is relative to the repository
        return normalize_url(&url, &r.root);
    }
    normalize_url(arg, cwd)
}

fn normalize_url(url: &str, base: &Path) -> String {
    if let Some(path) = url.strip_prefix("file://")
        && let Ok(abs) = Path::new(path).canonicalize()
    {
        return format!("file://{}", abs.display());
    }
    let scp_like = url.find(':').is_some_and(|c| !url[..c].contains('/') && c > 1);
    if url.contains("://") || scp_like {
        return url.trim_end_matches('/').to_string();
    }
    let p = base.join(url);
    match p.canonicalize() {
        Ok(abs) => format!("file://{}", abs.display()),
        Err(_) => url.to_string(),
    }
}

/// The cache directory of `url` under `cache_root`.
pub fn cache_dir(cache_root: &Path, url: &str) -> PathBuf {
    let hash = sha1_smol::Sha1::from(url.as_bytes()).digest().to_string();
    cache_root.join(&hash[..20])
}

impl Remote {
    /// Open the cache of `url` under `cache_root`, setting it up the first time. `git_env`: extra environment for
    /// git (e.g. `GIT_SSH_COMMAND`). Nothing is fetched yet.
    pub fn open(cache_root: &Path, url: &str, git_env: Vec<(String, String)>) -> Result<Remote> {
        std::fs::create_dir_all(cache_root)?;
        let dir = cache_dir(cache_root, url);
        let lock = Lock::take(&dir.with_extension("lock"))?;
        let mut env = git_env;
        // never the repository the caller happens to be in (git hooks set these)
        env.retain(|(k, _)| !matches!(k.as_str(), "GIT_DIR" | "GIT_WORK_TREE" | "GIT_INDEX_FILE" | "GIT_COMMON_DIR"));
        let created = !dir.join("HEAD").is_file();
        if created {
            setup(&dir, url, &env)?;
        }
        env.push(("GIT_DIR".into(), dir.display().to_string()));
        let fetch_git = Git::with_envs(&dir, env);
        let git = fetch_git.with_env("GIT_NO_LAZY_FETCH", "1");
        Ok(Remote { url: url.to_string(), git, fetch_git: Box::new(fetch_git), dir, created, _lock: lock })
    }

    /// The remote's refs: (name, commit). Annotated tags as the commits they point to.
    fn refs(&self) -> Result<Vec<(String, String)>> {
        let out = self.git.run(&["ls-remote", "--", &self.url])?;
        let mut refs: Vec<(String, String)> = vec![];
        for line in out.lines() {
            let Some((id, name)) = line.split_once('\t') else { continue };
            match name.strip_suffix("^{}") {
                Some(tag) => match refs.iter_mut().find(|(n, _)| n == tag) {
                    Some(r) => r.1 = id.to_string(),
                    None => refs.push((tag.to_string(), id.to_string())),
                },
                None => refs.push((name.to_string(), id.to_string())),
            }
        }
        Ok(refs)
    }

    fn has_commit(&self, id: &str) -> bool {
        self.git.rev(id).is_some()
    }

    fn fetch(&self, refspecs: &[String]) -> Result<()> {
        let mut args: Vec<String> = [
            "fetch",
            "--quiet",
            "--filter=blob:none",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-gc",
            "origin",
        ]
        .map(String::from)
        .to_vec();
        args.extend_from_slice(refspecs);
        self.fetch_git.run_owned(&args).map(|_| ())
    }

    /// Resolve `rev` (default `main`, else the remote's `HEAD`) on the remote and make sure its commit and trees
    /// are in the cache: a ref name (`main`, a branch, `marks/prod`, `refs/...`, a tag) or a commit id.
    pub fn resolve(&self, rev: Option<&str>) -> Result<Resolved> {
        let given = rev.unwrap_or("main").to_string();
        if is_hex(&given) && given.len() == 40 && self.has_commit(&given) {
            return Ok(Resolved { rev: given.clone(), ref_name: None, commit: given });
        }
        let refs = self.refs()?;
        let find = |name: &str| refs.iter().find(|(n, _)| n == name).cloned();
        let candidates: Vec<String> = if given == "HEAD" {
            vec!["HEAD".into()]
        } else if given.starts_with("refs/") {
            vec![given.clone()]
        } else {
            vec![format!("refs/heads/{given}"), format!("refs/{given}"), format!("refs/tags/{given}")]
        };
        let mut found = candidates.iter().find_map(|c| find(c));
        if found.is_none() && rev.is_none() {
            found = find("HEAD"); // no `main` there: whatever the remote's HEAD is
        }
        if let Some((name, id)) = found {
            if !self.has_commit(&id) {
                self.fetch(&[format!("+{name}:{CACHE_REFS}{name}")])?;
            }
            // the ref moved between `ls-remote` and the fetch: read what was fetched
            let commit = if self.has_commit(&id) {
                id
            } else {
                self.git.rev(&format!("{CACHE_REFS}{name}")).ok_or_else(|| unknown_ref(&given))?
            };
            return Ok(Resolved { rev: given, ref_name: Some(name), commit });
        }
        if is_hex(&given) && given.len() >= 4 {
            if let Some(c) = self.git.rev(&given) {
                return Ok(Resolved { rev: given, ref_name: None, commit: c });
            }
            if given.len() == 40 {
                // servers that do not serve commits by id answer with a plain error: then look through the refs
                match self.fetch(&[format!("+{given}:{CACHE_REFS}commits/{given}")]) {
                    Err(e) if e.code() == NETWORK => return Err(e),
                    _ => {}
                }
            }
            if !self.has_commit(&given) {
                self.fetch(&[
                    format!("+refs/heads/*:{CACHE_REFS}refs/heads/*"),
                    format!("+refs/marks/*:{CACHE_REFS}refs/marks/*"),
                    format!("+refs/tags/*:{CACHE_REFS}refs/tags/*"),
                ])?;
            }
            if let Some(c) = self.git.rev(&given) {
                return Ok(Resolved { rev: given, ref_name: None, commit: c });
            }
        }
        Err(unknown_ref(&given))
    }

    /// Fetch the blobs among `ids` that the cache does not have, in one request.
    fn ensure_blobs(&self, ids: &[&str]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
        let out = self.git.output(&["cat-file", "--batch-check=%(objectname)"], Some(input.as_bytes()))?;
        let missing: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.strip_suffix(" missing"))
            .map(String::from)
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        self.fetch(&missing)
    }
}

impl Source<'_> {
    fn git(&self) -> &Git {
        match self {
            Source::Repo(r) => &r.git,
            Source::Remote(r) => &r.git,
        }
    }

    /// The remote's URL; `None` for this repository.
    pub fn url(&self) -> Option<&str> {
        match self {
            Source::Repo(_) => None,
            Source::Remote(r) => Some(&r.url),
        }
    }

    /// Resolve `rev` (default `main`). In this repository: `main` as spruce sees it, a task branch by name (the
    /// local one, else the published one), a mark (`marks/prod`), or anything git resolves to a commit.
    pub fn resolve(&self, rev: Option<&str>) -> Result<Resolved> {
        let repo = match self {
            Source::Remote(r) => return r.resolve(rev),
            Source::Repo(r) => r,
        };
        let given = rev.unwrap_or(&repo.main).to_string();
        let mut candidates = vec![];
        if given == repo.main {
            candidates.push(repo.main_ref());
        }
        if !given.starts_with("refs/") && given != "HEAD" {
            candidates.push(format!("refs/heads/{given}"));
            candidates.push(repo.published_ref(&given));
            candidates.push(format!("refs/{given}"));
        }
        for c in candidates {
            if let Some(commit) = repo.git.rev(&c) {
                return Ok(Resolved { rev: given, ref_name: Some(c), commit });
            }
        }
        match repo.git.rev(&given) {
            Some(commit) => {
                let full = repo.git.run(&["rev-parse", "--verify", "-q", "--symbolic-full-name", &given]).ok();
                Ok(Resolved { rev: given, ref_name: full.filter(|f| f.starts_with("refs/")), commit })
            }
            None => Err(unknown_ref(&given)),
        }
    }

    /// The entry at `path` of `commit` (the root tree for an empty path).
    fn entry(&self, commit: &str, path: &str) -> Result<Option<Entry>> {
        if path.is_empty() {
            let tree = self.git().run(&["rev-parse", &format!("{commit}^{{tree}}")])?;
            return Ok(Some(Entry {
                mode: "040000".into(),
                kind: "tree".into(),
                id: tree,
                size: None,
                path: "".into(),
            }));
        }
        let out = self.git().run_bytes(&["ls-tree", "-z", "--full-tree", commit, "--", path], None)?;
        Ok(parse_tree(&out, "").into_iter().find(|e| e.path == path))
    }

    /// The entries of the directory `path` (empty: the root) at `rev`, with every file below it when `recursive`;
    /// a file's own entry when `path` is a file. Blob sizes need the blobs: a remote fetches the missing ones.
    pub fn ls(&self, rev: Option<&str>, path: &str, recursive: bool) -> Result<(Resolved, Vec<Entry>)> {
        let at = self.resolve(rev)?;
        let path = clean_path(path);
        let Some(top) = self.entry(&at.commit, &path)? else { return Err(unknown_path(&path, &at)) };
        let mut entries = if top.kind == "tree" {
            let mut args = vec!["ls-tree", "-z"];
            if recursive {
                args.push("-r");
            }
            args.push(&top.id);
            let out = self.git().run_bytes(&args, None)?;
            let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
            parse_tree(&out, &prefix)
        } else {
            vec![top]
        };
        let blobs: Vec<&str> = entries.iter().filter(|e| e.kind == "blob").map(|e| e.id.as_str()).collect();
        if let Source::Remote(r) = self {
            r.ensure_blobs(&blobs)?;
        }
        let sizes = self.sizes(&blobs)?;
        let mut sizes = sizes.into_iter();
        for e in entries.iter_mut().filter(|e| e.kind == "blob") {
            e.size = sizes.next().flatten();
        }
        Ok((at, entries))
    }

    fn sizes(&self, ids: &[&str]) -> Result<Vec<Option<u64>>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
        let out = self.git().output(&["cat-file", "--batch-check=%(objectsize)"], Some(input.as_bytes()))?;
        Ok(String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim().parse().ok()).collect())
    }

    /// The bytes of the file at `path` of `rev`.
    pub fn cat(&self, rev: Option<&str>, path: &str) -> Result<File> {
        let at = self.resolve(rev)?;
        let path = clean_path(path);
        let Some(e) = self.entry(&at.commit, &path)? else { return Err(unknown_path(&path, &at)) };
        match e.kind.as_str() {
            "blob" => {}
            "tree" => {
                let shown = if path.is_empty() { "/".to_string() } else { path.clone() };
                return Err(Error::new(USAGE, "is_directory", format!("{shown} is a directory at {}", at.rev))
                    .next(ls_hint(self.url(), &at.rev, &path)));
            }
            _ => return Err(Error::new(USAGE, "is_submodule", format!("{path} is a submodule at {}", at.rev))),
        }
        if let Source::Remote(r) = self {
            r.ensure_blobs(&[&e.id])?;
        }
        let data = self.git().run_bytes(&["cat-file", "blob", &e.id], None)?;
        Ok(File { at, path, mode: e.mode, id: e.id, data })
    }
}

/// `spruce ls`: the entries, for people one per line (`mode type size path`, directories with a trailing `/`).
pub fn ls_cmd(src: &Source, rev: Option<&str>, path: &str, recursive: bool) -> Result<Out> {
    let (at, entries) = src.ls(rev, path, recursive)?;
    let mut human = String::new();
    for e in &entries {
        let size = e.size.map(|s| s.to_string()).unwrap_or_else(|| "-".into());
        let slash = if e.kind == "tree" { "/" } else { "" };
        human.push_str(&format!("{} {:<6} {size:>9}  {}{slash}\n", e.mode, e.kind, e.path));
    }
    if entries.is_empty() {
        human.push_str("(empty)\n");
    }
    let data = json!({
        "remote": src.url(),
        "rev": at.rev,
        "ref": at.ref_name,
        "commit": at.commit,
        "path": clean_path(path),
        "recursive": recursive,
        "entries": entries,
    });
    Ok(Out::new(human.trim_end().to_string(), data))
}

/// `spruce cat --json`: the file as text (`encoding: "utf-8"`) or, when binary, as base64 (`encoding: "base64"`).
pub fn cat_cmd(src: &Source, rev: Option<&str>, path: &str) -> Result<Out> {
    let f = src.cat(rev, path)?;
    Ok(Out::new(String::from_utf8_lossy(&f.data).to_string(), file_json(src.url(), &f)))
}

pub fn file_json(url: Option<&str>, f: &File) -> Value {
    let binary = f.is_binary();
    let (encoding, content) =
        if binary { ("base64", base64(&f.data)) } else { ("utf-8", String::from_utf8_lossy(&f.data).to_string()) };
    json!({
        "remote": url,
        "rev": f.at.rev,
        "ref": f.at.ref_name,
        "commit": f.at.commit,
        "path": f.path,
        "mode": f.mode,
        "id": f.id,
        "size": f.data.len(),
        "binary": binary,
        "encoding": encoding,
        "content": content,
    })
}

/// `REV:PATH` → (REV, PATH); without a colon the whole argument is a path (at `main`). Ref names never contain `:`.
pub fn split_spec(spec: &str) -> (Option<&str>, &str) {
    match spec.split_once(':') {
        Some((rev, path)) if !rev.is_empty() => (Some(rev), path),
        Some((_, path)) => (None, path),
        None => (None, spec),
    }
}

fn ls_hint(url: Option<&str>, rev: &str, path: &str) -> String {
    let remote = url.map(|u| format!(" --remote {u}")).unwrap_or_default();
    format!("spruce ls{remote} {rev} {path}").trim_end().to_string()
}

fn unknown_ref(rev: &str) -> Error {
    Error::not_found("ref", format!("no branch, mark, tag or commit '{rev}'"))
}

fn unknown_path(path: &str, at: &Resolved) -> Error {
    Error::not_found("path", format!("no '{path}' at {} ({})", at.rev, crate::util::short(&at.commit)))
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `./a/b/` → `a/b`; `/` and `.` → the root.
fn clean_path(p: &str) -> String {
    p.split('/').filter(|c| !c.is_empty() && *c != ".").collect::<Vec<_>>().join("/")
}

/// `git ls-tree -z` output, paths prefixed with `prefix`.
fn parse_tree(out: &[u8], prefix: &str) -> Vec<Entry> {
    out.split(|&b| b == 0)
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let r = String::from_utf8_lossy(r);
            let (meta, name) = r.split_once('\t')?;
            let mut f = meta.split(' ');
            let (mode, kind, id) = (f.next()?, f.next()?, f.next()?);
            Some(Entry {
                mode: mode.into(),
                kind: kind.into(),
                id: id.into(),
                size: None,
                path: format!("{prefix}{name}"),
            })
        })
        .collect()
}

/// Make the bare partial clone in a temporary directory next to `dir`, then rename it into place.
fn setup(dir: &Path, url: &str, env: &[(String, String)]) -> Result<()> {
    let parent = dir.parent().unwrap_or(Path::new("."));
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = parent.join(format!(".{name}.tmp-{}-{}", std::process::id(), crate::util::rand_hex(8)));
    let made = (|| -> Result<()> {
        let git = Git::with_envs(parent, env.to_vec());
        git.run(&["init", "--bare", "--quiet", &tmp.display().to_string()])?;
        let git = Git::with_envs(&tmp, [env, &[("GIT_DIR".to_string(), tmp.display().to_string())]].concat());
        for (k, v) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.url", url),
            ("remote.origin.promisor", "true"),
            ("remote.origin.partialclonefilter", "blob:none"),
        ] {
            git.run(&["config", k, v])?;
        }
        std::fs::rename(&tmp, dir)?;
        Ok(())
    })();
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    made
}

/// A lock file, removed when dropped.
struct Lock(PathBuf);

impl Lock {
    fn take(path: &Path) -> Result<Lock> {
        let start = Instant::now();
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Lock(path.to_path_buf()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > LOCK_STALE);
                    if stale {
                        let _ = std::fs::remove_file(path);
                        continue;
                    }
                    if start.elapsed() > LOCK_WAIT {
                        return Err(Error::of(
                            ErrorKind::Locked,
                            "cache_locked",
                            format!("another spruce holds {}; retry, or remove it if none runs", path.display()),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        for (i, o) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE=")]
        {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn specs_and_paths() {
        assert_eq!(split_spec("main:src/a.rs"), (Some("main"), "src/a.rs"));
        assert_eq!(split_spec("marks/prod:a"), (Some("marks/prod"), "a"));
        assert_eq!(split_spec("a.txt"), (None, "a.txt"));
        assert_eq!(split_spec(":a.txt"), (None, "a.txt"));
        assert_eq!(clean_path("./a//b/"), "a/b");
        assert_eq!(clean_path("/"), "");
        assert_eq!(normalize_url("git@github.com:o/r.git", Path::new("/")), "git@github.com:o/r.git");
        assert_eq!(normalize_url("https://h/r/", Path::new("/")), "https://h/r");
    }
}
