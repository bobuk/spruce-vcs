//! What `git rev-parse` and `git config -l` say about a repository, read from its files: where the worktree, the
//! git dir and the common git dir are, the object format, and the config git would see. `Repo::open`, `has_remote`
//! and the merge driver ask here first and start git only when the files cannot tell for sure.
//!
//! The files answer only in the plain case: `path` holds `.git` (a directory, or a file naming the git dir of a
//! linked worktree), the repository is not bare and has no `core.worktree`, every directory is owned by the user
//! running this (git's ownership check), and nothing in the environment moves the repository or adds config
//! (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_COMMON_DIR`, `GIT_CONFIG`, `GIT_CONFIG_PARAMETERS`). The config is read from
//! the system file (`$GIT_CONFIG_SYSTEM`, else the one git was built with: asked once per process with
//! `git var GIT_CONFIG_SYSTEM`, unless `GIT_CONFIG_NOSYSTEM`), the global ones (`$GIT_CONFIG_GLOBAL`, else
//! `$XDG_CONFIG_HOME/git/config` or `~/.config/git/config`, then `~/.gitconfig`), the repository's `config`, its
//! `config.worktree` (with `extensions.worktreeConfig`) and `GIT_CONFIG_COUNT`/`KEY_n`/`VALUE_n`, in git's order,
//! by git's syntax rules. A file with an `include` or `includeIf` section, a file that cannot be read or parsed, or
//! an extension git may not know leaves the answer to git.

use std::path::{Path, PathBuf};

/// Where a repository is, as `git rev-parse --path-format=absolute --show-toplevel --absolute-git-dir
/// --git-common-dir --show-object-format` prints it, and its config as `git config -l -z` lists it.
#[derive(Clone, Debug)]
pub struct Found {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    /// `sha1` or `sha256`.
    pub format: String,
    /// (key, value): section and key in lower case, a subsection as it is; a key with no value has `""`.
    pub config: Vec<(String, String)>,
}

/// The last value of `k` for git: from `envs` (the caller's extra variables), else from this process.
fn env_value(envs: &[(String, String)], k: &str) -> Option<String> {
    envs.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone()).or_else(|| std::env::var(k).ok())
}

/// Variables that move the repository or add config in ways this reader does not follow.
const MOVERS: [&str; 5] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_CONFIG", "GIT_CONFIG_PARAMETERS"];

/// The repository whose worktree root is `path`, read from the files; `None` when only git can tell (see the
/// module documentation).
pub fn open(path: &Path, envs: &[(String, String)]) -> Option<Found> {
    let (root, git_dir, common_dir, local) = locate(path, envs, &MOVERS)?;
    let config = config(&git_dir, &common_dir, envs)?;
    let get = |key: &str| config.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    // a bare repository or a worktree set in the config: git finds the root another way
    if get("core.bare").is_some_and(|v| truthy(v) != Some(false)) || get("core.worktree").is_some() {
        return None;
    }
    let version = local.iter().rev().find(|(k, _)| k == "core.repositoryformatversion").map(|(_, v)| v.trim());
    if !matches!(version, None | Some("0") | Some("1")) {
        return None;
    }
    // extensions this reader knows the meaning of for these answers; any other: git decides
    const KNOWN: [&str; 7] = [
        "objectformat",
        "worktreeconfig",
        "refstorage",
        "preciousobjects",
        "partialclone",
        "relativeworktrees",
        "noop",
    ];
    let mut format = "sha1".to_string();
    for (k, v) in &local {
        if let Some(ext) = k.strip_prefix("extensions.") {
            if !KNOWN.contains(&ext) {
                return None;
            }
            if ext == "objectformat" {
                format = v.to_ascii_lowercase();
            }
        }
    }
    if format != "sha1" && format != "sha256" {
        return None;
    }
    Some(Found { root, git_dir, common_dir, format, config })
}

/// The worktree root and the common git dir of the repository whose worktree root is `path`, as
/// `git rev-parse --show-toplevel --git-common-dir` prints them, from the files and the repository's own config
/// alone (no process: what a merge driver needs to find `.spruce/config.toml`); `None` when only git can tell (a bare
/// repository among them).
pub fn worktree_dirs(path: &Path, envs: &[(String, String)]) -> Option<(PathBuf, PathBuf)> {
    // config from the command line (git passes `-c` on to the drivers it runs) matters here only when it sets
    // where the worktree is
    let places = |v: &str| {
        let v = v.to_ascii_lowercase();
        v.contains("core.bare") || v.contains("core.worktree")
    };
    let extra = std::env::vars()
        .chain(envs.iter().cloned())
        .filter(|(k, _)| k == "GIT_CONFIG_PARAMETERS" || k.starts_with("GIT_CONFIG_KEY_") || k == "GIT_CONFIG");
    if extra.into_iter().any(|(k, v)| k == "GIT_CONFIG" || places(&v)) {
        return None;
    }
    let (root, git_dir, common_dir, mut local) = locate(path, envs, &["GIT_WORK_TREE", "GIT_COMMON_DIR"])?;
    // git names a linked worktree's git dir in `GIT_DIR` for the drivers it runs there: the same answer
    if let Some(d) = env_value(envs, "GIT_DIR")
        && Path::new(&d).canonicalize().ok()? != git_dir
    {
        return None;
    }
    let worktree = local
        .iter()
        .rev()
        .find(|(k, _)| k == "extensions.worktreeconfig")
        .is_some_and(|(_, v)| truthy(v) == Some(true));
    if worktree {
        local.extend(parse_file(&git_dir.join("config.worktree"))?.unwrap_or_default());
    }
    let get = |key: &str| local.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    if get("core.bare").is_some_and(|v| truthy(v) != Some(false)) || get("core.worktree").is_some() {
        return None;
    }
    Some((root, common_dir))
}

/// (worktree root, git dir, common git dir, the repository's own config).
type Located = (PathBuf, PathBuf, PathBuf, Vec<(String, String)>);

/// [`Located`] when `path` is a worktree root the files explain.
fn locate(path: &Path, envs: &[(String, String)], movers: &[&str]) -> Option<Located> {
    if movers.iter().any(|k| env_value(envs, k).is_some()) {
        return None;
    }
    let root = path.canonicalize().ok()?;
    let dot = root.join(".git");
    let meta = std::fs::symlink_metadata(&dot).ok()?;
    let git_dir = if meta.is_dir() {
        dot.clone()
    } else if meta.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let p = text.strip_prefix("gitdir:")?.trim_end_matches(['\n', '\r']).trim_start();
        if p.is_empty() || text.lines().count() > 1 {
            return None;
        }
        let p = PathBuf::from(p);
        if p.is_absolute() { p } else { root.join(p) }
    } else {
        return None;
    };
    let git_dir = git_dir.canonicalize().ok()?;
    let common_dir = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(t) => {
            let c = PathBuf::from(t.trim_end_matches(['\n', '\r']));
            if c.is_absolute() { c } else { git_dir.join(c) }.canonicalize().ok()?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(_) => return None,
    };
    // git's test for a git directory: HEAD, objects and refs
    if !git_dir.join("HEAD").is_file() || !common_dir.join("objects").is_dir() || !common_dir.join("refs").is_dir() {
        return None;
    }
    if !owned(&root) || !owned(&git_dir) || !owned(&common_dir) || !owned(&dot) {
        return None;
    }
    let local = parse_file(&common_dir.join("config"))?.unwrap_or_default();
    Some((root, git_dir, common_dir, local))
}

/// Owned by the user running this (git refuses other users' repositories unless `safe.directory` says so: then git
/// decides).
#[cfg(unix)]
fn owned(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid has no preconditions and cannot fail
    let me = unsafe { geteuid() };
    std::fs::symlink_metadata(p).is_ok_and(|m| m.uid() == me)
}

#[cfg(not(unix))]
fn owned(_: &Path) -> bool {
    false
}

/// The config `git config -l -z` would list for this repository, in order; `None` when only git can tell.
pub fn config(git_dir: &Path, common_dir: &Path, envs: &[(String, String)]) -> Option<Vec<(String, String)>> {
    if MOVERS.iter().any(|k| env_value(envs, k).is_some()) {
        return None;
    }
    let mut files: Vec<PathBuf> = vec![];
    let nosystem = env_value(envs, "GIT_CONFIG_NOSYSTEM").is_some_and(|v| truthy(&v) == Some(true));
    if !nosystem {
        match env_value(envs, "GIT_CONFIG_SYSTEM") {
            Some(p) => files.push(PathBuf::from(p)),
            None => files.push(system_config()?),
        }
    }
    match env_value(envs, "GIT_CONFIG_GLOBAL") {
        Some(p) => files.push(PathBuf::from(p)),
        None => {
            let home = env_value(envs, "HOME").filter(|h| !h.is_empty());
            match env_value(envs, "XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
                Some(x) => files.push(Path::new(&x).join("git/config")),
                None => files.extend(home.as_ref().map(|h| Path::new(h).join(".config/git/config"))),
            }
            files.extend(home.map(|h| Path::new(&h).join(".gitconfig")));
        }
    }
    let mut out = vec![];
    for f in &files {
        out.extend(parse_file(f)?.unwrap_or_default());
    }
    let local = parse_file(&common_dir.join("config"))?.unwrap_or_default();
    let worktree = local
        .iter()
        .rev()
        .find(|(k, _)| k == "extensions.worktreeconfig")
        .is_some_and(|(_, v)| truthy(v) == Some(true));
    out.extend(local);
    if worktree {
        out.extend(parse_file(&git_dir.join("config.worktree"))?.unwrap_or_default());
    }
    if let Some(n) = env_value(envs, "GIT_CONFIG_COUNT") {
        let n: usize = n.trim().parse().ok()?;
        for i in 0..n {
            let k = env_value(envs, &format!("GIT_CONFIG_KEY_{i}"))?;
            let v = env_value(envs, &format!("GIT_CONFIG_VALUE_{i}"))?;
            out.push((canonical_key(&k)?, v));
        }
    }
    Some(out)
}

/// The system config file git was built with, asked once per process (`git var GIT_CONFIG_SYSTEM`, git 2.42 and
/// later); `None` when git cannot say.
fn system_config() -> Option<PathBuf> {
    static SYSTEM: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    SYSTEM
        .get_or_init(|| {
            let out = std::process::Command::new(crate::git::program())
                .args(["var", "GIT_CONFIG_SYSTEM"])
                .env_remove("GIT_CONFIG_SYSTEM")
                .env_remove("GIT_CONFIG_NOSYSTEM")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())?;
            let text = String::from_utf8(out.stdout).ok()?;
            let line = text.lines().next()?.trim();
            (!line.is_empty()).then(|| PathBuf::from(line))
        })
        .clone()
}

/// A key as git writes it: section and key in lower case, the subsection as it is. `None`: not a valid key.
fn canonical_key(k: &str) -> Option<String> {
    let first = k.find('.')?;
    let last = k.rfind('.')?;
    let (section, key) = (&k[..first], &k[last + 1..]);
    let keychar = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if section.is_empty() || !section.chars().all(keychar) || key.is_empty() || !key.chars().all(keychar) {
        return None;
    }
    if !key.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let sub = &k[first..last + 1]; // ".sub." or "."
    Some(format!("{}{sub}{}", section.to_ascii_lowercase(), key.to_ascii_lowercase()))
}

/// git's boolean: `Some(true)` / `Some(false)`, `None` when it is no boolean.
fn truthy(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "" | "true" | "yes" | "on" => Some(true),
        "false" | "no" | "off" => Some(false),
        n => n.parse::<i64>().ok().map(|n| n != 0),
    }
}

/// The entries of one config file: `Some(None)` when there is no such file, `None` when git must read it (it cannot
/// be read, it does not parse, or it includes other files).
fn parse_file(path: &Path) -> Option<Option<Vec<(String, String)>>> {
    match std::fs::read(path) {
        Ok(b) => parse(&b).map(Some),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Some(None),
        Err(_) => None,
    }
}

/// git's config syntax (`config.c`): sections `[name]`, `[name "sub"]` and `[name.sub]`, keys with a value after
/// `=` or none, values with quotes, escapes, comments and line continuations. `None` on anything git would reject,
/// and on an include.
pub(crate) fn parse(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut r = Reader { b: bytes, i: 0 };
    let mut out = vec![];
    let mut section: Option<String> = None;
    let mut comment = false;
    while let Some(c) = r.next() {
        if c == b'\n' {
            comment = false;
            continue;
        }
        if comment || c.is_ascii_whitespace() {
            continue;
        }
        if c == b'#' || c == b';' {
            comment = true;
            continue;
        }
        if c == b'[' {
            let s = r.section()?;
            if s == "include" || s.starts_with("include.") || s == "includeif" || s.starts_with("includeif.") {
                return None;
            }
            section = Some(s);
            continue;
        }
        if !c.is_ascii_alphabetic() {
            return None;
        }
        let s = section.as_ref()?;
        let mut key = String::new();
        key.push(c.to_ascii_lowercase() as char);
        let mut c = r.next();
        while let Some(k) = c.filter(|k| k.is_ascii_alphanumeric() || *k == b'-') {
            key.push(k.to_ascii_lowercase() as char);
            c = r.next();
        }
        while matches!(c, Some(b' ') | Some(b'\t')) {
            c = r.next();
        }
        let value = match c {
            None | Some(b'\n') => String::new(),
            Some(b'=') => r.value()?,
            Some(_) => return None,
        };
        out.push((format!("{s}.{key}"), value));
    }
    Some(out)
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    /// The next byte, `\r\n` read as `\n`; `None` at the end.
    fn next(&mut self) -> Option<u8> {
        let c = *self.b.get(self.i)?;
        self.i += 1;
        if c == b'\r' && self.b.get(self.i) == Some(&b'\n') {
            self.i += 1;
            return Some(b'\n');
        }
        Some(c)
    }

    /// A section header after `[`: its name in lower case, with `.sub` (as written, for `"sub"`).
    fn section(&mut self) -> Option<String> {
        let mut name = String::new();
        loop {
            let c = self.next()?;
            if c == b']' {
                return (!name.is_empty()).then_some(name);
            }
            if c.is_ascii_whitespace() {
                break;
            }
            if !(c.is_ascii_alphanumeric() || c == b'-' || c == b'.') {
                return None;
            }
            name.push(c.to_ascii_lowercase() as char);
        }
        // `[name "sub"]`
        let mut c = self.next()?;
        while c.is_ascii_whitespace() {
            if c == b'\n' {
                return None;
            }
            c = self.next()?;
        }
        if c != b'"' {
            return None;
        }
        let mut sub = vec![];
        loop {
            let c = self.next()?;
            match c {
                b'\n' => return None,
                b'"' => break,
                b'\\' => {
                    let e = self.next()?;
                    if e == b'\n' {
                        return None;
                    }
                    sub.push(e);
                }
                _ => sub.push(c),
            }
        }
        if self.next()? != b']' {
            return None;
        }
        Some(format!("{name}.{}", String::from_utf8(sub).ok()?))
    }

    /// A value after `=`, up to the end of its line.
    fn value(&mut self) -> Option<String> {
        let mut v: Vec<u8> = vec![];
        let (mut quote, mut comment, mut space) = (false, false, 0usize);
        loop {
            let c = match self.next() {
                Some(c) => c,
                None if quote => return None,
                None => break,
            };
            if c == b'\n' {
                if quote {
                    return None;
                }
                break;
            }
            if comment {
                continue;
            }
            if c.is_ascii_whitespace() && !quote {
                if !v.is_empty() {
                    space += 1;
                }
                continue;
            }
            if !quote && (c == b';' || c == b'#') {
                comment = true;
                continue;
            }
            v.extend(std::iter::repeat_n(b' ', space));
            space = 0;
            if c == b'\\' {
                match self.next()? {
                    b'\n' => continue,
                    b't' => v.push(b'\t'),
                    b'b' => v.push(8),
                    b'n' => v.push(b'\n'),
                    e @ (b'\\' | b'"') => v.push(e),
                    _ => return None,
                }
                continue;
            }
            if c == b'"' {
                quote = !quote;
                continue;
            }
            v.push(c);
        }
        String::from_utf8(v).ok()
    }
}

/// `git remote get-url <name>` succeeds: the config has a key of `remote.<name>`, or a `remotes/<name>` or
/// `branches/<name>` file names it. `None` when only git can tell.
pub fn remote_configured(git_dir: &Path, common_dir: &Path, envs: &[(String, String)], name: &str) -> Option<bool> {
    if name.is_empty() || name.contains(['/', '\\', '\n']) || name.starts_with('.') {
        return None;
    }
    let config = config(git_dir, common_dir, envs)?;
    let prefix = format!("remote.{name}.");
    if config.iter().any(|(k, _)| k.starts_with(&prefix) && !k[prefix.len()..].contains('.')) {
        return Some(true);
    }
    for legacy in ["remotes", "branches"] {
        match std::fs::symlink_metadata(common_dir.join(legacy).join(name)) {
            Ok(_) => return None,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {}
            Err(_) => return None,
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_syntax_is_read_as_git_reads_it() {
        let text = b"\xef\xbb\xbf# comment\n[core]\n\tbare = false\n\tfilemode\n[Remote \"Or\\\"ig\"] URL = a b  ; c\n\
            [sec.Sub]\n k = \"x  y\" z\\\n w\n[a] b = \"q;#\" # tail\r\n[s] k=v\\tt\\n\\\\\n";
        let got = parse(text).unwrap();
        let want: Vec<(String, String)> = [
            ("core.bare", "false"),
            ("core.filemode", ""),
            ("remote.Or\"ig.url", "a b"),
            ("sec.sub.k", "x  y z w"),
            ("a.b", "q;#"),
            ("s.k", "v\tt\n\\"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(got, want);
        assert!(parse(b"[include]\npath = x\n").is_none());
        assert!(parse(b"[includeIf \"gitdir:/x\"]\npath = x\n").is_none());
        assert!(parse(b"[a]\nb = \"open\n").is_none());
        assert!(parse(b"[a]\nb = \\q\n").is_none());
        assert!(parse(b"k = v\n").is_none());
        assert_eq!(canonical_key("User.Name").as_deref(), Some("user.name"));
        assert_eq!(canonical_key("Remote.Or.Ig.URL").as_deref(), Some("remote.Or.Ig.url"));
        assert!(canonical_key("nodot").is_none());
    }
}
