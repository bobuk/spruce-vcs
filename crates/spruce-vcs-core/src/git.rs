use crate::error::{Error, ErrorKind, GENERAL, NETWORK, Result};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// Thin wrapper around the `git` binary.
#[derive(Clone, Debug)]
pub struct Git {
    pub dir: PathBuf,
    envs: Vec<(String, String)>,
}

impl Git {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Git { dir: dir.into(), envs: vec![] }
    }

    pub fn with_envs(dir: impl Into<PathBuf>, envs: Vec<(String, String)>) -> Self {
        Git { dir: dir.into(), envs }
    }

    pub fn envs(&self) -> &[(String, String)] {
        &self.envs
    }

    /// The same environment in another directory.
    pub fn at(&self, dir: impl Into<PathBuf>) -> Git {
        Git { dir: dir.into(), envs: self.envs.clone() }
    }

    pub fn with_env(&self, k: &str, v: &str) -> Git {
        let mut g = self.clone();
        g.envs.push((k.into(), v.into()));
        g
    }

    pub fn output(&self, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
        let mut c = Command::new(program());
        c.current_dir(&self.dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        for (k, v) in &self.envs {
            c.env(k, v);
        }
        let mut child = c.spawn().map_err(|e| Error::new(GENERAL, "git_missing", format!("cannot run git: {e}")))?;
        let writer = input.map(|data| {
            let mut stdin = child.stdin.take().expect("stdin piped");
            let data = data.to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&data);
            })
        });
        let out = child.wait_with_output()?;
        if let Some(w) = writer {
            let _ = w.join();
        }
        Ok(out)
    }

    pub fn run(&self, args: &[&str]) -> Result<String> {
        self.run_input(args, None)
    }

    pub fn run_input(&self, args: &[&str], input: Option<&[u8]>) -> Result<String> {
        let out = self.output(args, input)?;
        if !out.status.success() {
            return Err(classify(args, &out));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
    }

    /// Like `run_input`, the raw bytes of stdout (binary-safe, nothing trimmed).
    pub fn run_bytes(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        let out = self.output(args, input)?;
        if !out.status.success() {
            return Err(classify(args, &out));
        }
        Ok(out.stdout)
    }

    pub fn run_owned(&self, args: &[String]) -> Result<String> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&a)
    }

    pub fn ok(&self, args: &[&str]) -> bool {
        self.output(args, None).map(|o| o.status.success()).unwrap_or(false)
    }

    /// Resolve a revision to a commit id.
    pub fn rev(&self, r: &str) -> Option<String> {
        self.run(&["rev-parse", "--verify", "-q", &format!("{r}^{{commit}}")]).ok().filter(|s| !s.is_empty())
    }

    pub fn is_ancestor(&self, a: &str, b: &str) -> bool {
        self.ok(&["merge-base", "--is-ancestor", a, b])
    }

    pub fn hash_blob(&self, data: &[u8]) -> Result<String> {
        self.run_input(&["hash-object", "-w", "--stdin"], Some(data))
    }

    /// Build a flat tree of regular files: (name, blob id).
    pub fn mktree(&self, entries: &[(String, String)]) -> Result<String> {
        let mut s = String::new();
        for (name, sha) in entries {
            s.push_str(&format!("100644 blob {sha}\t{name}\n"));
        }
        self.run_input(&["mktree"], Some(s.as_bytes()))
    }

    pub fn commit_tree(&self, tree: &str, parents: &[String], msg: &str) -> Result<String> {
        let mut args = vec!["commit-tree".to_string(), tree.to_string()];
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
        self.run_input(&a, Some(msg.as_bytes()))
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
        let bytes = out.stdout;
        let mut res = vec![];
        let mut i = 0;
        while i < bytes.len() {
            let Some(p) = bytes[i..].iter().position(|&b| b == b'\n') else { break };
            let header = String::from_utf8_lossy(&bytes[i..i + p]).to_string();
            i += p + 1;
            if header.ends_with(" missing") || header.ends_with(" ambiguous") {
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
        Ok(res)
    }

    pub fn read_many(&self, specs: &[String]) -> Result<Vec<Option<Vec<u8>>>> {
        if specs.is_empty() {
            return Ok(vec![]);
        }
        let input: String = specs.iter().map(|s| format!("{s}\n")).collect();
        let out = self.output(&["cat-file", "--batch"], Some(input.as_bytes()))?;
        let bytes = out.stdout;
        let mut res = vec![];
        let mut i = 0;
        while i < bytes.len() {
            let Some(p) = bytes[i..].iter().position(|&b| b == b'\n') else { break };
            let header = String::from_utf8_lossy(&bytes[i..i + p]).to_string();
            i += p + 1;
            if header.ends_with(" missing") || header.ends_with(" ambiguous") {
                res.push(None);
                continue;
            }
            let size: usize = header.rsplit(' ').next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let end = (i + size).min(bytes.len());
            res.push(Some(bytes[i..end].to_vec()));
            i = end + 1;
        }
        Ok(res)
    }
}

/// An object's id and its contents.
pub type IdBytes = (String, Vec<u8>);

/// The git binary to run: the real one in `git --exec-path` when there is one. On macOS `/usr/bin/git` is an
/// `xcrun` shim that costs ~10 ms per call, and spruce makes many calls. Found once per process.
pub fn program() -> &'static std::ffi::OsStr {
    static PROGRAM: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();
    PROGRAM.get_or_init(|| {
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
    Error::of(
        ErrorKind::Git { status: out.status.code().unwrap_or(-1), stderr },
        "git",
        format!("git {}: {}", args.join(" "), msg),
    )
}

/// Writes loose objects straight into the object store (SHA-1 repositories): the journal's hot path makes several
/// objects per step, and a git process per object costs more than the step itself.
#[derive(Clone, Debug)]
pub struct Odb {
    dir: PathBuf,
}

impl Odb {
    pub fn new(objects_dir: PathBuf) -> Odb {
        Odb { dir: objects_dir }
    }

    pub fn write(&self, kind: &str, data: &[u8]) -> Result<String> {
        let mut raw = format!("{kind} {}\0", data.len()).into_bytes();
        raw.extend_from_slice(data);
        let id = sha1_smol::Sha1::from(&raw).digest().to_string();
        let dir = self.dir.join(&id[..2]);
        let path = dir.join(&id[2..]);
        if path.exists() {
            return Ok(id);
        }
        std::fs::create_dir_all(&dir)?;
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!("tmp_obj_spruce_{}_{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&tmp, miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o444));
        }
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
            data.extend_from_slice(&hex20(id)?);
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
                    let packed = self.packed_refs()?;
                    let line =
                        packed.lines().find(|l| !l.starts_with(['#', '^']) && l.get(41..) == Some(name.as_str()));
                    return match line {
                        Some(l) => is_sha1(&l[..40]).then(|| Some(l[..40].to_string())),
                        None => Some(None),
                    };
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

    /// A loose object's content, if it is of `kind`.
    pub(crate) fn object(&self, id: &str, kind: &str) -> Option<Vec<u8>> {
        if !is_sha1(id) {
            return None;
        }
        let raw = std::fs::read(self.common_dir.join("objects").join(&id[..2]).join(&id[2..])).ok()?;
        let data = miniz_oxide::inflate::decompress_to_vec_zlib(&raw).ok()?;
        let nul = data.iter().position(|&b| b == 0)?;
        let header = std::str::from_utf8(&data[..nul]).ok()?;
        let (k, size) = header.split_once(' ')?;
        let body = &data[nul + 1..];
        (k == kind && size.parse::<usize>().ok()? == body.len()).then(|| body.to_vec())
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

fn is_sha1(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
