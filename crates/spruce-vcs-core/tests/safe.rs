//! Safe mode through the library: what is refused leaves the object store, the refs, the index and the remote as they
//! were, and says nothing of what it found. Every repository is temporary, every credential is made up here (and put
//! together at run time: this file itself passes a check).

mod template;

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use serde_json::json;
use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::journal::{self, Rec};
use spruce_vcs_core::ops::autopull::{self, Pulled};
use spruce_vcs_core::ops::{branch, merge, revert, setup, work};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::review::{self, Verdict};
use spruce_vcs_core::safe::{self, Status};
use spruce_vcs_core::{
    Adopt, Error, Identity, JournalPush, Main, MergeError, MergeOpts, Merged, Options, Repo, Step, slot,
};
use spruce_vcs_core::{lockmerge, locks, marks, meta, stack};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use template::{Folder, Template};

/// `~` left out: a credential that is not written in this file as one.
fn s(text: &str) -> String {
    text.replace('~', "")
}

fn token() -> String {
    s("gh~p_Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4")
}

/// `text` with its `p` written as JSON, TOML and most languages may write it.
fn escaped(text: &str) -> String {
    text.replacen('p', "\\u0070", 1)
}

fn isolated() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into_iter()
    .chain([("PATH".to_string(), github::path_with_gh())])
    .collect()
}

fn opts() -> Options {
    // a literal a caller of an older version has: it must go on compiling
    Options {
        identity: Some(Identity { name: "Tester".into(), email: "tester@example.com".into(), signing_key: None }),
        git_env: isolated(),
        ..Options::default()
    }
}

fn try_git(dir: &Path, args: &[&str]) -> (bool, String) {
    // the git behind the one in PATH, which on a Mac takes five times as long to start
    let out = Command::new(spruce_vcs_core::git::program())
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Else")
        .env("GIT_AUTHOR_EMAIL", "else@example.com")
        .env("GIT_COMMITTER_NAME", "Else")
        .env("GIT_COMMITTER_EMAIL", "else@example.com")
        .output()
        .unwrap();
    let text = if out.status.success() { out.stdout } else { out.stderr };
    (out.status.success(), String::from_utf8_lossy(&text).trim_end().to_string())
}

fn git(dir: &Path, args: &[&str]) -> String {
    let (ok, text) = try_git(dir, args);
    assert!(ok, "git {args:?}: {text}");
    text
}

fn write(dir: &Path, path: &str, bytes: impl AsRef<[u8]>) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

/// Files with their times: the index goes on agreeing with them.
fn copy(from: &Path, to: &Path) {
    let ok = Command::new("cp").arg("-Rp").arg(from.join(".")).arg(to).status().unwrap().success();
    assert!(ok, "cp");
}

struct World {
    _tmp: Option<tempfile::TempDir>,
    /// Held while a test that copied it runs.
    _template: Option<Arc<Folder>>,
    tmp: PathBuf,
    dir: PathBuf,
    remote: PathBuf,
}

/// Everything a refused write must leave alone: every object (unreachable, loose and packed ones too), every ref, the
/// index, and the same of the remote.
#[derive(PartialEq, Debug)]
struct State(Vec<BTreeSet<String>>);

fn objects(dir: &Path) -> BTreeSet<String> {
    let all = git(dir, &["cat-file", "--batch-all-objects", "--unordered", "--batch-check"]);
    all.lines().map(String::from).collect()
}

impl World {
    /// A repository with a remote, on task `t1`.
    fn new() -> World {
        static TEMPLATE: Template = Template::new();
        let made = TEMPLATE.get(|tmp| {
            let (tmp, dir, remote) = (tmp.to_path_buf(), tmp.join("work"), tmp.join("remote.git"));
            write(&dir, "a.txt", "a\n");
            setup::init(dir.clone(), None, Some(remote.clone()), DEFAULT_CONFIG, opts()).unwrap();
            github::make_private(&dir);
            let w = World { _tmp: None, _template: None, tmp, dir, remote };
            branch::start(&w.off(), vec!["Do things".into()], Some("t1".into()), false, None).unwrap();
        });
        // a copy of one made once: each git process costs more than the files
        let copy = World::copy_of(&made.path);
        World { _template: Some(made), ..copy }
    }

    fn copy(&self) -> World {
        World::copy_of(&self.tmp)
    }

    fn copy_of(made: &Path) -> World {
        let t = tempfile::tempdir().unwrap();
        let tmp = t.path().canonicalize().unwrap();
        copy(made, &tmp);
        let (dir, remote) = (tmp.join("work"), tmp.join("remote.git"));
        let config = std::fs::read_to_string(dir.join(".git/config")).unwrap();
        let config = config.replace(made.to_str().unwrap(), tmp.to_str().unwrap());
        std::fs::write(dir.join(".git/config"), config).unwrap();
        World { _tmp: Some(t), _template: None, tmp, dir, remote }
    }

    /// Without safe mode, as someone who does not use it.
    fn off(&self) -> Repo {
        let r = Repo::open(&self.dir, opts()).unwrap();
        assert!(!r.is_safe());
        r
    }

    fn on(&self) -> Repo {
        let r = Repo::open(&self.dir, opts().safe()).unwrap();
        assert!(r.is_safe());
        r
    }

    fn with_journal(&self, push: JournalPush) -> Repo {
        Repo::open(&self.dir, Options { journal_push: Some(push), ..opts() }.safe()).unwrap()
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        write(&self.dir, path, bytes);
    }

    fn personal(&self, text: &str) {
        self.write(".git/spruce/config.toml", text);
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.dir, args)
    }

    fn state(&self) -> State {
        let refs = |d: &Path| -> BTreeSet<String> {
            let all = git(d, &["for-each-ref", "--format=%(refname) %(objectname)"]);
            // (tracking refs move with a fetch; what matters is what was made)
            let mine = |r: &&str| !r.starts_with("refs/remotes/") && !r.starts_with("refs/spruce/remote");
            all.lines().filter(mine).map(String::from).collect()
        };
        let head = std::fs::read_to_string(self.dir.join(".git/HEAD")).unwrap();
        let (dir, remote) = (&self.dir, &self.remote);
        std::thread::scope(|t| {
            let parts = [
                t.spawn(|| objects(dir)),
                t.spawn(|| refs(dir)),
                t.spawn(|| git(dir, &["ls-files", "-s"]).lines().map(String::from).collect()),
                t.spawn(|| objects(remote)),
                t.spawn(|| refs(remote)),
            ];
            State(parts.into_iter().map(|p| p.join().unwrap()).chain([BTreeSet::from([head])]).collect())
        })
    }

    /// `f` is refused as `slug`: nothing changed, here or on the remote, and nothing said gives `hidden` away.
    fn refused_as<T>(&self, slug: &str, hidden: &str, f: impl FnOnce() -> Result<T, Error>) -> Error {
        let before = self.state();
        let Err(e) = f() else { panic!("not refused") };
        assert_eq!(e.slug, slug, "{}", e.message);
        silent(&e, hidden);
        assert_eq!(self.state(), before, "{}", e.message);
        e
    }

    fn refused<T>(&self, f: impl FnOnce() -> Result<T, Error>) -> Error {
        self.refused_as(safe::BLOCKED, &token(), f)
    }

    /// No file of the git directory holds `text`: no log, no cache, no state file.
    fn nowhere(&self, text: &str) {
        fn walk(d: &Path, text: &[u8]) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), text);
                } else if let Ok(b) = std::fs::read(e.path()) {
                    assert!(!b.windows(text.len()).any(|w| w == text), "{}", e.path().display());
                }
            }
        }
        walk(&self.dir.join(".git"), text.as_bytes());
    }
}

fn silent(e: &Error, hidden: &str) {
    let said = format!("{} {} {:?} {:?}", e.message, e.data, e.next, e.kind);
    // of a long one, no part either
    let part = if hidden.len() > 20 { &hidden[4..hidden.len() - 4] } else { hidden };
    assert!(!said.contains(part), "{said}");
}

/// (path or record, rule) of every finding.
fn found(e: &Error) -> Vec<(String, String)> {
    let list = e.data["safe"]["findings"].as_array().cloned().unwrap_or_default();
    let name = |f: &serde_json::Value| f["path"].as_str().or(f["record"].as_str()).unwrap_or("?").to_string();
    list.iter().map(|f| (name(f), f["rule"].as_str().unwrap().to_string())).collect()
}

fn land(r: &Repo, name: &str, o: &MergeOpts) -> Result<Merged, Error> {
    r.branch_merge(name, o).map_err(|e| match e {
        MergeError::Other(e) => e,
        e => panic!("not landed: {e}"),
    })
}

fn commit(r: &Repo) -> Result<Option<String>, Error> {
    work::commit_in(r, &[], false)
}

fn sha256(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

// ---- the policy -------------------------------------------------------------------------------------------------

#[test]
fn any_of_the_three_turns_it_on() {
    let w = World::new();
    let project = std::fs::read_to_string(w.dir.join(".spruce/config.toml")).unwrap();
    let set = |v: Option<bool>| v.map(|b| format!("safe = {b}\n")).unwrap_or_default();
    for flag in [false, true] {
        for repo in [None, Some(false), Some(true)] {
            for personal in [None, Some(false), Some(true)] {
                w.write(".spruce/config.toml", format!("{}{project}", set(repo)));
                w.personal(&set(personal));
                let r = Repo::open(&w.dir, if flag { opts().safe() } else { opts() }).unwrap();
                let want = flag || repo == Some(true) || personal == Some(true);
                assert_eq!((r.is_safe(), r.config.safe), (want, want), "{flag} {repo:?} {personal:?}");
                // repositories opened from it, and the processes it starts, follow
                let env = r.git.envs().iter().any(|(k, v)| k == safe::ENV && v == "1");
                assert_eq!((r.open_like(&w.dir).unwrap().is_safe(), env), (want, want));
            }
        }
    }
}

#[test]
fn a_malformed_policy_stops_everything_and_quotes_nothing() {
    let w = World::new();
    let t = token();
    let exception = |fields: &str| format!("safe = true\n[[safe_exceptions]]\n{fields}\n");
    let sha = "a".repeat(64);
    let cases = [
        format!("safe = \"{t}\""),
        format!("safe = true\nx = {t}"),
        format!("safe_rules = \"{t}\""),
        format!("[safe_rules]\nmax_file_bytes = \"{t}\""),
        "[safe_rules]\nmax_file_bytes = 0".into(),
        "[safe_rules]\nmax_file_bytes = -5".into(),
        format!("[safe_rules]\nblocked_formats = [\"{t}\"]"),
        format!("[safe_rules]\nblocked_formats = \"{t}\""),
        format!("[safe_rules]\n\"{t}\" = 1"),
        format!("[safe_rules]\npaths = \"{t}\""),
        format!("[[safe_rules.paths]]\nid = \"{t}\"\npattern = \"x\""),
        "[[safe_rules.paths]]\nid = \"x\"".into(),
        format!("[[safe_rules.paths]]\nid = \"x\"\npattern = \"!{t}\""),
        format!("[[safe_rules.contents]]\nid = \"x\"\npattern = \"({t}\""),
        "[[safe_rules.contents]]\nid = \"x\"\npattern = \"y*\"".into(),
        format!("[[safe_rules.contents]]\nid = \"x\"\npattern = \"y\"\nextra = \"{t}\""),
        "[[safe_rules.contents]]\nid = \"x\"\npattern = \"y\"\n[[safe_rules.paths]]\nid = \"x\"\npattern = \"y\""
            .into(),
        format!("safe_exceptions = \"{t}\""),
        exception(&format!("path = \"{t}\"")),
        exception(&format!("path = \"a\"\nrecord = \"{t}\"\nrule = \"r\"\nsha256 = \"{sha}\"\nreason = \"x\"")),
        exception(&format!("path = \"a\"\nrule = \"r\"\nsha256 = \"{t}\"\nreason = \"x\"")),
        exception(&format!("path = \"a\"\nrule = \"r\"\nsha256 = \"{sha}\"\nreason = \" \"")),
        exception(&format!("path = \"a\"\nrule = \"r\"\nsha256 = \"{sha}\"\nreason = \"x\"\nmore = \"{t}\"")),
        // what could not be inspected has no exceptions
        exception(&format!(
            "path = \"a.png\"\nrule = \"format/unreadable-image-text\"\nsha256 = \"{sha}\"\nreason = \"x\""
        )),
        exception(&format!("rule = \"{t}\"\nsha256 = \"{sha}\"\nreason = \"x\"")),
    ];
    let project = std::fs::read_to_string(w.dir.join(".spruce/config.toml")).unwrap();
    for text in &cases {
        for place in [".spruce/config.toml", ".git/spruce/config.toml"] {
            w.write(place, text);
            let e = Repo::open(&w.dir, opts()).err().unwrap_or_else(|| panic!("opened with {text}"));
            assert!(["bad_safe_policy", "config"].contains(&e.slug.as_str()), "{}: {}", e.slug, e.message);
            silent(&e, &t);
            w.write(".spruce/config.toml", &project);
            w.personal("");
        }
    }
    // any other broken config, when the caller asks for safe mode
    w.personal(&format!("[journal]\nenabled = \"{t}\"\n"));
    silent(&Repo::open(&w.dir, opts().safe()).err().unwrap(), &t);
    // not a file that can be read
    std::fs::remove_file(w.dir.join(".git/spruce/config.toml")).unwrap();
    std::fs::create_dir(w.dir.join(".git/spruce/config.toml")).unwrap();
    assert_eq!(Repo::open(&w.dir, opts()).err().unwrap().slug, "config");
}

/// The personal file is merged over the project's: a mistake there is not covered by a good value here.
#[test]
fn a_malformed_policy_is_not_hidden_by_the_other_file() {
    let w = World::new();
    let t = token();
    let rule = |kind: &str| format!("[[safe_rules.{kind}]]\nid = \"x\"\npattern = \"y\"\n");
    let exception =
        format!("[[safe_exceptions]]\npath = \"a\"\nrule = \"r\"\nsha256 = \"{}\"\nreason = \"x\"\n", "a".repeat(64));
    let project = std::fs::read_to_string(w.dir.join(".spruce/config.toml")).unwrap();
    for (bad, good) in [
        (format!("safe_rules = \"{t}\"\n"), rule("paths")),
        (format!("safe_rules = [\"{t}\"]\n"), "[safe_rules]\nmax_file_bytes = 5\n".into()),
        (format!("safe_exceptions = \"{t}\"\n"), exception),
        (format!("[safe_rules]\npaths = \"{t}\"\n"), rule("paths")),
        (format!("[safe_rules]\ncontents = \"{t}\"\n"), rule("contents")),
        (format!("[safe_rules]\nblocked_formats = \"{t}\"\n"), "[safe_rules]\nblocked_formats = [\"gif\"]\n".into()),
        (format!("[safe_rules]\nmax_file_bytes = \"{t}\"\n"), "[safe_rules]\nmax_file_bytes = 5\n".into()),
    ] {
        for (repo, personal) in [(&bad, &good), (&good, &bad)] {
            w.write(".spruce/config.toml", repo);
            w.personal(personal);
            let e = Repo::open(&w.dir, opts()).err().unwrap_or_else(|| panic!("opened: {repo} under {personal}"));
            assert_eq!(e.slug, "bad_safe_policy", "{}", e.message);
            silent(&e, &t);
        }
    }
    w.write(".spruce/config.toml", &project);
    w.personal("");
    w.on();
}

#[test]
fn the_files_join_their_rules_and_exceptions() {
    let w = World::new();
    let project = std::fs::read_to_string(w.dir.join(".spruce/config.toml")).unwrap();
    let rule = |kind: &str, id: &str, p: &str| format!("[[safe_rules.{kind}]]\nid = \"{id}\"\npattern = \"{p}\"\n");
    w.write(
        ".spruce/config.toml",
        format!("{project}\n[safe_rules]\nmax_file_bytes = 20000\n{}", rule("paths", "exports", "export-*.csv")),
    );
    w.personal(&format!(
        "safe = true\n[safe_rules]\nblocked_formats = [\"gif\"]\n{}",
        rule("contents", "codename", "(?i)project[ -]zebra")
    ));
    let r = w.off_or_on();
    commit(&r).unwrap(); // the config itself
    w.write("sub/export-1.csv", "1\n");
    w.write("notes.md", "a\nabout Project Zebra\n");
    w.write("big.txt", "x ".repeat(10_001));
    w.write("fits.txt", "x ".repeat(10_000));
    w.write("p.gif", b"GIF89a....");
    let e = w.refused(|| commit(&r));
    let want = [
        ("big.txt", "limit/file-size"),
        ("notes.md", "custom/codename"),
        ("p.gif", "format/gif"),
        ("sub/export-1.csv", "custom/exports"),
    ];
    assert_eq!(found(&e), want.map(|(p, r)| (p.to_string(), r.to_string())));
    assert_eq!(e.data["safe"]["findings"][1]["line"], 2);
}

impl World {
    /// As the config says.
    fn off_or_on(&self) -> Repo {
        Repo::open(&self.dir, opts()).unwrap()
    }
}

// ---- detectors ---------------------------------------------------------------------------------------------------

fn png(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in chunks.iter().chain([&(b"IEND", vec![])]) {
        b.extend((data.len() as u32).to_be_bytes());
        b.extend_from_slice(*kind);
        b.extend(data);
        b.extend([0; 4]);
    }
    b
}

/// `data` as a zlib stream of one stored block.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut b = vec![0x78, 1, 1];
    b.extend((data.len() as u16).to_le_bytes());
    b.extend((!(data.len() as u16)).to_le_bytes());
    b.extend(data);
    let (mut x, mut y) = (1u32, 0u32);
    for d in data {
        x = (x + u32::from(*d)) % 65521;
        y = (y + x) % 65521;
    }
    b.extend((y << 16 | x).to_be_bytes());
    b
}

fn utf16(text: &str) -> Vec<u8> {
    [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
}

/// (path, content, rule it breaks): each its own file.
fn forbidden() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let t = token();
    let text = |x: &str| s(x).into_bytes();
    let bin = |head: &[u8]| [head, &[0, 1, 2, 3, 0, 9]].concat();
    let mut tar = vec![0; 512];
    tar[..4].copy_from_slice(b"file");
    tar[257..262].copy_from_slice(b"ustar");
    let jpeg = |more: &str| [b"\xff\xd8\xff\xe0\0\x10JFIF\0", more.as_bytes()].concat();
    vec![
        // names
        ("conf/.env", b"X=1\n".to_vec(), "path/secret-file"),
        ("ID_RSA", b"x\n".to_vec(), "path/secret-file"),
        (".ssh/config", b"x\n".to_vec(), "path/secret-file"),
        // keys and tokens
        (
            "key.txt",
            text("-----BEGIN ~RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEAxyz\n-----END RSA PRIVATE KEY-----\n"),
            "secret/private-key",
        ),
        ("photo.jpg.txt", text("-----BEGIN ~OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjE\n"), "secret/private-key"),
        ("gh.md", format!("see {t}\n").into_bytes(), "secret/github-token"),
        ("gl.md", text("gl~pat-Zt8Qw2Lk9Xv4Zt8Qw2Lk"), "secret/gitlab-token"),
        ("slack.md", text("xo~xb-123456789012-Zt8Qw2Lk9Xv4"), "secret/slack-token"),
        ("npm.md", text(&format!("np~m_{}", "Zt8Qw2".repeat(6))), "secret/npm-token"),
        ("stripe.md", text("sk_~live_Zt8Qw2Lk9Xv4Zt8Qw2"), "secret/stripe-key"),
        ("jwt.md", text("ey~JhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJl"), "secret/jwt"),
        // assignments
        ("one.yml", text("db:\n  pass~word: hunter22x\n"), "secret/assignment"),
        ("block.yml", text("pass~word: |\n  hunter22x\n"), "secret/assignment"),
        ("next.sh", text("export PASS~WORD=\\\n  hunter22x\n"), "secret/assignment"),
        ("app.json", text("{\"api_~key\": \"a1b2c3d4e5f6\"}\n"), "secret/assignment"),
        ("escaped.json", text("{\"note\": \"pass~word\\u003dhunter22x\"}\n"), "secret/assignment"),
        // the same in a name, a name that says what its value is, and a document that is a string of another
        ("name.json", format!("{{\"{}\": 1}}\n", escaped(&t)).into_bytes(), "secret/github-token"),
        ("name.toml", format!("\"{}\" = 1\n", escaped(&t)).into_bytes(), "secret/github-token"),
        ("named.json", text("{\"pass\\u0077~ord\": \"hunter22x\"}\n"), "secret/assignment"),
        ("slashes.json", text("{\"postgres:\\/\\/app:hun~ter22@db\\/x\": 1}\n"), "secret/url-credentials"),
        (
            "inner.json",
            json!({ "body": format!("{{\"{}\": 1}}", escaped(&t)) }).to_string().into_bytes(),
            "secret/github-token",
        ),
        // not a document a program can read as a whole, and another language
        ("comments.json", format!("{{ // mine\n  \"k\": \"{}\" }}\n", escaped(&t)).into_bytes(), "secret/github-token"),
        ("escaped.yml", format!("k: \"{}\"\n", escaped(&t)).into_bytes(), "secret/github-token"),
        ("triple.py", text("PASS~WORD = \"\"\"\nhunter22x!\n\"\"\"\n"), "secret/assignment"),
        ("crlf.ini", text("pass~word=hunter22x\r\n"), "secret/assignment"),
        ("wide.txt", utf16(&s("pass~word=hunter22x\n")), "secret/assignment"),
        ("latin.txt", [b"caf\xe9 au lait\n".to_vec(), text("pass~word=hunter22x\n")].concat(), "secret/assignment"),
        // connection strings
        ("url.txt", text("postgres://app:hun~ter22@db.internal/x\n"), "secret/url-credentials"),
        ("redis.txt", text("redis://:hun~ter22@cache:6379/0\n"), "secret/url-credentials"),
        // clouds
        ("aws.txt", text("AKI~AIOSFODNN7EXAMPLE\n"), "secret/aws-key-id"),
        (
            "aws2.txt",
            text("aws_secret_~access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n"),
            "secret/aws-secret-key",
        ),
        ("gcp.txt", text(&format!("AI~za{}\n", "Zt8Qw2x".repeat(5))), "secret/google-api-key"),
        ("azure.txt", text(&format!("Account~Key={}==;\n", "Zm9v".repeat(11))), "secret/azure-key"),
        // formats, under names that say something else
        ("elf.txt", bin(b"\x7fELF"), "format/elf"),
        ("macho.md", bin(b"\xcf\xfa\xed\xfe"), "format/macho"),
        ("fat.md", bin(b"\xca\xfe\xba\xbe"), "format/macho"),
        ("pe.png", bin(b"MZ"), "format/pe"),
        ("zip.docs", bin(b"PK\x03\x04"), "format/zip"),
        ("tar.data", tar, "format/tar"),
        ("gz.json", bin(b"\x1f\x8b"), "format/gzip"),
        ("seven.txt", bin(b"7z\xbc\xaf\x27\x1c"), "format/7z"),
        ("rar.txt", bin(b"Rar!\x1a\x07"), "format/rar"),
        // the same formats by name alone
        ("tool.exe", b"x\n".to_vec(), "format/pe"),
        ("lib.so.1", b"x\n".to_vec(), "format/elf"),
        ("lib.dylib", b"x\n".to_vec(), "format/macho"),
        ("a.zip", b"x\n".to_vec(), "format/zip"),
        ("a.tar", b"x\n".to_vec(), "format/tar"),
        ("a.gz", b"x\n".to_vec(), "format/gzip"),
        ("a.7z", b"x\n".to_vec(), "format/7z"),
        ("a.rar", b"x\n".to_vec(), "format/rar"),
        ("blob", bin(b"??"), "format/unknown-binary"),
        ("doc.pdf", b"%PDF-1.7\nx\n".to_vec(), "format/unknown-binary"),
        // pictures that carry something
        ("text.png", png(&[(b"tEXt", format!("Comment\0{t}").into_bytes())]), "secret/github-token"),
        (
            "packed.png",
            png(&[(b"zTXt", [b"Comment\0\0".to_vec(), zlib(t.as_bytes())].concat())]),
            "secret/github-token",
        ),
        ("broken.png", png(&[(b"zTXt", b"Comment\0\0not zlib".to_vec())]), "format/unreadable-image-text"),
        ("tail.png", [png(&[]), bin(b"PK\x03\x04"), b"PK\x05\x06".to_vec()].concat(), "format/zip"),
        ("comment.jpg", jpeg(&t), "secret/github-token"),
        ("comment.gif", [b"GIF89a\x01\0\x01\0\0\0\0!\xfe", t.as_bytes()].concat(), "secret/github-token"),
        ("comment.webp", [b"RIFF\x20\0\0\0WEBPEXIF\x28\0\0\0", t.as_bytes()].concat(), "secret/github-token"),
    ]
}

fn permitted() -> Vec<(&'static str, Vec<u8>)> {
    let text = |x: &str| x.as_bytes().to_vec();
    vec![
        ("ok/.env.example", text("DB_PASSWORD=\n")),
        ("ok/id_rsa.pub", text("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5 me\n")),
        ("ok/env.sh", text("password=$DB_PASSWORD\ntoken=\"${API_TOKEN}\"\nurl=postgres://app:$PASS@db/x\n")),
        ("ok/ci.yml", text("password: ${{ secrets.DB_PASSWORD }}\napi_key: your-api-key\n")),
        ("ok/app.py", text("password = os.environ['DB_PASSWORD']\n")),
        ("ok/empty", vec![]),
        ("ok/wide.txt", utf16("only text\n")),
        (
            "ok/p.png",
            png(&[(b"tEXt", b"Comment\0a cat".to_vec()), (b"zTXt", [b"C\0\0".to_vec(), zlib(b"a cat")].concat())]),
        ),
        ("ok/p.jpg", b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x02".to_vec()),
        ("ok/p.gif", b"GIF87a\x01\0\x01\0".to_vec()),
        ("ok/p.webp", b"RIFF\x20\0\0\0WEBPVP8 ".to_vec()),
    ]
}

#[test]
fn every_detector_and_format() {
    let w = World::new();
    let r = w.on();
    for (p, b) in permitted() {
        w.write(p, b);
    }
    commit(&r).unwrap().expect("the permitted files are committed");
    for (p, b, _) in forbidden() {
        w.write(p, b);
    }
    let e = w.refused(|| commit(&r));
    let mut got: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (p, rule) in found(&e) {
        got.entry(p).or_default().insert(rule);
    }
    for (p, _, rule) in forbidden() {
        let rules = got.remove(p).unwrap_or_default();
        assert!(rules.contains(rule), "{p}: {rules:?}, not {rule}");
    }
    assert!(got.is_empty(), "nothing else: {got:?}");
    // the same content anywhere else is found again, whatever was found clean before
    let list = e.data["safe"]["findings"].as_array().unwrap();
    assert!(list.iter().all(|f| !f["remediation"].as_str().unwrap().is_empty()));
    // a snapshot takes the same files, by both implementations
    for through_git in [false, true] {
        journal::force_git_reads(through_git);
        let e = w.refused(|| r.journal_record(snapshot(&w)));
        journal::force_git_reads(false);
        let paths: BTreeSet<String> = found(&e).into_iter().map(|(p, _)| p).collect();
        // (a snapshot leaves out untracked files with these names: they are not taken, so there is nothing to refuse)
        let taken = |p: &&str| ![".ssh/config", "conf/.env"].contains(p);
        let want: BTreeSet<String> = forbidden().iter().map(|(p, ..)| *p).filter(taken).map(String::from).collect();
        assert_eq!(paths, want, "through git: {through_git}");
    }
    w.nowhere(&token());
}

#[test]
fn the_size_limit_is_exact() {
    assert_eq!(safe::MAX_FILE_BYTES, 10 * 1024 * 1024);
    let w = World::new();
    // the default: one byte over it (not read, so this costs nothing)
    let f = std::fs::File::create(w.dir.join("big")).unwrap();
    f.set_len(safe::MAX_FILE_BYTES + 1).unwrap();
    assert_eq!(found(&w.refused(|| commit(&w.on()))), [("big".to_string(), "limit/file-size".to_string())]);
    std::fs::remove_file(w.dir.join("big")).unwrap();
    // pictures too
    w.personal("safe = true\n[safe_rules]\nmax_file_bytes = 20000\n");
    let picture = |n: usize| {
        let mut b = b"GIF89a".to_vec();
        b.resize(n, 1);
        b
    };
    w.write("fits.txt", vec![b'\n'; 20_000]);
    w.write("fits.gif", picture(20_000));
    let r = w.off_or_on();
    commit(&r).unwrap().unwrap();
    w.write("over.txt", vec![b'\n'; 20_001]);
    w.write("over.gif", picture(20_001));
    let e = w.refused(|| commit(&r));
    assert_eq!(found(&e), ["over.gif", "over.txt"].map(|p| (p.to_string(), "limit/file-size".to_string())));
}

#[test]
fn an_exception_is_for_one_path_rule_and_content() {
    let w = World::new();
    let text = format!("fixture {}\n", token());
    let allow = |key: &str, name: &str, rule: &str, content: &str| {
        format!(
            "[[safe_exceptions]]\n{key} = \"{name}\"\nrule = \"{rule}\"\nsha256 = \"{}\"\nreason = \"a test\"\n",
            sha256(content.as_bytes())
        )
    };
    w.personal(&format!(
        "safe = true\n{}{}{}",
        allow("path", "tests/key.txt", "secret/github-token", &text),
        allow("path", "tests/.env", "path/secret-file", "X=1\n"),
        allow("record", "description.md", "secret/github-token", &format!("about {}", token())),
    ));
    let open = || w.off_or_on();
    w.write("tests/key.txt", &text);
    w.write("tests/.env", "X=1\n");
    commit(&open()).unwrap().expect("excepted");
    // it holds for a snapshot, a push and the landing of the same content too
    let r = open();
    r.journal_record(snapshot(&w)).unwrap();
    work::push(&r, false).unwrap();
    // another path, the same content
    w.write("other.txt", &text);
    let e = w.refused(|| commit(&open()));
    assert_eq!(found(&e), [("other.txt".to_string(), "secret/github-token".to_string())]);
    std::fs::remove_file(w.dir.join("other.txt")).unwrap();
    // another content
    w.write("tests/key.txt", format!("{text}\n"));
    w.write("tests/.env", "X=2\n");
    let e = w.refused(|| commit(&open()));
    assert_eq!(found(&e).len(), 2, "{e:?}");
    // another rule: the content breaks one more
    let more = s(&format!("{text}AKI~AIOSFODNN7EXAMPLE\n"));
    w.write("tests/.env", "X=1\n");
    w.write("tests/key.txt", &more);
    w.personal(&format!(
        "safe = true\n{}{}",
        allow("path", "tests/key.txt", "secret/github-token", &more),
        allow("path", "tests/.env", "path/secret-file", "X=1\n")
    ));
    let e = w.refused(|| commit(&open()));
    assert_eq!(found(&e), [("tests/key.txt".to_string(), "secret/aws-key-id".to_string())]);
    // a rule that is gone from the exception list again: the cache does not remember the permission
    w.write("tests/key.txt", &text);
    w.personal("safe = true\n");
    let e = w.refused(|| commit(&open()));
    let paths: BTreeSet<String> = found(&e).into_iter().map(|(p, _)| p).collect();
    assert_eq!(paths, BTreeSet::from(["tests/.env".to_string(), "tests/key.txt".to_string()]));
}

#[test]
fn an_exception_for_a_record() {
    let w = World::new();
    let text = format!("about {}", token());
    let allow = |name: &str| {
        format!(
            "[[safe_exceptions]]\nrecord = \"{name}\"\nrule = \"secret/github-token\"\nsha256 = \"{}\"\nreason = \"x\"\n",
            sha256(text.as_bytes())
        )
    };
    w.personal(&format!("safe = true\n{}", allow("event.json#data.note")));
    let r = w.off_or_on();
    let step =
        |key: &str| Step { session: "s1".into(), kind: "note".into(), data: json!({ key: text }), ..Step::default() };
    r.journal_record(step("note")).expect("this field with this text");
    let e = w.refused(|| r.journal_record(step("other")));
    assert_eq!(found(&e), [("event.json#data.other".to_string(), "secret/github-token".to_string())]);
    // redaction goes on as before: what is stored is masked all the same
    let all = git(&w.dir, &["show", "refs/spruce/journal/s1:event.json"]);
    assert!(!all.contains(&token()), "{all}");
}

/// An entry of `[[safe_exceptions]]` for `text`; `key`: `path` or `record`.
fn except(key: &str, name: &str, rule: &str, text: &str) -> String {
    let sha = sha256(text.as_bytes());
    format!("[[safe_exceptions]]\n{key} = \"{name}\"\nrule = \"{rule}\"\nsha256 = \"{sha}\"\nreason = \"x\"\n")
}

/// What a document shows as it stands does not hide what it holds behind escapes, and an exception for the one is not
/// an exception for the other.
#[test]
fn a_secret_behind_escapes_beside_one_that_is_excepted() {
    let t = token();
    let url = s("postgres:\\/\\/app:RealPass~123!@db.internal\\/x");
    let lines = s("a\\npass~word=hunter22x\\nb");
    let cases = [
        ("url.json", format!("{{\"token\": \"{t}\", \"db\": \"{url}\"}}\n"), "secret/url-credentials"),
        ("lines.json", format!("{{\"token\": \"{t}\",\n \"env\": \"{lines}\"}}\n"), "secret/assignment"),
        ("lines.toml", format!("token = \"{t}\"\nenv = \"{lines}\"\n"), "secret/assignment"),
        ("log.jsonl", format!("{{\"token\": \"{t}\"}}\n{{\"db\": \"{url}\"}}\n"), "secret/url-credentials"),
    ];
    for (path, text, rule) in &cases {
        let w = World::new();
        w.write(path, text);
        let both = [(path.to_string(), "secret/github-token".to_string()), (path.to_string(), rule.to_string())];
        let sorted = |e: &Error| found(e).into_iter().collect::<BTreeSet<_>>();
        assert_eq!(sorted(&w.refused(|| commit(&w.on()))), BTreeSet::from(both.clone()), "{path}");
        let first = except("path", path, "secret/github-token", text);
        w.personal(&first);
        let e = w.refused(|| commit(&w.on()));
        assert_eq!(found(&e), both[1..], "{path}");
        let now = w.off().safe_check(false).unwrap();
        assert_eq!((now.report.status(), now.report.findings.len()), (Status::Findings, 1), "{path}");
        // in what is stored already too
        commit(&w.off()).unwrap();
        assert_eq!(found(&w.refused(|| work::push(&w.on(), false))), both[1..], "{path}");
        w.personal(&format!("{first}{}", except("path", path, rule, text)));
        work::push(&w.on(), false).unwrap();
    }
}

/// Two values that break one rule: the one behind escapes is told of too, for an exception takes in both. A value that
/// the text shows is told of once.
#[test]
fn a_secret_behind_escapes_of_a_rule_that_is_broken_already() {
    let w = World::new();
    let (shown, hidden) = (s("redis://:hun~ter22@cache/0"), s("redis:\\/\\/:other~pass33@cache\\/0"));
    let key = s("-----BEGIN ~PRIVATE KEY-----\\nMIIEpAIBAAKCAQEAxyz\\n-----END PRIVATE KEY-----\\n");
    w.write("one.json", format!("{{\"a\": \"{shown}\", \"b\": \"c:\\\\d\", \"key\": \"{key}\"}}\n"));
    w.write("two.json", format!("{{\"a\": \"{shown}\", \"b\": \"{hidden}\"}}\n"));
    let e = w.refused_as(safe::BLOCKED, "hunter22", || commit(&w.on()));
    let list = e.data["safe"]["findings"].as_array().unwrap();
    let got: Vec<_> =
        list.iter().map(|f| (f["path"].as_str().unwrap(), f["rule"].as_str().unwrap(), f["line"].as_u64())).collect();
    let url = "secret/url-credentials";
    assert_eq!(
        got,
        [
            ("one.json", "secret/private-key", Some(1)),
            ("one.json", url, Some(1)),
            ("two.json", url, None),
            ("two.json", url, Some(1))
        ]
    );
}

/// The exception that a refusal names is the one the record needs: the whole operation goes through with it.
#[test]
fn one_exception_for_a_text_that_goes_into_a_list() {
    let w = World::new();
    let say = format!("about {}", token());
    let rule = "secret/github-token";
    let mut allowed = String::new();
    // refused for one name, and with an exception for it not refused any more
    let mut pass = |name: &str, f: &dyn Fn(&Repo) -> Result<(), Error>| {
        let e = w.refused(|| f(&w.on()));
        assert_eq!(found(&e), [(name.to_string(), rule.to_string())]);
        allowed.push_str(&except("record", name, rule, &say));
        w.personal(&allowed);
        f(&w.on()).unwrap_or_else(|e| panic!("{name}: {}", e.message));
    };
    let lock = |r: &Repo, path: &str, why: &str| locks::lock_cmd(r, vec![path.into()], Some(why.into())).map(|_| ());
    let review = |r: &Repo, text: &str| review::add(r, "t1", Verdict::Comment, text).map(|_| ());
    lock(&w.on(), "first", "mine").unwrap();
    pass("locks.toml#lock[1].reason", &|r| lock(r, "second", &say));
    pass("review.toml#comment[0].text", &|r| review(r, &say));
    review(&w.on(), "fine").unwrap();
    pass("review.toml#comment[2].text", &|r| review(r, &say));
    // what comes after them carries them along
    lock(&w.on(), "third", "mine").unwrap();
    branch::desc(&w.on(), vec!["Go on".into()], None, false).unwrap();
    // several paths at once, each with the reason
    let e = w.refused(|| locks::lock_cmd(&w.on(), vec!["x".into(), "y".into()], Some(say.clone())));
    assert_eq!(
        found(&e).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        [3, 4].map(|i| format!("locks.toml#lock[{i}].reason"))
    );
}

/// Rules for the names of a project's files are not for the records of spruce, whatever was looked at before.
#[test]
fn a_rule_for_names_is_not_for_records() {
    let paths = |list: &[&str]| -> String {
        let one = |(i, p): (usize, &&str)| format!("[[safe_rules.paths]]\nid = \"no-{i}\"\npattern = \"{p}\"\n");
        list.iter().enumerate().map(one).collect()
    };
    let own = "\n[paths]\nrules = [\"local *.toml\", \"local *.json\", \"local *.md\", \"local *.jsonl\"]\n";
    let all = paths(&["*.json", "*.toml", "*.md", "*.jsonl"]);
    for (rules, rule) in [(all, "custom/no-1"), (own.to_string(), "path/local-rule")] {
        let w = World::new();
        // (the project has one file with such a name)
        let config = std::fs::read_to_string(w.dir.join(".spruce/config.toml")).unwrap();
        w.personal(&format!("{}{rules}", except("path", ".spruce/config.toml", rule, &config)));
        let on = || w.with_journal(JournalPush::All);
        let task = |name: &str| branch::start(&on(), vec!["More".into()], Some(name.into()), false, None);
        task("t2").unwrap_or_else(|e| panic!("start: {}", e.message));
        w.write("m.txt", "m\n");
        let mut rec = Rec::new("end", "", json!({}));
        rec.attach.push(("transcript.jsonl".into(), b"{}\n".to_vec()));
        journal::record(&on(), "s1", "x", rec).unwrap();
        on().journal_record(Step { session: "s1".into(), kind: "note".into(), ..Step::default() }).unwrap();
        commit(&on()).unwrap().unwrap();
        locks::lock_cmd(&on(), vec!["m.txt".into()], Some("mine".into())).unwrap();
        review::add(&on(), "t2", Verdict::Comment, "nice").unwrap();
        marks::create(&on(), "prod", None, &[]).unwrap();
        work::push(&on(), false).unwrap_or_else(|e| panic!("push: {}", e.message));
        journal::try_push_journals(&on()).unwrap();
        assert!(git(&w.remote, &["for-each-ref"]).contains("refs/spruce/journal/s1"));
        // clean contents known from before, and new to the check
        for fresh in [false, true] {
            if fresh {
                std::fs::remove_dir_all(w.dir.join(".git/spruce/safe")).unwrap();
            }
            let a = on().safe_check(true).unwrap();
            assert_eq!(a.report.status(), Status::Clean, "fresh: {fresh}: {:?}", a.report);
        }
        // a file of the project with the name, and even the content, of a record
        let step = git(&w.dir, &["show", "refs/spruce/journal/s1:event.json"]);
        for (name, text) in [("event.json", step.as_str()), ("op.json", "{}"), ("description.md", "More")] {
            w.write(name, text);
            assert_eq!(found(&w.refused(|| commit(&on())))[0].0, name);
            std::fs::remove_file(w.dir.join(name)).unwrap();
        }
    }
}

/// A tree of the project may look like one of spruce's.
#[test]
fn a_project_that_looks_like_a_record() {
    let w = World::new();
    let rule = "[[safe_rules.paths]]\nid = \"no-json\"\npattern = \"*.json\"\n";
    w.personal(rule);
    let tree = |files: &[(&str, &str)]| {
        let mut list = String::new();
        for (name, text) in files {
            w.write("blob.tmp", text);
            list.push_str(&format!("100644 blob {}\t{name}\n", w.git(&["hash-object", "-w", "blob.tmp"])));
        }
        std::fs::remove_file(w.dir.join("blob.tmp")).unwrap();
        w.write(".git/list", list);
        let made = Command::new("sh")
            .args(["-c", "git mktree < .git/list"])
            .current_dir(&w.dir)
            .envs(isolated())
            .output()
            .unwrap();
        let tree = String::from_utf8(made.stdout).unwrap();
        w.git(&["commit-tree", tree.trim(), "-m", "flat"])
    };
    for files in [&[("event.json", "{}"), (".env", "X=1\n")][..], &[("op.json", "{\"a\": 1}")]] {
        let up = [RefUpdate { src: Some(tree(files)), dst: "refs/heads/flat".into(), expect: None }];
        let e = w.refused(|| w.on().push(&up));
        let want: BTreeSet<_> = files.iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(found(&e).into_iter().map(|(n, _)| n).collect::<BTreeSet<_>>(), want);
    }
}

/// The same content under the same name in a record and in a file of the project: each is what it is.
#[test]
fn a_file_with_the_name_and_content_of_a_record() {
    let w = World::new();
    let off = w.off();
    branch::desc(&off, vec!["Plain words".into()], None, false).unwrap();
    let text = w.git(&["cat-file", "blob", "refs/spruce/branches/t1:description.md"]);
    let bytes = Command::new("git")
        .args(["cat-file", "blob", "refs/spruce/branches/t1:description.md"])
        .current_dir(&w.dir)
        .output()
        .unwrap()
        .stdout;
    assert!(text.starts_with("Plain words"));
    w.write("description.md", bytes);
    commit(&off).unwrap();
    // (the record made last stands before the commit of the project in the walk)
    branch::desc(&off, vec!["Other words".into()], None, false).unwrap();
    branch::desc(&off, vec!["Plain words".into()], None, false).unwrap();
    w.personal("[[safe_rules.paths]]\nid = \"no-md\"\npattern = \"*.md\"\n");
    let e = w.refused(|| work::push(&w.on(), false));
    assert_eq!(found(&e), [("description.md".to_string(), "custom/no-md".to_string())]);
    let a = w.off().safe_check(true).unwrap();
    assert_eq!(a.report.findings.len(), 1, "{:?}", a.report.findings);
}

// ---- commits -----------------------------------------------------------------------------------------------------

#[test]
fn files_of_every_kind_of_selection() {
    let w = World::new();
    let secret = format!("t = {}\n", token());
    w.write(".gitignore", "ignored*\n");
    w.write("tracked.txt", "1\n");
    w.write("ignored.txt", "1\n");
    w.git(&["add", "-f", "ignored.txt"]);
    let r = w.on();
    commit(&r).unwrap().unwrap();
    // a clean file that comes first must not be stored either
    let clean = "nobody has this line 7Hq\n";
    w.write("0-clean.txt", clean);
    let blob = w.git(&["hash-object", "0-clean.txt"]);
    let reset = || w.git(&["reset", "-q", "--hard"]);
    let both = |f: &dyn Fn() -> Result<Option<String>, Error>| {
        w.write("0-clean.txt", clean);
        let e = w.refused(f);
        assert!(!try_git(&w.dir, &["cat-file", "-e", &blob]).0, "the clean blob was written");
        e
    };

    // new, tracked, tracked and ignored
    for p in ["new.txt", "tracked.txt", "ignored.txt"] {
        w.write(p, &secret);
        assert_eq!(found(&both(&|| commit(&r))), [(p.to_string(), "secret/github-token".to_string())]);
        assert_eq!(both(&|| work::commit_in(&r, &[], true)).slug, safe::BLOCKED, "--no-verify");
        reset();
        let _ = std::fs::remove_file(w.dir.join("new.txt"));
    }
    // an untracked ignored file is nobody's business
    w.write("ignored-too.txt", &secret);

    // staged by hand, then changed back in the worktree and named by nobody: the commit would take it
    w.write("staged.txt", &secret);
    w.git(&["add", "staged.txt"]);
    w.write("staged.txt", "clean now\n");
    let only = |p: &str| [p.to_string()];
    assert_eq!(found(&both(&|| work::commit_in(&r, &only("0-clean.txt"), false)))[0].0, "staged.txt");
    // named, its clean content replaces what was staged
    work::commit_in(&r, &only("staged.txt"), false).unwrap().unwrap();
    assert_eq!(w.git(&["show", "HEAD:staged.txt"]), "clean now");

    // a partial selection leaves the rest alone, also when that is forbidden
    w.write("dirty.txt", &secret);
    w.write("sub/one.txt", "1\n");
    work::commit_in(&r, &only("sub"), false).unwrap().unwrap();
    assert_eq!(w.git(&["show", "--format=", "--name-only", "HEAD"]), "sub/one.txt");
    assert_eq!(found(&both(&|| work::commit_in(&r, &only("dirty.txt"), false)))[0].0, "dirty.txt");
    // a renamed file is a new path
    w.git(&["mv", "tracked.txt", "id_rsa"]);
    std::fs::remove_file(w.dir.join("dirty.txt")).unwrap();
    assert_eq!(found(&both(&|| commit(&r))), [("id_rsa".to_string(), "path/secret-file".to_string())]);
    // a link: what it points to is stored
    w.git(&["mv", "id_rsa", "tracked.txt"]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(format!("/x/{}", token()), w.dir.join("link")).unwrap();
        assert_eq!(found(&both(&|| commit(&r)))[0].0, "link");
        std::fs::remove_file(w.dir.join("link")).unwrap();
    }
    // a class of `paths.rules` waives nothing
    w.write("kept.txt", &secret);
    w.personal("safe = true\n[paths]\nrules = [\"source kept.txt\"]\n");
    assert_eq!(found(&both(&|| commit(&w.off_or_on())))[0].0, "kept.txt");
}

#[test]
fn a_file_that_is_a_secret_by_a_local_rule() {
    let w = World::new();
    w.personal("safe = true\n[paths]\nrules = [\"local machine/\"]\n");
    w.write("machine/x.txt", "x\n");
    w.git(&["add", "-f", "machine/x.txt"]);
    let e = w.refused(|| commit(&w.off_or_on()));
    assert_eq!(found(&e), [("machine/x.txt".to_string(), "path/local-rule".to_string())]);
}

#[test]
fn the_commit_is_what_git_would_have_made() {
    let (a, b) = (World::new(), World::new());
    for w in [&a, &b] {
        w.write(".gitattributes", "*.txt text eol=crlf\n*.id ident\n*.w working-tree-encoding=UTF-16LE-BOM\n");
        w.write("crlf.txt", "one\r\ntwo\r\n");
        w.write("v.id", "$Id: 0123 $\n");
        w.write("wide.w", utf16("text\n"));
        w.write("dir/run.sh", "#!/bin/sh\n");
        w.write("odd \"name\"\n.md", "x\n");
        #[cfg(unix)]
        std::fs::set_permissions(w.dir.join("dir/run.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        std::fs::remove_file(w.dir.join("a.txt")).unwrap();
        w.write("a.txt/now-a-folder", "x\n");
    }
    commit(&a.on()).unwrap().unwrap();
    commit(&b.off()).unwrap().unwrap();
    assert_eq!(a.git(&["rev-parse", "HEAD^{tree}"]), b.git(&["rev-parse", "HEAD^{tree}"]));
    assert_eq!(a.git(&["log", "-1", "--format=%an %ae %cn %s"]), b.git(&["log", "-1", "--format=%an %ae %cn %s"]));
    assert_eq!(a.git(&["status", "--porcelain"]), "", "the index and the files agree");
}

#[test]
fn conversions_are_looked_at_as_git_stores_them() {
    let w = World::new();
    w.write(".gitattributes", "*.w working-tree-encoding=UTF-16LE-BOM\n*.f filter=up\n*.id ident\n");
    let r = w.on();
    commit(&r).unwrap().unwrap();
    // the file has the token only once converted
    w.write("a.w", utf16(&token()));
    assert_eq!(found(&w.refused(|| commit(&r)))[0].0, "a.w");
    std::fs::remove_file(w.dir.join("a.w")).unwrap();
    // what a filter makes is not known before it is written: refused, clean or not, with nothing run into the store
    w.git(&["config", "filter.up.clean", "tr a-z A-Z"]);
    w.write("x.f", "clean\n");
    let e = w.refused_as(safe::NOT_INSPECTED, &token(), || commit(&r));
    assert_eq!(e.data["safe"]["status"], "inspection_failed");
    assert_eq!(e.data["safe"]["failures"][0]["what"], "x.f");
    let e = w.refused_as(safe::NOT_INSPECTED, &token(), || r.journal_record(snapshot(&w)));
    assert_eq!(e.data["safe"]["failures"][0]["what"], "x.f");
    // no exception helps against that
    w.personal(&format!(
        "[[safe_exceptions]]\npath = \"x.f\"\nrule = \"secret/github-token\"\nsha256 = \"{}\"\nreason = \"x\"\n",
        sha256(b"CLEAN\n")
    ));
    w.refused_as(safe::NOT_INSPECTED, &token(), || commit(&w.on()));
}

#[cfg(unix)]
fn hook(dir: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(".git/hooks").join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_file_replaced_after_the_check_changes_nothing() {
    let w = World::new();
    let r = w.on();
    // the hook runs between the check and the commit
    hook(&w.dir, "pre-commit", &format!("printf '%s' {} > late.txt", token()));
    w.write("late.txt", "clean\n");
    commit(&r).unwrap().unwrap();
    assert_eq!(w.git(&["show", "HEAD:late.txt"]), "clean");
    assert_eq!(std::fs::read_to_string(w.dir.join("late.txt")).unwrap(), token());
    // stored nowhere
    let id = w.git(&["hash-object", "late.txt"]);
    assert!(!try_git(&w.dir, &["cat-file", "-e", &id]).0);
    // what a hook stages itself, or writes into the message, is looked at before the commit is made
    let head = w.git(&["rev-parse", "HEAD"]);
    hook(&w.dir, "pre-commit", "git add late.txt");
    w.write("more.txt", "x\n");
    assert_eq!(work::commit_in(&r, &["more.txt".into()], false).unwrap_err().slug, safe::BLOCKED);
    std::fs::remove_file(w.dir.join(".git/hooks/pre-commit")).unwrap();
    std::fs::remove_file(w.dir.join("late.txt")).unwrap();
    hook(&w.dir, "commit-msg", &format!("echo {} >> \"$1\"", token()));
    assert_eq!(commit(&r).unwrap_err().slug, safe::BLOCKED);
    assert_eq!(w.git(&["rev-parse", "HEAD"]), head);
}

#[cfg(unix)]
#[test]
fn what_cannot_be_read_is_not_clean() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    let r = w.on();
    w.write("closed.txt", "x\n");
    std::fs::set_permissions(w.dir.join("closed.txt"), std::fs::Permissions::from_mode(0o0)).unwrap();
    if std::fs::read(w.dir.join("closed.txt")).is_ok() {
        return; // root reads everything
    }
    let e = w.refused_as(safe::NOT_INSPECTED, &token(), || commit(&r));
    assert_eq!(e.data["safe"]["failures"][0]["what"], "closed.txt");
    let a = r.safe_check(false).unwrap();
    assert_eq!(a.report.status(), Status::InspectionFailed);
    w.refused_as(safe::NOT_INSPECTED, &token(), || r.journal_record(snapshot(&w)));
}

#[test]
fn the_first_import_and_the_messages() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("new");
    write(&dir, "clean.txt", "clean\n");
    write(&dir, "deep/server.txt", token());
    let init = |o: Options| setup::init(dir.clone(), None, None, DEFAULT_CONFIG, o);
    let local = || Options { main: Some(Main::Local("main".into())), ..opts() }.safe();
    let e = init(local()).err().unwrap();
    assert_eq!((e.slug.as_str(), found(&e)[0].0.as_str()), (safe::BLOCKED, "deep/server.txt"));
    assert_eq!(objects(&dir), BTreeSet::new());
    std::fs::remove_file(dir.join("deep/server.txt")).unwrap();
    init(local()).unwrap();
    assert!(git(&dir, &["ls-tree", "-r", "--name-only", "main"]).contains("clean.txt"));
    // the message of a checkpoint comes from the config
    let r = Repo::open(&dir, local()).unwrap();
    branch::start(&r, vec!["x".into()], Some("t".into()), false, None).unwrap();
    write(&dir, ".git/spruce/config.toml", format!("[checkpoint]\nmessage = \"{}\"\n", token()));
    write(&dir, "b.txt", "b\n");
    let r = Repo::open(&dir, local()).unwrap();
    let before = objects(&dir);
    let e = commit(&r).unwrap_err();
    assert_eq!(found(&e)[0].0, "commit-message");
    silent(&e, &token());
    assert_eq!(objects(&dir), before);
}

// ---- snapshots ---------------------------------------------------------------------------------------------------

fn snapshot(w: &World) -> Step {
    Step { session: "s1".into(), kind: "tool".into(), worktree: Some(w.dir.clone()), ..Step::default() }
}

#[test]
fn both_snapshots_check_every_step_and_the_index_they_keep() {
    for through_git in [false, true] {
        journal::force_git_reads(through_git);
        let w = World::new();
        let r = w.on();
        w.write("b.txt", "clean\n");
        r.journal_record(snapshot(&w)).unwrap();
        // the second step reuses the index of the first: only what changed is read
        w.write("0-first.txt", "clean too\n");
        w.write("c.txt", token());
        assert_eq!(found(&w.refused(|| r.journal_record(snapshot(&w))))[0].0, "c.txt");
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        r.journal_record(snapshot(&w)).unwrap();
        // same size, same times, other bytes: racy files are read again, and what is stored is what was checked
        let time = std::fs::metadata(w.dir.join("b.txt")).unwrap().modified().unwrap();
        let long = format!("{}\n", token());
        w.write("same.txt", "x".repeat(long.len() - 1) + "\n");
        r.journal_record(snapshot(&w)).unwrap();
        w.write("same.txt", &long);
        let f = std::fs::File::options().write(true).open(w.dir.join("same.txt")).unwrap();
        f.set_modified(time).unwrap();
        w.refused(|| r.journal_record(snapshot(&w)));
        std::fs::remove_file(w.dir.join("same.txt")).unwrap();
        r.journal_record(snapshot(&w)).unwrap();
        // an index an earlier spruce (or one without safe mode) kept names a forbidden blob
        w.write("d.txt", token());
        let off = w.off();
        off.journal_record(snapshot(&w)).unwrap();
        assert_eq!(found(&w.refused(|| r.journal_record(snapshot(&w))))[0].0, "d.txt");
        journal::force_git_reads(false);
    }
}

/// Clean files, and then an event that may not be written: the branch here has a name the caller did not give.
#[test]
fn a_step_refused_after_its_snapshot_leaves_nothing_of_it() {
    for through_git in [false, true] {
        let w = World::new();
        w.git(&["branch", "-m", "t1", &token()]);
        w.write("new.txt", "clean\n");
        let indexes = || {
            let all = std::fs::read_dir(w.dir.join(".git/spruce")).into_iter().flatten().flatten();
            let names = all.map(|e| e.file_name().to_string_lossy().into_owned());
            names.filter(|n| n.starts_with("snapshot-") || n.starts_with("quarantine-")).collect::<BTreeSet<_>>()
        };
        let (r, before) = (w.on(), indexes());
        journal::force_git_reads(through_git);
        w.refused(|| r.journal_record(snapshot(&w)));
        assert_eq!(indexes(), before, "an index would name what is not stored");
        // the next step has the file, and the one after it finds nothing new
        w.git(&["branch", "-m", &token(), "t1"]);
        let one = r.journal_record(snapshot(&w)).unwrap();
        assert_eq!(w.git(&["show", &format!("{}:new.txt", one.tree.clone().unwrap())]), "clean");
        assert_eq!(indexes().len(), before.len() + 1);
        let two = r.journal_record(snapshot(&w)).unwrap();
        assert_eq!((two.tree, two.changed), (one.tree, false));
        journal::force_git_reads(false);
    }
}

#[test]
fn a_supplied_tree() {
    let w = World::new();
    w.write("c.txt", token());
    let off = w.off();
    off.journal_record(snapshot(&w)).unwrap();
    let tree = w.git(&["rev-parse", "refs/spruce/journal/s1^{tree}"]);
    let made = w.git(&["log", "--format=%T", "refs/spruce/journal/s1"]);
    assert!(made.contains(&tree));
    commit(&off).unwrap().unwrap();
    let r = w.on();
    let by_tree = |t: &str| Step { session: "s2".into(), kind: "x".into(), tree: Some(t.into()), ..Step::default() };
    assert_eq!(found(&w.refused(|| r.journal_record(by_tree("HEAD"))))[0].0, "c.txt");
    r.journal_record(by_tree("origin/main")).unwrap();
    // a task forked from a step with it
    let from = branch::Origin::Step { session: Some("s1".into()), step: 1 };
    w.refused(|| branch::start_from(&r, "Fork", Some("fork".into()), branch::Place::Nowhere, from));
    // a new branch at a commit that has it: no new ref to an old forbidden object
    let head = w.git(&["rev-parse", "HEAD"]);
    let up = |id: &str| RefUpdate { src: Some(id.into()), dst: "refs/heads/copy".into(), expect: None };
    w.refused(|| {
        r.update_local(&[
            up(&w.git(&["rev-parse", "origin/main"])),
            RefUpdate { dst: "refs/heads/x".into(), ..up(&head) },
        ])
    });
}

// ---- records -----------------------------------------------------------------------------------------------------

#[test]
fn every_record_is_checked_before_it_is_written() {
    let w = World::new();
    let r = w.on();
    let t = token();
    let say = format!("about {t} and more");
    let step = |data| Step { session: "s1".into(), kind: "tool".into(), data, ..Step::default() };
    let names = |e: Error| found(&e).into_iter().map(|(n, _)| n).collect::<Vec<_>>();

    // task metadata: the summary, the description, the reason, what an API caller gives
    assert_eq!(names(w.refused(|| branch::desc(&r, vec![say.clone()], None, false))), ["description.md"]);
    w.refused(|| branch::start(&r, vec![say.clone()], Some("t2".into()), false, None));
    w.refused(|| branch::start(&r, vec!["x".into()], Some(t.clone()), false, None));
    w.refused(|| branch::finish(&r, Some(say.clone())));
    w.refused(|| branch::close(&r, vec!["t1".into()], Some(say.clone())));
    w.git(&["branch", "other"]);
    let adopt = |description: &str, external_id: Option<String>| Adopt {
        name: "other".into(),
        description: description.into(),
        external_id,
        ..Adopt::default()
    };
    w.refused(|| r.branch_adopt(adopt(&say, None)));
    w.refused(|| r.branch_adopt(adopt("fine", Some(t.clone()))));
    w.refused(|| r.branch_ready("t1", None, Some(say.clone())));
    // marks, locks, reviews
    w.refused(|| marks::create(&r, "prod", None, std::slice::from_ref(&t)));
    let first = w.git(&["rev-parse", "origin/main"]);
    let next = w.move_main(&[("later.txt", "1\n")]);
    r.fetch().unwrap();
    marks::create(&r, "prod", Some(&next), &[]).unwrap();
    w.refused(|| marks::pause(&r, "prod", Some(&say)));
    w.refused(|| marks::log(&r, "prod", &say));
    w.refused(|| marks::rollback(&r, "prod", &first, Some(&say)));
    w.refused(|| locks::lock_cmd(&r, vec!["a.txt".into()], Some(say.clone())));
    w.refused(|| review::add(&r, "t1", Verdict::Comment, &say));
    // the operation log: the arguments of a command, as one text too
    let run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        r.op("x", &args, || r.git.run(&["update-ref", "refs/heads/made", "HEAD"]))
    };
    w.refused(|| run(&["commit", &t]));
    assert_eq!(
        names(w.refused_as(safe::BLOCKED, "hunter22x", || run(&["x", &s("--pass~word"), "hunter22x"]))),
        ["op.json#args"]
    );

    // the journal: what redaction hides, in keys and values, however deep or escaped, and the rest of a step
    for data in
        [json!({ "input": { "command": format!("login {t}") } }), json!({ "a": [{ "b": [t] }] }), json!({ &t: 1 })]
    {
        w.refused(|| r.journal_record(step(data)));
    }
    let e = w.refused_as(safe::BLOCKED, "hunter22x", || {
        r.journal_record(step(json!({ "out": s("a\npass~word=hunter22x\n") })))
    });
    assert_eq!(
        (found(&e)[0].0.as_str(), e.data["safe"]["findings"][0]["line"].as_u64()),
        ("event.json#data.out", Some(2))
    );
    w.refused(|| r.journal_record(Step { summary: say.clone(), ..step(json!({})) }));
    w.refused(|| r.journal_record(Step { agent: Some(t.clone()), ..step(json!({})) }));
    w.refused(|| r.journal_record(Step { branch: Some(t.clone()), ..step(json!({})) }));
    let attach = |name: &str, bytes: &[u8]| {
        let mut rec = Rec::new("end", "", json!({}));
        rec.attach.push((name.into(), bytes.to_vec()));
        journal::record(&r, "s1", "x", rec)
    };
    let line = json!({ "message": { "content": say } }).to_string();
    let e = w.refused(|| attach("transcript.jsonl", format!("{{}}\n{line}\n").as_bytes()));
    assert!(names(e).iter().all(|n| n.starts_with("transcript.jsonl")));
    w.refused(|| attach(&t, b"x"));
    // clean ones pass
    attach("transcript.jsonl", b"{}\n").unwrap();
    r.journal_record(step(json!({ "out": "password=$PASSWORD" }))).unwrap();
    branch::desc(&r, vec!["Adds a thing".into()], None, false).unwrap();
    r.branch_adopt(adopt("fine", None)).unwrap();
    review::add(&r, "t1", Verdict::Comment, "nice").unwrap();
    locks::lock_cmd(&r, vec!["a.txt".into()], Some("mine".into())).unwrap();
    marks::log(&r, "prod", "out").unwrap();
    w.nowhere(&t);
}

#[test]
fn a_failure_of_the_journal_reaches_the_caller() {
    let w = World::new();
    w.write("c.txt", token());
    // the old call that only told of it in its answer still does, and publishes nothing
    let off = Repo::open(&w.dir, Options { journal_push: Some(JournalPush::All), ..opts() }).unwrap();
    off.journal_record(snapshot(&w)).unwrap();
    let r = w.with_journal(JournalPush::All);
    let before = w.state();
    let v = r.journal_push();
    assert_eq!((v["pushed"].as_bool(), v["safe"]["status"].as_str()), (Some(false), Some("findings")), "{v}");
    assert_eq!(w.state(), before);
    w.refused(|| journal::try_push_journals(&r));
}

// ---- what git generates ------------------------------------------------------------------------------------------

/// Two halves that are nothing by themselves; a merge puts them together.
const HALVES: [&str; 3] =
    ["title:\n\n\n  placeholder\n", "pass~word:\n\n\n  placeholder\n", "title:\n\n\n  hunter22x\n"];

impl World {
    /// Commit files on top of `from` without spruce; returns the commit. The worktree comes back to task `t1`.
    fn elsewhere(&self, from: &str, files: &[(&str, &str)]) -> String {
        self.git(&["switch", "-q", "--detach", from]);
        for (p, text) in files {
            self.write(p, text);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "elsewhere"]);
        let c = self.git(&["rev-parse", "HEAD"]);
        self.git(&["switch", "-q", "t1"]);
        c
    }

    fn move_main(&self, files: &[(&str, &str)]) -> String {
        self.git(&["fetch", "-q", "origin"]);
        let c = self.elsewhere("origin/main", files);
        self.git(&["push", "-q", "origin", &format!("{c}:refs/heads/main")]);
        c
    }

    /// `t1` with `files`, committed, pushed and ready, by someone without safe mode.
    fn finished(&self, files: &[(&str, &str)]) {
        for (p, text) in files {
            self.write(p, text);
        }
        branch::finish(&self.off(), Some("Do things".into())).unwrap();
    }

    fn halves(&self) {
        let off = self.off();
        self.move_main(&[("x.yml", HALVES[0])]);
        work::pull(&off, false, false).unwrap();
        self.move_main(&[("x.yml", &s(HALVES[1]))]);
        self.finished(&[("x.yml", HALVES[2])]);
    }
}

#[test]
fn a_merge_that_makes_a_secret() {
    let w = World::new();
    w.halves();
    let r = w.on();
    r.fetch().unwrap();
    for f in [
        &|| work::pull(&r, false, false).map(drop) as Result<(), Error>,
        &|| land(&r, "t1", &MergeOpts::default()).map(drop),
        &|| land(&r, "t1", &MergeOpts { dry_run: true, ..MergeOpts::default() }).map(drop),
        &|| {
            let since = w.git(&["merge-base", "t1", "origin/main"]);
            stack::replay(&r, &since, "origin/main", "t1", "main").map(drop)
        },
    ] as [&dyn Fn() -> Result<(), Error>; 4]
    {
        let e = w.refused_as(safe::BLOCKED, "hunter22x", f);
        assert_eq!(found(&e), [("x.yml".to_string(), "secret/assignment".to_string())]);
        assert_eq!(w.git(&["status", "--porcelain"]), "", "the files are as they were");
        assert!(!w.dir.join(".git/MERGE_HEAD").exists());
    }
    // asking what conflicts, or what changed between revisions, keeps nothing either
    let before = w.state();
    assert!(spruce_vcs_core::overlap::conflicts(&r, "t1", "origin/main").is_empty());
    assert_eq!(w.state(), before);
    // half of it gone: it merges
    w.finished(&[("x.yml", HALVES[0]), ("b.txt", "b\n")]);
    land(&r, "t1", &MergeOpts::default()).unwrap();
}

#[test]
fn a_pull_with_conflicts_and_their_resolution() {
    let w = World::new();
    w.finished(&[("a.txt", "mine\n")]);
    w.move_main(&[("a.txt", "theirs\n"), ("b.txt", "b\n")]);
    let r = w.on();
    let v = work::pull(&r, false, false).unwrap();
    assert!(v.data["conflicts"].as_array().is_some_and(|c| c.len() == 1), "{}", v.data);
    assert!(w.git(&["show", "HEAD:a.txt"]).contains("<<<<<<<"));
    assert_eq!(w.git(&["rev-list", "--parents", "-1", "HEAD"]).split(' ').count(), 3);
    // the same as git makes without safe mode
    let same = World::new();
    same.finished(&[("a.txt", "mine\n")]);
    same.move_main(&[("a.txt", "theirs\n"), ("b.txt", "b\n")]);
    work::pull(&same.off(), false, false).unwrap();
    assert_eq!(w.git(&["ls-files", "-s", "b.txt"]), same.git(&["ls-files", "-s", "b.txt"]));
    w.write("a.txt", format!("both {}\n", token()));
    w.refused(|| commit(&r));
    w.write("a.txt", "both\n");
    commit(&r).unwrap().unwrap();
}

/// What the last step of an operation would be refused for is asked before its first one.
#[test]
fn an_old_record_stops_what_would_end_with_a_change_of_it() {
    let bad = |w: &World| branch::desc(&w.off(), vec![format!("see {}", token())], None, false).unwrap();
    let names = |e: Error| found(&e).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
    let w = World::new();
    bad(&w);
    let r = w.on();
    w.write("m.txt", "m\n");
    assert_eq!(names(w.refused(|| branch::finish(&r, None))), ["description.md"]);
    // the record as it is stops only what writes it again
    commit(&r).unwrap().unwrap();
    branch::finish(&r, Some("Adds m".into())).unwrap();

    // conflicts are recorded, and so is their resolution
    let w = World::new();
    w.finished(&[("a.txt", "mine\n")]);
    bad(&w);
    w.move_main(&[("a.txt", "theirs\n")]);
    let r = w.on();
    r.fetch().unwrap();
    assert_eq!(names(w.refused(|| work::pull(&r, false, false))), ["description.md"]);
    assert_eq!(w.git(&["status", "--porcelain"]), "");
    work::pull(&w.off(), false, false).unwrap();
    w.write("a.txt", "both\n");
    w.refused(|| work::commit(&r, vec![], false, false));
    w.refused(|| work::resolve(&r, vec![]));
    branch::desc(&r, vec!["Fine".into()], None, false).unwrap();
    work::resolve(&r, vec![]).unwrap();

    // a stacked task follows its parent, or main once that has landed
    let w = World::new();
    w.finished(&[("one.txt", "1\n")]);
    branch::start_on(&w.off(), "Second", Some("t2".into()), false, None, Some("t1".into())).unwrap();
    bad(&w);
    w.git(&["switch", "-q", "t1"]);
    let r = w.on();
    for landed in [false, true] {
        w.finished(&[("one.txt", if landed { "3\n" } else { "2\n" })]);
        if landed {
            land(&w.off(), "t1", &MergeOpts::default()).unwrap();
        }
        w.git(&["switch", "-q", "t2"]);
        r.fetch().unwrap();
        assert_eq!(names(w.refused(|| work::pull(&r, false, false))), ["description.md"], "{landed}");
        assert_eq!(w.git(&["status", "--porcelain"]), "");
        if !landed {
            w.git(&["switch", "-q", "t1"]);
        }
    }
    branch::desc(&r, vec!["Fine".into()], None, false).unwrap();
    work::pull(&r, false, false).unwrap();
    assert_eq!(std::fs::read_to_string(w.dir.join("one.txt")).unwrap(), "3\n");
}

/// The second merge of a pull (main, after what others pushed to the branch) makes the secret: neither is made.
#[test]
fn a_pull_of_two_merges_is_made_whole_or_not_at_all() {
    let w = World::new();
    w.halves();
    let theirs = w.elsewhere("t1", &[("more.txt", "x\n")]);
    w.git(&["push", "-q", "origin", &format!("{theirs}:refs/heads/t1")]);
    let r = w.on();
    r.fetch().unwrap();
    // the first one moves the branch, or is a merge itself
    for own in [false, true] {
        if own {
            w.write("own.txt", "x\n");
            commit(&r).unwrap().unwrap();
        }
        let e = w.refused_as(safe::BLOCKED, "hunter22x", || work::pull(&r, false, false));
        assert_eq!(found(&e), [("x.yml".to_string(), "secret/assignment".to_string())]);
        assert_eq!(w.git(&["status", "--porcelain"]), "");
    }
    // on a stack it is the parent, or main once the parent has landed
    let stack = World::new();
    stack.finished(&[("x.yml", HALVES[0])]);
    branch::start_on(&stack.off(), "Second", Some("t2".into()), false, None, Some("t1".into())).unwrap();
    stack.finished(&[("x.yml", HALVES[2])]);
    let more = stack.elsewhere("t2", &[("more.txt", "x\n")]);
    stack.git(&["push", "-q", "origin", &format!("{more}:refs/heads/t2")]);
    stack.finished(&[("x.yml", &s(HALVES[1]))]);
    stack.git(&["switch", "-q", "t2"]);
    let on = stack.on();
    for landed in [false, true] {
        if landed {
            land(&stack.off(), "t1", &MergeOpts::default()).unwrap();
        }
        on.fetch().unwrap();
        let e = stack.refused_as(safe::BLOCKED, "hunter22x", || work::pull(&on, false, false));
        assert_eq!(found(&e), [("x.yml".to_string(), "secret/assignment".to_string())], "{landed}");
    }
    // someone else merged main already: what they published comes in as it is
    let main = w.git(&["rev-parse", "origin/main"]);
    w.git(&["reset", "-q", "--hard", &theirs]);
    w.git(&["merge", "-q", "--no-edit", &main]);
    w.git(&["push", "-q", "origin", "t1"]);
    w.git(&["reset", "-q", "--hard", &theirs]);
    let v = work::pull(&w.on(), false, false).unwrap();
    assert_eq!(v.data["merged"], json!(["branch"]));
    // clean ones are both made
    let w = World::new();
    let theirs = w.elsewhere("t1", &[("more.txt", "x\n")]);
    w.git(&["push", "-q", "origin", &format!("{theirs}:refs/heads/t1")]);
    w.move_main(&[("b.txt", "b\n")]);
    let v = work::pull(&w.on(), false, false).unwrap();
    assert_eq!(v.data["merged"], json!(["branch", "main"]));
}

/// Main brought into a task by itself, at the end of an agent's turn and after a landing: a merge and a push. What
/// either would be refused for leaves the task as it was, and the caller hears of it.
#[test]
fn an_automatic_pull_is_made_whole_or_not_at_all() {
    let refused = |w: &World, r: &Repo, hidden: &str| {
        let before = w.state();
        let (pulled, e) = autopull::end_of_turn(r).unwrap();
        let e = e.expect("the caller hears of it");
        silent(&e, hidden);
        let Pulled::Skipped { reason, message, extra } = pulled else { panic!("made, then refused: {e:?}") };
        assert_eq!((reason, &message, &extra), (safe::BLOCKED, &e.message, &e.data));
        assert_eq!(w.state(), before, "{}", e.message);
        assert_eq!(w.git(&["status", "--porcelain"]), "");
        assert!(!w.dir.join(".git/MERGE_HEAD").exists());
        found(&e)
    };
    let done = |r: &Repo| match autopull::end_of_turn(r) {
        Some((Pulled::Done { head, pushed, note, .. }, None)) => (head, pushed, note),
        other => panic!("not pulled: {:?}", other.map(|(_, e)| e)),
    };
    let ready = |w: &World| meta::read(&w.off().git, "t1").unwrap().is_some_and(|(m, _)| meta::is_ready(&w.off(), &m));

    // the merge makes a secret
    let w = World::new();
    w.halves();
    assert_eq!(refused(&w, &w.on(), "hunter22x"), [("x.yml".to_string(), "secret/assignment".to_string())]);

    // the push takes the record of a ready task along, and that is from before safe mode
    let bad = |w: &World| branch::desc(&w.off(), vec![format!("see {}", token())], None, false).unwrap();
    let w = World::new();
    w.finished(&[("one.txt", "1\n")]);
    bad(&w);
    assert!(ready(&w));
    w.move_main(&[("b.txt", "b\n")]);
    let r = w.on();
    assert_eq!(refused(&w, &r, &token())[0].0, "description.md");
    // the same after a landing: that is done, and says what was left alone
    branch::start(&w.off(), vec!["Other".into()], Some("other".into()), false, None).unwrap();
    w.finished(&[("c.txt", "c\n")]);
    w.git(&["switch", "-q", "t1"]);
    let head = w.git(&["rev-parse", "t1"]);
    let report = land(&r, "other", &MergeOpts::default()).unwrap().auto_pull;
    let said = &report["skipped"][0];
    assert_eq!((&said["branch"], &said["reason"]), (&json!("t1"), &json!(safe::BLOCKED)), "{report}");
    assert!(!report.to_string().contains(&token()));
    assert_eq!(w.git(&["rev-parse", "t1"]), head);
    // a task that is not ready keeps its record: it is brought up to date
    w.write("two.txt", "2\n");
    work::commit(&r, vec![], true, false).unwrap();
    assert!(!ready(&w));
    let (head, pushed, note) = done(&r);
    assert_eq!((pushed, note, git(&w.remote, &["rev-parse", "t1"])), (true, None, head));
    // a clean one stays ready
    branch::finish(&r, Some("Fine".into())).unwrap();
    w.move_main(&[("d.txt", "d\n")]);
    assert!(done(&r).1 && ready(&w));
}

/// The remote changes after the push was asked about: main is merged in by then, and the refused push is not kept quiet.
#[cfg(unix)]
#[test]
fn a_push_refused_after_an_automatic_pull_is_told() {
    let w = World::new();
    // published without safe mode, and to be published again: once main is merged into the task here, a mock of the
    // remote's git drops the branch there
    hidden_history(&w);
    let script = w.tmp.join("upload-pack.sh");
    w.git(&["config", "remote.origin.uploadpack", &format!("sh '{}'", script.display())]);
    let next = |file: &str| {
        std::fs::write(&script, "exec git upload-pack \"$@\"\n").unwrap();
        w.git(&["push", "-q", "origin", "t1"]);
        let main = w.move_main(&[(file, "x\n")]);
        w.git(&["fetch", "-q", "origin"]);
        let git = "env -i PATH=\"$PATH\" git --git-dir";
        let (dir, remote) = (w.dir.join(".git"), &w.remote);
        let text = format!(
            "{git}='{}' merge-base --is-ancestor {main} t1 && {git}='{}' update-ref -d refs/heads/t1\n\
             exec git upload-pack \"$@\"\n",
            dir.display(),
            remote.display()
        );
        std::fs::write(&script, text).unwrap();
        main
    };
    let part = &token()[4..30];
    let main = next("b.txt");
    let (pulled, e) = autopull::end_of_turn(&w.on()).unwrap();
    let e = e.expect("the caller hears of it");
    silent(&e, &token());
    assert_eq!(found(&e), [("n.txt".to_string(), "secret/github-token".to_string())]);
    let Pulled::Done { head, pushed, note, .. } = pulled else { panic!("not made: {e:?}") };
    assert_eq!((pushed, note), (false, Some(format!("not pushed: {}", e.message))));
    assert_eq!(w.git(&["rev-parse", "t1^2", "t1"]), format!("{main}\n{head}"));
    // after a landing, in the text as in the JSON
    next("c.txt");
    let report = autopull::after_merge(&w.on(), "other");
    let v = &report.updated[0];
    assert_eq!((&v["pushed"], &v["reason"]), (&json!(false), &json!(safe::BLOCKED)), "{v}");
    assert!(report.human().contains("not pushed: safe mode refused the push"), "{}", report.human());
    assert!(!format!("{v} {}", report.human()).contains(part));
    assert!(!git(&w.remote, &["for-each-ref"]).contains("refs/heads/t1"));
}

/// A task no one has published yet goes out with the first thing that needs it there.
#[test]
fn a_task_is_not_published_for_what_is_refused() {
    let w = World::new();
    w.git(&["switch", "-q", "-c", "mine"]);
    let (r, say) = (w.on(), format!("about {}", token()));
    w.refused(|| locks::lock_cmd(&r, vec!["a.txt".into()], Some(say.clone())));
    // its record would be made of the summary it was started with
    w.git(&["config", "branch.mine.sprucesummary", &say]);
    w.write("m.txt", "m\n");
    w.refused(|| work::commit(&r, vec![], true, false));
    w.git(&["config", "branch.mine.sprucesummary", "Fine"]);
    work::commit(&r, vec![], true, false).unwrap();
    locks::lock_cmd(&r, vec!["a.txt".into()], Some("mine".into())).unwrap();
}

/// What a lock is asked for with is looked at before the table is: a text the table would not take is refused too, and
/// the path is not quoted as one that someone else holds.
#[test]
fn a_lock_is_looked_at_before_the_table() {
    let w = World::new();
    let r = w.on();
    let lock = |path: &str, reason: Option<String>| locks::lock_cmd(&r, vec![path.into()], reason);
    lock("dir", None).unwrap();
    w.refused(|| lock("dir", Some(format!("about {}", token()))));
    branch::start(&r, vec!["Second".into()], Some("t2".into()), false, None).unwrap();
    w.refused(|| lock(&format!("dir/{}", token()), None));
}

/// None of several tasks is closed for what stops a later one: here the table without its lock (a third task's old one
/// stays there).
#[test]
fn several_tasks_are_closed_or_none_is() {
    let w = World::new();
    let r = w.on();
    let close = |names: [&str; 2]| branch::close(&r, names.map(String::from).to_vec(), None);
    for (name, reason) in [("t2", None), ("t3", Some(format!("about {}", token())))] {
        branch::start(&w.off(), vec![name.into()], Some(name.into()), false, None).unwrap();
        locks::lock_cmd(&w.off(), vec![name.into()], reason).unwrap();
    }
    w.refused(|| close(["t1", "t2"]));
    locks::release(&w.off(), "t3");
    close(["t1", "t2"]).unwrap();
}

/// An operation of several steps asks about the remote as it is now: what someone else has written there since the last
/// fetch stops it before its first step too.
#[test]
fn what_others_wrote_since_the_last_fetch_counts() {
    let say = format!("about {}", token());
    let made = World::new();
    made.finished(&[("one.txt", "1\n")]);
    branch::start_on(&made.off(), "Second", Some("t2".into()), false, None, Some("t1".into())).unwrap();
    made.finished(&[("two.txt", "2\n")]);
    for what in ["close", "merge --stack", "lock"] {
        let w = made.copy();
        let elsewhere = w.tmp.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        copy(&w.dir, &elsewhere);
        let theirs = Repo::open(&elsewhere, opts()).unwrap();
        if what == "lock" {
            locks::lock_cmd(&theirs, vec!["b.txt".into()], Some(say.clone())).unwrap();
            // not published yet: that is its first step
            w.git(&["switch", "-q", "-c", "mine"]);
        } else {
            review::add(&theirs, "t2", Verdict::Comment, &say).unwrap();
        }
        // (the fetch brings their objects here: what counts is the remote)
        let there = || (objects(&w.remote), git(&w.remote, &["for-each-ref"]));
        let (before, r) = (there(), w.on());
        let done = match what {
            "close" => branch::close(&r, ["t1", "t2"].map(String::from).to_vec(), None),
            "lock" => locks::lock_cmd(&r, vec!["a.txt".into()], None),
            _ => merge::merge_stack(&r, "t2".into()),
        };
        let e = done.err().unwrap_or_else(|| panic!("{what}: not refused"));
        assert_eq!(e.slug, safe::BLOCKED, "{what}: {}", e.message);
        silent(&e, &token());
        assert!(there() == before, "{what}: something was done");
    }
}

#[test]
fn a_revert_and_an_undo_bring_nothing_back() {
    let w = World::new();
    let off = w.off();
    w.finished(&[("old.txt", &token())]);
    land(&off, "t1", &MergeOpts::default()).unwrap();
    branch::start(&off, vec!["Clean up".into()], Some("t2".into()), false, None).unwrap();
    std::fs::remove_file(w.dir.join("old.txt")).unwrap();
    branch::finish(&off, Some("Remove it".into())).unwrap();
    let removed = land(&off, "t2", &MergeOpts::default()).unwrap().commit.unwrap();
    let r = w.on();
    w.refused(|| spruce_vcs_core::ops::revert::revert(&r, removed.clone(), None));
    w.refused(|| r.op_undo(None, false));
}

#[test]
fn a_split_takes_only_clean_trees() {
    let w = World::new();
    w.write("x.txt", "x\n");
    w.write("y.txt", token());
    work::commit(&w.off(), vec![], true, false).unwrap();
    let r = w.on();
    w.refused(|| r.branch_split("t1", &["x.txt".into()], Some("t2"), "Move x"));
    let w = World::new();
    w.write("x.txt", "x\n");
    w.write("y.txt", "y\n");
    work::commit(&w.off(), vec![], true, false).unwrap();
    let r = w.on();
    w.refused(|| r.branch_split("t1", &["x.txt".into()], Some("t2"), &format!("Move {}", token())));
    r.branch_split("t1", &["x.txt".into()], Some("t2"), "Move x").unwrap();
    assert_eq!(w.git(&["diff", "--name-only", "origin/main", "t2"]), "x.txt");
}

#[test]
fn the_lock_driver_on_a_bare_git_dir_keeps_no_objects() {
    let w = World::new();
    w.halves();
    let (ours, theirs) = (w.git(&["rev-parse", "origin/main"]), w.git(&["rev-parse", "t1"]));
    let file = |n: &str, t: &str| {
        w.write(&format!("../{n}"), t);
        w.tmp.join(n)
    };
    let (o, a, b) = (file("o", "x v1 h1\n"), file("a", "x v1 h1\ny v1 h1\n"), file("b", "x v1 h1\nz v1 h1\n"));
    let env = |safe: bool| -> Vec<(String, String)> {
        let sides = [(lockmerge::OURS_ENV, &ours), (lockmerge::THEIRS_ENV, &theirs)];
        let mut env: Vec<_> = sides.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        env.extend(safe.then(|| (safe::ENV.to_string(), "1".to_string())));
        env
    };
    let before = objects(&w.dir);
    lockmerge::merge_at(Some(&w.dir.join(".git")), &o, &a, &b, "go.sum", &env(true)).unwrap();
    assert_eq!(objects(&w.dir), before);
    w.personal("safe = true\n");
    lockmerge::merge_at(Some(&w.dir.join(".git")), &o, &a, &b, "go.sum", &env(false)).unwrap();
    assert_eq!(objects(&w.dir), before);
}

// ---- publication -------------------------------------------------------------------------------------------------

/// `t1` with a commit that has a secret and one that takes it out: the tip is clean.
fn hidden_history(w: &World) {
    let off = w.off();
    w.write("n.txt", token());
    commit(&off).unwrap().unwrap();
    std::fs::remove_file(w.dir.join("n.txt")).unwrap();
    w.write("m.txt", "m\n");
    commit(&off).unwrap().unwrap();
}

#[test]
fn a_secret_before_the_tip_stops_a_push_and_a_landing() {
    let w = World::new();
    hidden_history(&w);
    let r = w.on();
    // no commit of a push that would be refused
    w.write("next.txt", "x\n");
    for f in [
        &|| work::push(&r, false).map(drop) as Result<(), Error>,
        &|| work::commit(&r, vec![], true, false).map(drop),
        &|| branch::finish(&r, None).map(drop),
    ] as [&dyn Fn() -> Result<(), Error>; 3]
    {
        let e = w.refused(f);
        let f = &e.data["safe"]["findings"][0];
        assert_eq!(
            (f["path"].as_str(), f["revision"].as_str()),
            (Some("n.txt"), Some(&*w.git(&["rev-parse", "HEAD^"])))
        );
        assert!(f["remediation"].as_str().unwrap().contains("revoke"));
    }
    std::fs::remove_file(w.dir.join("next.txt")).unwrap();
    // published by someone else: more can be pushed on top, but it does not land
    work::push(&w.off(), false).unwrap();
    w.write("next.txt", "x\n");
    work::commit(&r, vec![], true, false).unwrap();
    branch::finish(&r, Some("Done".into())).unwrap();
    for o in [MergeOpts::default(), MergeOpts { dry_run: true, ..Default::default() }] {
        assert_eq!(found(&w.refused(|| land(&r, "t1", &o)))[0].0, "n.txt");
    }
    // main as a local branch, nothing on the network
    w.git(&["branch", "main", "origin/main"]);
    let local = |o: Options| Repo::open(&w.dir, Options { main: Some(Main::Local("main".into())), ..o }).unwrap();
    let here = MergeOpts { local_only: true, ..MergeOpts::default() };
    let l = local(opts().safe());
    w.refused(|| land(&l, "t1", &here));
}

#[test]
fn clean_work_goes_all_the_way() {
    let w = World::new();
    let r = w.with_journal(JournalPush::All);
    w.write("m.txt", "m\n");
    r.journal_record(snapshot(&w)).unwrap();
    branch::finish(&r, Some("Adds m".into())).unwrap();
    assert!(git(&w.remote, &["for-each-ref"]).contains("refs/spruce/journal/s1"));
    let m = land(&r, "t1", &MergeOpts::default()).unwrap();
    assert_eq!(git(&w.remote, &["rev-parse", "main"]), m.commit.unwrap());
    // and with main as a local branch
    let w = World::new();
    w.git(&["branch", "main", "origin/main"]);
    let r = Repo::open(&w.dir, Options { main: Some(Main::Local("main".into())), ..opts() }.safe()).unwrap();
    w.write("m.txt", "m\n");
    branch::finish(&r, Some("Adds m".into())).unwrap();
    let here = MergeOpts { local_only: true, ..MergeOpts::default() };
    let m = land(&r, "t1", &here).unwrap();
    assert_eq!(w.git(&["rev-parse", "main"]), m.commit.unwrap());
}

#[test]
fn one_bad_ref_stops_the_whole_set() {
    let w = World::new();
    let main = w.git(&["rev-parse", "origin/main"]);
    let r = w.on();
    let up = |dst: &str, src: &str| RefUpdate { src: Some(src.into()), dst: dst.into(), expect: None };
    let push = |ups: Vec<RefUpdate>| w.refused(|| r.push(&ups));
    let clean = w.elsewhere(&main, &[("fine.txt", "x\n")]);
    let dirty = w.elsewhere(&main, &[("bad.txt", &token())]);
    assert_eq!(found(&push(vec![up("refs/heads/one", &clean), up("refs/heads/two", &dirty)]))[0].0, "bad.txt");
    // through the second parent of a merge, with a clean tree of its own
    let tree = format!("{clean}^{{tree}}");
    let merged = w.git(&["commit-tree", &tree, "-p", &clean, "-p", &dirty, "-m", "merge"]);
    push(vec![up("refs/heads/m", &merged)]);
    // in a message, a tag, an author, a path, the name of the ref
    let said = w.git(&["commit-tree", &tree, "-p", &clean, "-m", &format!("fix\n\nuses {}", token())]);
    assert_eq!(found(&push(vec![up("refs/heads/m", &said)]))[0].0, "commit-message");
    w.git(&["tag", "-a", "v1", "-m", &token(), &clean]);
    push(vec![up("refs/heads/m", &w.git(&["rev-parse", "v1"]))]);
    let who = format!("user.name={}", token());
    let mut c = Command::new("git");
    c.current_dir(&w.dir).envs(isolated()).args(["-c", &who, "-c", "user.email=x@example.com"]);
    let by = c.args(["commit-tree", &tree, "-p", &clean, "-m", "x"]).output().unwrap();
    let by = String::from_utf8_lossy(&by.stdout).trim().to_string();
    assert_eq!(found(&push(vec![up("refs/heads/m", &by)]))[0].0, "commit-header");
    let named = w.elsewhere(&main, &[(&format!("dir/{}.txt", token()), "x\n")]);
    assert_eq!(found(&push(vec![up("refs/heads/m", &named)]))[0].0, "dir/[hidden]");
    push(vec![up(&format!("refs/heads/{}", token()), &clean)]);
    // no base in common: the whole history is looked at
    let root = w.git(&["commit-tree", &format!("{dirty}^{{tree}}"), "-m", "root"]);
    let next = w.git(&["commit-tree", &tree, "-p", &root, "-m", "next"]);
    push(vec![up("refs/heads/unrelated", &next)]);
    r.push(&[up("refs/heads/one", &clean)]).unwrap();
}

#[test]
fn history_that_is_not_here_is_not_clean() {
    let w = World::new();
    w.finished(&[("m.txt", "1\n")]);
    w.finished(&[("m.txt", "2\n")]);
    let hidden = token();
    // a shallow clone: what is pushed starts at the cut
    let shallow = w.tmp.join("shallow");
    let url = format!("file://{}", w.remote.display());
    git(&w.tmp, &["clone", "-q", "--depth", "1", "--branch", "t1", &url, "shallow"]);
    let r = Repo::open(&shallow, opts().safe()).unwrap();
    let a = r.safe_check(true).unwrap();
    assert_eq!(a.report.status(), Status::InspectionFailed);
    assert!(a.report.failures.iter().any(|f| f.reason.contains("shallow") && f.revision.is_some()));
    let up = |src: String| [RefUpdate { src: Some(src), dst: "refs/heads/new".into(), expect: None }];
    let before = (objects(&w.remote), git(&w.remote, &["for-each-ref"]));
    let e = r.push(&up(git(&shallow, &["rev-parse", "HEAD"]))).unwrap_err();
    assert_eq!(e.slug, safe::NOT_INSPECTED);
    assert_eq!((objects(&w.remote), git(&w.remote, &["for-each-ref"])), before);
    // a missing object, in the store of a repository that is no partial clone
    w.write("gone.txt", "gone\n");
    let c = commit(&w.off()).unwrap().unwrap();
    let id = w.git(&["rev-parse", "HEAD:gone.txt"]);
    std::fs::remove_file(w.dir.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
    let r = w.on();
    let refs = git(&w.remote, &["for-each-ref"]);
    let e = r.push(&up(c)).unwrap_err();
    silent(&e, &hidden);
    assert_eq!(
        (e.slug.as_str(), e.data["safe"]["failures"][0]["what"].as_str()),
        (safe::NOT_INSPECTED, Some("gone.txt"))
    );
    assert_eq!(git(&w.remote, &["for-each-ref"]), refs);
    assert_eq!(r.safe_check(true).unwrap().report.status(), Status::InspectionFailed);
}

#[test]
fn a_stack_lands_whole_or_not_at_all() {
    let w = World::new();
    let off = w.off();
    w.finished(&[("one.txt", "1\n")]);
    branch::start_on(&off, "Second", Some("t2".into()), false, None, Some("t1".into())).unwrap();
    hidden_history(&w);
    branch::finish(&off, Some("Second".into())).unwrap();
    let r = w.on();
    w.refused(|| merge::merge_stack(&r, "t2".into()));
    // both clean: both land
    let w = World::new();
    let off = w.off();
    w.finished(&[("one.txt", "1\n")]);
    branch::start_on(&off, "Second", Some("t2".into()), false, None, Some("t1".into())).unwrap();
    w.finished(&[("two.txt", "2\n")]);
    merge::merge_stack(&w.on(), "t2".into()).unwrap();
    let files = git(&w.remote, &["ls-tree", "--name-only", "main"]);
    assert!(files.contains("one.txt") && files.contains("two.txt"));
}

#[test]
fn an_old_record_of_the_task_stops_the_landing() {
    let w = World::new();
    let off = w.off();
    w.finished(&[("one.txt", "1\n")]);
    branch::desc(&off, vec![format!("see {}", token())], None, false).unwrap();
    branch::desc(&off, vec!["clean now".into()], None, false).unwrap();
    let e = w.refused(|| land(&w.on(), "t1", &MergeOpts::default()));
    assert!(found(&e)[0].0.starts_with("description.md"), "{e:?}");
}

/// Escapes hide nothing in what is stored already, in the name of a member either.
#[test]
fn an_escaped_name_is_not_published_and_not_called_clean() {
    let w = World::new();
    w.write("name.json", format!("{{\"{}\": 1}}\n", escaped(&token())));
    commit(&w.off()).unwrap();
    let r = w.on();
    let e = w.refused(|| work::push(&r, false));
    assert_eq!(found(&e), [("name.json".to_string(), "secret/github-token".to_string())]);
    assert_eq!(e.data["safe"]["findings"][0]["line"], 1);
    assert_eq!(r.safe_check(true).unwrap().report.status(), Status::Findings);
}

/// What an old record says counts, not how TOML writes it down (a tab is `\t` there).
#[test]
fn an_old_record_is_published_as_it_reads() {
    let w = World::new();
    w.finished(&[("one.txt", "1\n")]);
    let say = s("machine example.com\tlogin me\tpass~word hunter22x");
    review::add(&w.off(), "t1", Verdict::Comment, &say).unwrap();
    let r = w.on();
    let record = w.git(&["rev-parse", "refs/spruce/branches/t1"]);
    let copy = [RefUpdate { src: Some(record), dst: "refs/spruce/branches/copy".into(), expect: None }];
    let hidden = "hunter22x";
    for e in [
        w.refused_as(safe::BLOCKED, hidden, || r.push(&copy)),
        w.refused_as(safe::BLOCKED, hidden, || land(&r, "t1", &MergeOpts::default())),
    ] {
        assert_eq!(found(&e), [("review.toml#comment[0].text".to_string(), "secret/assignment".to_string())]);
    }
    assert_eq!(r.safe_check(true).unwrap().report.status(), Status::Findings);
}

/// Main moves while the landing merges (a merge driver of the repository does it): the landing starts again on the
/// new main, and what it makes there is checked again.
#[cfg(unix)]
#[test]
fn a_landing_retried_on_a_new_main_is_checked_again() {
    for bad in [true, false] {
        let w = World::new();
        let off = w.off();
        w.move_main(&[("x.yml", HALVES[0]), ("race.x", "0\n")]);
        work::pull(&off, false, false).unwrap();
        w.finished(&[("x.yml", HALVES[2]), ("race.x", "0\nmine\n")]);
        w.move_main(&[("race.x", "theirs\n0\n")]);
        let next = if bad { s(HALVES[1]) } else { HALVES[1].replace("pass~word", "name") };
        w.git(&["fetch", "-q", "origin"]);
        let next = w.elsewhere("origin/main", &[("x.yml", &next)]);
        w.git(&["push", "-q", "origin", &format!("{next}:refs/heads/next")]);
        let (once, script) = (w.tmp.join("once"), w.tmp.join("driver.sh"));
        std::fs::write(
            &script,
            format!(
                "[ -e '{o}' ] || env -i PATH=\"$PATH\" git --git-dir='{r}' update-ref refs/heads/main {next}\necho x >> '{o}'\n",
                o = once.display(),
                r = w.remote.display()
            ),
        )
        .unwrap();
        w.git(&["config", "merge.race.driver", &format!("sh '{}'", script.display())]);
        w.write(".git/info/attributes", "*.x merge=race\n");
        let r = w.on();
        let main = || git(&w.remote, &["rev-parse", "main"]);
        let landed = land(&r, "t1", &MergeOpts::default());
        let tries = std::fs::read_to_string(&once).unwrap().lines().count();
        assert!(tries >= 2, "retried: {tries}");
        if bad {
            let e = landed.unwrap_err();
            assert_eq!(found(&e), [("x.yml".to_string(), "secret/assignment".to_string())]);
            silent(&e, "hunter22x");
            assert_eq!(main(), next);
        } else {
            let m = landed.unwrap();
            assert_eq!((m.main_before, main()), (next, m.commit.unwrap()));
        }
    }
}

/// The copies `journal.push = "metadata"` publishes are made for the push: refused at any step, there are none.
#[test]
fn metadata_copies_are_made_only_for_a_push_that_may_go() {
    let step = |text: &str| Step {
        session: "a".into(),
        kind: "prompt".into(),
        summary: text.into(),
        data: json!({ "prompt": text }),
        ..Step::default()
    };
    // what is not published stops nothing: the text of a step, a copy with text that an older spruce made
    let w = World::new();
    w.off().journal_record(step("about zebra-7 now")).unwrap();
    let old = w.git(&["rev-parse", "refs/spruce/journal/a"]);
    w.git(&["update-ref", "refs/spruce/journal-meta/a", &old]);
    w.personal(CODENAME);
    let r = w.with_journal(JournalPush::Metadata);
    assert_eq!(journal::try_push_journals(&r).unwrap()["pushed"], true);
    let there =
        git(&w.remote, &["for-each-ref", "--format=%(refname)", "refs/spruce/journal", "refs/spruce/journal-meta"]);
    assert!(there.starts_with("refs/spruce/journal-meta/session-") && there.lines().count() == 1, "{there}");
    assert!(!git(&w.remote, &["cat-file", "-p", &format!("{there}:event.json")]).contains("zebra"));
    assert!(!objects(&w.remote).iter().any(|o| o.starts_with(&old)), "the old copy did not go along");

    // something else that goes with it does: the history of a landing, its message
    let w = World::new();
    w.off().journal_record(step("clean")).unwrap();
    w.finished(&[("m.txt", "m\n")]);
    let r = w.with_journal(JournalPush::Metadata);
    let by = MergeOpts { trailers: vec![("Note".into(), token())], ..MergeOpts::default() };
    w.refused(|| land(&r, "t1", &by));
    // the same for the branch of a pull request on another remote, looked at last
    let w = World::new();
    w.off().journal_record(step("clean")).unwrap();
    w.write("old.txt", token());
    commit(&w.off()).unwrap();
    w.finished(&[("old.txt", "clean\n")]);
    let other = w.tmp.join("other.git");
    git(&w.tmp, &["init", "-q", "--bare", other.to_str().unwrap()]);
    w.git(&["remote", "add", "up", other.to_str().unwrap()]);
    let (mut m, old) = spruce_vcs_core::meta::read(&w.off().git, "t1").unwrap().unwrap();
    m.pr = Some(
        serde_json::from_value(json!({ "repo": "o/n", "number": 7, "url": "https://github.com/o/n/pull/7",
        "host": "github.com", "author": "me", "remote": "up", "head_branch": "t1" }))
        .unwrap(),
    );
    let off = w.off();
    let c = spruce_vcs_core::meta::write(&off.git, &m, &[old.clone(), m.head.clone()], "pr").unwrap();
    let up = RefUpdate { src: Some(c), dst: spruce_vcs_core::meta::meta_ref("t1"), expect: Some(old) };
    off.push(&[up]).unwrap();
    let r = w.with_journal(JournalPush::Metadata);
    w.refused(|| work::push(&r, false));
    w.write("next.txt", "x\n");
    w.refused(|| work::commit(&r, vec![], true, false));
    assert_eq!(w.git(&["for-each-ref", "refs/spruce/journal-meta", "refs/spruce/public"]), "");

    // clean, they are made and sent
    let w = World::new();
    w.on().journal_record(step("clean")).unwrap();
    let r = w.with_journal(JournalPush::Metadata);
    // (not for a look at them before a commit that is then refused)
    w.write("bad.txt", token());
    w.refused(|| work::commit(&r, vec![], true, false));
    std::fs::remove_file(w.dir.join("bad.txt")).unwrap();
    assert_eq!(journal::try_push_journals(&r).unwrap()["pushed"], true);
    r.journal_record(step("clean again")).unwrap();
    assert_eq!(work::push(&r, false).unwrap().data["journal"]["pushed"], true);
    let tip = |d: &Path, under: &str| git(d, &["for-each-ref", "--format=%(objectname)", under]);
    let there = tip(&w.remote, "refs/spruce/journal-meta/");
    assert_eq!(tip(&w.dir, "refs/spruce/public/journal/"), there);
    assert_eq!(git(&w.remote, &["rev-list", "--count", &there]), "2");
}

#[test]
fn journals_are_published_whole_or_not_at_all() {
    for mode in [JournalPush::All, JournalPush::Metadata] {
        let w = World::new();
        let off = w.off();
        // `a` is clean, `b` holds a secret redaction does not know (one of this project's own rules)
        let step = |s: &str, text: &str| Step {
            session: s.into(),
            kind: "prompt".into(),
            summary: text.into(),
            data: json!({ "prompt": text }),
            ..Step::default()
        };
        off.journal_record(step("a", "clean")).unwrap();
        off.journal_record(step("b", "about zebra-7 now")).unwrap();
        off.journal_record(step("b", "clean again")).unwrap();
        w.personal("safe = true\n[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n");
        let r = w.with_journal(mode);
        if mode == JournalPush::Metadata {
            // (the copies have no text: nothing in them to refuse, and both go)
            assert_eq!(journal::try_push_journals(&r).unwrap()["sessions"], 2);
            assert_eq!(git(&w.remote, &["for-each-ref", "refs/spruce/journal-meta"]).lines().count(), 2);
            continue;
        }
        let e = w.refused_as(safe::BLOCKED, "about zebra-7 now", || journal::try_push_journals(&r));
        assert!(found(&e).iter().all(|(_, rule)| rule == "custom/codename"), "{e:?}");
        // the same from a landing or a push of the code: they go together
        w.write("m.txt", "m\n");
        commit(&w.off_or_on()).unwrap().unwrap();
        w.refused_as(safe::BLOCKED, "about zebra-7 now", || work::push(&r, false));
        w.write("next.txt", "x\n");
        w.refused_as(safe::BLOCKED, "about zebra-7 now", || work::commit(&r, vec![], true, false));
        w.refused_as(safe::BLOCKED, "about zebra-7 now", || branch::finish(&r, Some("Done".into())));
        w.git(&["update-ref", "-d", "refs/spruce/journal/b"]);
        assert_eq!(journal::try_push_journals(&r).unwrap()["pushed"], true);
        assert!(git(&w.remote, &["for-each-ref"]).contains("/a"));
    }
}

/// Epoch ms.
fn in_days(n: i64) -> i64 {
    chrono::Utc::now().timestamp_millis() + n * 86_400_000
}

#[test]
fn pruning_deletes_and_publishes_nothing() {
    let w = World::new();
    let off = Repo::open(&w.dir, Options { journal_push: Some(JournalPush::All), ..opts() }).unwrap();
    w.write("c.txt", token());
    // an old session of a finished task, with a secret, on the remote
    off.journal_record(Step { time: Some("2020-01-01T00:00:00Z".into()), ..snapshot(&w) }).unwrap();
    assert_eq!(off.journal_push()["pushed"], true);
    branch::close(&off, vec!["t1".into()], None).unwrap();
    let r = w.with_journal(JournalPush::All);
    let (before, remote) = (objects(&w.dir), objects(&w.remote));
    // (the age counts from the end of its task)
    let out = spruce_vcs_core::journal_prune::prune_source_at(&r, None, Some("30d".into()), false, true, in_days(31));
    let out = out.unwrap();
    assert_eq!(out.data["pruned"].as_array().unwrap().len(), 1, "{}", out.data);
    assert!(!git(&w.remote, &["for-each-ref"]).contains("refs/spruce/journal/"));
    assert!(!w.git(&["for-each-ref"]).contains("refs/spruce/journal/"));
    // all that is written is what stays of it: two files, their folder and the commit
    let new = |now: BTreeSet<String>, before: &BTreeSet<String>| now.difference(before).count();
    assert_eq!((new(objects(&w.dir), &before), new(objects(&w.remote), &remote)), (4, 4));
    let summaries = git(&w.remote, &["for-each-ref", "--format=%(refname)", "refs/spruce/summaries"]);
    assert_eq!(summaries.trim(), "refs/spruce/summaries/journal");
    let said = git(&w.remote, &["grep", "-a", "-h", "", "refs/spruce/summaries/journal"]);
    assert!(said.contains("t1") && !said.contains(&token()), "{said}");
}

// ---- a slot of CM ------------------------------------------------------------------------------------------------

#[test]
fn slot_reuse_is_checked() {
    // decided from the files, and through git (a config from the environment is more than the files say)
    for by_files in [true, false] {
        let w = World::new();
        w.git(&["branch", "main", "origin/main"]);
        let slot_dir = w.tmp.join("slots/0");
        w.git(&["worktree", "add", "-q", "--detach", slot_dir.to_str().unwrap(), "main"]);
        let req = |description: &str, start: &str, safe: bool| {
            let mut git_env = if safe { opts().safe().git_env } else { isolated() };
            git_env.retain(|(k, _)| !by_files || !(k.contains("COUNT") || k.contains("KEY") || k.contains("VALUE")));
            slot::Reuse {
                slot: slot_dir.clone(),
                branch: "cm/x-01".into(),
                start: start.into(),
                description: description.into(),
                identity: opts().identity,
                git_env,
                ..slot::Reuse::default()
            }
        };
        let say = format!("about {}", token());
        w.refused(|| slot::reuse(&req(&say, "main", true)));
        // a start with a secret on the way
        let bad = w.elsewhere("main", &[("bad.txt", &token())]);
        w.refused(|| slot::reuse(&req("fine", &bad, true)));
        // the personal config is enough; a broken config of the slot, about to be replaced, neither stops it nor
        // turns safe mode off
        w.personal("safe = true\n");
        w.refused(|| slot::reuse(&req(&say, "main", false)));
        w.personal("");
        write(&slot_dir, ".spruce/config.toml", format!("safe = {}", token()));
        w.refused(|| slot::reuse(&req(&say, "main", false)));
        let done = slot::reuse(&req("fine", "main", false)).unwrap();
        assert_eq!((done.record.is_some(), done.by_files), (true, by_files));
    }
}

// ---- journals kept beside the project's git database (`journal.mode`) --------------------------------------------

const PRIVATE: [&str; 2] = ["local", "remote"];
/// A rule of this project, for what no mask of the journal knows.
const CODENAME: &str = "safe = true\n[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n";

impl World {
    /// The repository `journal.mode = "remote"` sends to.
    fn journal_repository(&self) -> PathBuf {
        let dir = self.tmp.join("journals.git");
        if !dir.exists() {
            git(&self.tmp, &["init", "-q", "--bare", dir.to_str().unwrap()]);
        }
        dir
    }

    /// Journals go to a store beside the project's; `more`: what else the personal config says, before that.
    fn private(&self, mode: &str, more: &str) {
        let to = match mode {
            "remote" => format!("remote = \"{}\"\n", self.journal_repository().display()),
            _ => String::new(),
        };
        self.personal(&format!("{more}[journal]\nmode = \"{mode}\"\n{to}"));
    }

    /// The git database of `journal.mode = "remote"`.
    fn journal_store(&self) -> PathBuf {
        let all = std::fs::read_dir(self.dir.join(".git/spruce/journal-remotes")).unwrap();
        let mut dirs: Vec<PathBuf> = all.flatten().map(|e| e.path()).collect();
        assert_eq!(dirs.len(), 1, "{dirs:?}");
        dirs.remove(0)
    }

    /// Everything those stores and the journal repository hold, what is not finished yet and the snapshot indexes; not
    /// what a store has when it is new.
    fn stored(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let base = self.dir.join(".git/spruce");
        let new = ["made", "writers", "HEAD", "FETCH_HEAD", "config", "destination", "push-error", "fetch-error"];
        let holds = |p: &Path| {
            let parts: Vec<&str> = p.iter().map(|c| c.to_str().unwrap()).collect();
            match parts[..] {
                ["journal-local", what, ..] | ["journal-remotes", _, what, ..] => !new.contains(&what),
                [first, ..] => first == "tmp" || first.starts_with("snapshot-") || first.starts_with("quarantine-"),
                [] => false,
            }
        };
        let here = files(&base).into_iter().filter(|(p, _)| holds(p.strip_prefix(&base).unwrap()));
        here.chain(files(&self.journal_repository())).map(|(p, (bytes, _))| (p, bytes)).collect()
    }

    /// [`World::refused_as`], and the journals beside the project are as they were too.
    fn kept_out_as<T>(&self, hidden: &str, f: impl FnOnce() -> Result<T, Error>) -> Error {
        // (a journal that was only read is cached; `holds_nowhere` looks there too)
        let recorded = || -> BTreeMap<PathBuf, Vec<u8>> {
            self.stored().into_iter().filter(|(p, _)| !p.to_string_lossy().contains("/spruce/journal-cache/")).collect()
        };
        let before = recorded();
        let e = self.refused_as(safe::BLOCKED, hidden, f);
        let after = recorded();
        let changed = |a: &BTreeMap<_, _>, b: &BTreeMap<PathBuf, Vec<u8>>| -> Vec<PathBuf> {
            a.iter().filter(|(p, v)| b.get(*p) != Some(*v)).map(|(p, _): (&PathBuf, &Vec<u8>)| p.clone()).collect()
        };
        assert_eq!((changed(&after, &before), changed(&before, &after)), (vec![], vec![]), "{}", e.message);
        e
    }

    fn kept_out<T>(&self, f: impl FnOnce() -> Result<T, Error>) -> Error {
        self.kept_out_as(&token(), f)
    }

    /// Neither the project nor its remote nor any journal holds `text`, in an object or a file of a journal.
    fn holds_nowhere(&self, text: &str) {
        let holds = |b: &[u8]| b.windows(text.len()).any(|w| w == text.as_bytes());
        assert!(!self.stored().iter().any(|(p, b)| holds(b) || holds(p.to_str().unwrap().as_bytes())));
        let mut all = vec![self.dir.clone(), self.remote.clone(), self.journal_repository()];
        if self.dir.join(".git/spruce/journal-remotes").exists() {
            all.push(self.journal_store());
        }
        for d in all {
            let args = ["cat-file", "--batch-all-objects", "--batch"];
            let out = Command::new("git").current_dir(&d).args(args).envs(isolated()).output().unwrap();
            assert!(out.status.success() && !holds(&out.stdout), "{}", d.display());
        }
    }
}

#[test]
fn a_store_beside_the_project_takes_no_forbidden_snapshot() {
    for (mode, through_git) in PRIVATE.iter().flat_map(|m| [(m, false), (m, true)]) {
        let w = World::new();
        w.private(mode, "");
        let r = w.on();
        journal::force_git_reads(through_git);
        // the very first step is refused: there is nothing of it
        w.write("c.txt", token());
        assert_eq!(found(&w.kept_out(|| r.journal_record(snapshot(&w))))[0].0, "c.txt");
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        w.write("b.txt", "clean\n");
        r.journal_record(snapshot(&w)).unwrap();
        // the next one reuses the index of the one before: only what changed is read
        w.write("0-first.txt", "clean too\n");
        w.write("c.txt", token());
        assert_eq!(found(&w.kept_out(|| r.journal_record(snapshot(&w))))[0].0, "c.txt");
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        let e = r.journal_record(snapshot(&w)).unwrap();
        assert!(r.journal_diff("s1", e.seq).unwrap().diff.contains("+clean too"));
        // same size, same time, other bytes
        let time = std::fs::metadata(w.dir.join("b.txt")).unwrap().modified().unwrap();
        w.write("same.txt", "x".repeat(token().len()));
        r.journal_record(snapshot(&w)).unwrap();
        w.write("same.txt", token());
        let f = std::fs::File::options().write(true).open(w.dir.join("same.txt")).unwrap();
        f.set_modified(time).unwrap();
        w.kept_out(|| r.journal_record(snapshot(&w)));
        std::fs::remove_file(w.dir.join("same.txt")).unwrap();
        r.journal_record(snapshot(&w)).unwrap();
        w.holds_nowhere(&token());
        // what someone without safe mode recorded: this store alone has the content, and its index names it
        w.write("d.txt", token());
        w.off().journal_record(snapshot(&w)).unwrap();
        assert_eq!(found(&w.kept_out(|| r.journal_record(snapshot(&w))))[0].0, "d.txt");
        journal::force_git_reads(false);
    }
}

/// Clean files, and then an event that may not be written: the branch here has a name the caller did not give.
#[test]
fn a_step_refused_after_its_snapshot_leaves_nothing_of_it_in_any_store() {
    for (mode, through_git) in PRIVATE.iter().flat_map(|m| [(m, false), (m, true)]) {
        let w = World::new();
        w.private(mode, "");
        w.git(&["branch", "-m", "t1", &token()]);
        w.write("new.txt", "clean\n");
        let r = w.on();
        journal::force_git_reads(through_git);
        let e = w.kept_out(|| r.journal_record(snapshot(&w)));
        assert_eq!(found(&e), [("event.json#branch".to_string(), "secret/github-token".to_string())]);
        // the next step has the file, and the one after it finds nothing new
        w.git(&["branch", "-m", &token(), "t1"]);
        let one = r.journal_record(snapshot(&w)).unwrap();
        assert!(r.journal_diff("s1", one.seq).unwrap().diff.contains("+clean"));
        let two = r.journal_record(snapshot(&w)).unwrap();
        assert_eq!((two.tree, two.snapshot, two.changed), (one.tree, one.snapshot, false));
        // and in the middle of a session
        w.git(&["branch", "-m", "t1", &token()]);
        w.write("newer.txt", "clean as well\n");
        w.kept_out(|| r.journal_record(snapshot(&w)));
        w.git(&["branch", "-m", &token(), "t1"]);
        let three = r.journal_record(snapshot(&w)).unwrap();
        assert_eq!((three.seq, three.changed), (3, true));
        assert!(r.journal_diff("s1", 3).unwrap().diff.contains("+clean as well"));
        w.holds_nowhere(&token());
        journal::force_git_reads(false);
    }
}

#[test]
fn a_store_beside_the_project_takes_no_forbidden_record() {
    for mode in PRIVATE {
        let w = World::new();
        w.private(mode, "");
        let (r, t) = (w.on(), token());
        let say = format!("about {t} and more");
        let step = |data| Step { session: "s1".into(), kind: "tool".into(), data, ..Step::default() };
        r.journal_record(step(json!({ "n": 1 }))).unwrap();
        for data in [json!({ "input": { "command": say } }), json!({ "a": [{ "b": [t] }] }), json!({ &t: 1 })] {
            w.kept_out(|| r.journal_record(step(data)));
        }
        w.kept_out(|| r.journal_record(Step { summary: say.clone(), ..step(json!({})) }));
        w.kept_out(|| r.journal_record(Step { agent: Some(t.clone()), ..step(json!({})) }));
        w.kept_out(|| r.journal_record(Step { branch: Some(t.clone()), ..step(json!({})) }));
        w.kept_out(|| r.journal_record(Step { session: t.clone(), ..step(json!({})) }));
        let attach = |name: &str, bytes: &[u8]| {
            let mut rec = Rec::new("end", "", json!({}));
            rec.attach.push((name.into(), bytes.to_vec()));
            journal::record(&r, "s1", "x", rec)
        };
        let line = json!({ "message": { "content": say } }).to_string();
        w.kept_out(|| attach("transcript.jsonl", format!("{{}}\n{line}\n").as_bytes()));
        w.kept_out(|| attach(&t, b"x"));
        // a ready tree: copied from the project, which got it without safe mode
        w.write("c.txt", &t);
        commit(&w.off()).unwrap().unwrap();
        let by_tree = |t: &str| Step { tree: Some(t.into()), ..step(json!({})) };
        assert_eq!(found(&w.kept_out(|| r.journal_record(by_tree("HEAD"))))[0].0, "c.txt");
        // clean ones pass, one after the other
        attach("transcript.jsonl", b"{}\n").unwrap();
        r.journal_record(by_tree("origin/main")).unwrap();
        let last = r.journal_record(step(json!({ "out": "password=$PASSWORD" }))).unwrap();
        assert_eq!((last.seq, r.journal("s1").unwrap().len()), (4, 4));
        assert!(
            !w.stored()
                .iter()
                .any(|(p, b)| p.to_str().unwrap().contains(&t) || b.windows(t.len()).any(|x| x == t.as_bytes()))
        );
    }
}

/// What a journal took before there was safe mode comes back as files, and goes no further.
#[test]
fn an_old_journal_beside_the_project_brings_nothing_into_it() {
    for mode in PRIVATE {
        let w = World::new();
        w.private(mode, "");
        let off = w.off();
        w.write("c.txt", token());
        off.journal_record(snapshot(&w)).unwrap();
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        w.write("fine.txt", "fine\n");
        off.journal_record(snapshot(&w)).unwrap();
        let r = w.on();
        let fork = |name: &str, step| {
            let from = branch::Origin::Step { session: Some("s1".into()), step };
            branch::start_from(&r, "Fork", Some(name.into()), branch::Place::Nowhere, from)
        };
        assert_eq!(found(&w.kept_out(|| fork("f1", 1)))[0].0, "c.txt");
        fork("f2", 2).unwrap();
        assert_eq!(w.git(&["show", "f2:fine.txt"]), "fine");
        // in the working tree it is a file like any other
        let before = objects(&w.dir);
        let back = r.restore_step("s1", 1).unwrap();
        assert_eq!(std::fs::read_to_string(w.dir.join("c.txt")).unwrap(), token());
        assert!(!w.dir.join("fine.txt").exists());
        assert_eq!(objects(&w.dir), before);
        w.kept_out(|| commit(&r));
        w.kept_out(|| r.journal_record(snapshot(&w)));
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        r.restore_step(&back.undo_session, back.undo_step).unwrap();
        assert_eq!(std::fs::read_to_string(w.dir.join("fine.txt")).unwrap(), "fine\n");
    }
}

#[test]
fn a_journal_repository_gets_only_what_may_be_published() {
    let old = "about zebra-7 now";
    let step = |s: &str, text: &str| Step {
        session: s.into(),
        kind: "prompt".into(),
        summary: text.into(),
        data: json!({ "prompt": text }),
        ..Step::default()
    };
    for push in [JournalPush::All, JournalPush::Metadata] {
        let w = World::new();
        w.private("remote", "");
        let off = w.off();
        off.journal_record(step("a", "clean")).unwrap();
        off.journal_record(step("b", old)).unwrap();
        off.journal_record(step("b", "clean again")).unwrap();
        w.finished(&[("m.txt", "m\n")]);
        // the rule came later
        w.private("remote", CODENAME);
        let r = w.with_journal(push);
        if push == JournalPush::Metadata {
            // (the copies have no text: nothing in them to refuse)
            assert_eq!(journal::try_push_journals(&r).unwrap()["sessions"], 2);
            let there = git(&w.journal_repository(), &["for-each-ref", "--format=%(refname)"]);
            assert!(there.lines().all(|r| r.starts_with("refs/spruce/journal-meta/session-")), "{there}");
            assert_eq!(there.lines().count(), 2);
            continue;
        }
        let e = w.kept_out_as(old, || journal::try_push_journals(&r));
        assert!(found(&e).iter().all(|(_, rule)| rule == "custom/codename"), "{e:?}");
        let store = w.journal_store().file_name().unwrap().to_str().unwrap().to_string();
        assert!(e.message.contains(&format!(" in {store}:")), "says where: {}", e.message);
        assert_eq!(e.data["safe"]["findings"][0]["source"], json!(store));
        // the call that tells of it in its answer
        let v = r.journal_push();
        assert_eq!(
            (&v["pushed"], &v["pending"], &v["safe"]["status"]),
            (&json!(false), &json!(true), &json!("findings"))
        );
        let warned = r.take_journal_warnings();
        assert!(warned.len() == 1 && !format!("{v} {warned:?}").contains(old), "{warned:?}");
        assert!(!format!("{:?}", r.journal_sources()).contains(old));
        // the code waits for the journals that go with it: a landing, a push
        w.kept_out_as(old, || land(&r, "t1", &MergeOpts::default()));
        w.write("more.txt", "x\n");
        commit(&r).unwrap().unwrap();
        w.kept_out_as(old, || work::push(&r, false));
        w.write("next.txt", "x\n");
        w.kept_out_as(old, || work::commit(&r, vec![], true, false));
        // without that session, all of it goes where it should
        git(&w.journal_store(), &["update-ref", "-d", "refs/spruce/journal/b"]);
        assert_eq!(journal::try_push_journals(&r).unwrap()["pushed"], true);
        let refs = |d: &Path| git(d, &["for-each-ref", "--format=%(refname)"]);
        let there = refs(&w.journal_repository());
        assert!(there.ends_with("/a") && there.lines().count() == 1, "{there}");
        branch::finish(&r, Some("Done".into())).unwrap();
        land(&r, "t1", &MergeOpts::default()).unwrap();
        assert!(!refs(&w.remote).contains("journal") && !w.git(&["for-each-ref"]).contains("journal"));
    }
    // journals in files go nowhere: what an old one has does not stop the code
    let w = World::new();
    w.private("local", "");
    w.off().journal_record(step("b", old)).unwrap();
    w.finished(&[("m.txt", "m\n")]);
    w.private("local", CODENAME);
    land(&w.with_journal(JournalPush::All), "t1", &MergeOpts::default()).unwrap();
    assert!(!git(&w.remote, &["for-each-ref"]).contains("journal"));
}

#[test]
fn a_prune_beside_the_project_deletes_and_publishes_nothing() {
    for mode in PRIVATE {
        let w = World::new();
        w.private(mode, "");
        let off = Repo::open(&w.dir, Options { journal_push: Some(JournalPush::All), ..opts() }).unwrap();
        w.write("c.txt", token());
        let id = w.git(&["hash-object", "c.txt"]);
        off.journal_record(Step { time: Some("2020-01-01T00:00:00Z".into()), ..snapshot(&w) }).unwrap();
        assert_eq!(off.journal_push()["pushed"], mode == "remote");
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        w.write("fine.txt", "fine\n");
        let later = chrono::DateTime::from_timestamp_millis(in_days(10)).map(|t| t.to_rfc3339());
        off.journal_record(Step { session: "s2".into(), time: later, ..snapshot(&w) }).unwrap();
        branch::close(&off, vec!["t1".into()], None).unwrap();
        let r = w.with_journal(JournalPush::All);
        let before = w.state();
        let prune = |remote| {
            let age = Some("30d".into());
            spruce_vcs_core::journal_prune::prune_source_at(&r, None, age, false, remote, in_days(31)).unwrap()
        };
        assert_eq!(prune(mode == "remote").data["pruned"].as_array().unwrap().len(), 1);
        assert_eq!(w.state(), before);
        // the old one is gone with its contents, the new one is whole
        w.nowhere(&token());
        if mode == "remote" {
            assert!(!objects(&w.journal_store()).iter().any(|o| o.starts_with(&id)));
            let left = git(&w.journal_repository(), &["for-each-ref", "--format=%(refname)"]);
            assert_eq!(left.trim(), "refs/spruce/summaries/journal");
        }
        assert!(r.journal_diff("s2", 1).unwrap().diff.contains("+fine"));
    }
}

/// Ids of the other kind, in every store.
#[test]
fn a_repository_with_sha256_ids() {
    let t = tempfile::tempdir().unwrap();
    let tmp = t.path().canonicalize().unwrap();
    let (dir, remote) = (tmp.join("work"), tmp.join("remote.git"));
    let init = |d: &Path, more: &[&str]| {
        let args = [&["init", "-q", "-b", "main", "--object-format=sha256"], more, &[d.to_str().unwrap()]].concat();
        git(&tmp, &args)
    };
    init(&dir, &[]);
    init(&remote, &["--bare"]);
    init(&tmp.join("journals.git"), &["--bare"]);
    write(&dir, "a.txt", "a\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "start"]);
    git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&dir, &["push", "-q", "origin", "main"]);
    let w = World { _tmp: Some(t), _template: None, tmp, dir, remote };
    for (i, mode) in ["normal", "local", "remote"].iter().enumerate() {
        w.private(mode, "");
        let r = w.with_journal(JournalPush::All);
        let step = || Step { session: format!("s{i}"), ..snapshot(&w) };
        w.write("n.txt", format!("clean {i}\n"));
        r.journal_record(step()).unwrap();
        w.write("c.txt", token());
        assert_eq!(found(&w.kept_out(|| r.journal_record(step())))[0].0, "c.txt");
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        w.write("m.txt", "clean\n");
        let e = r.journal_record(step()).unwrap();
        assert_eq!((e.seq, e.tree.unwrap().len()), (2, 64));
        assert!(r.journal_diff(&format!("s{i}"), 2).unwrap().diff.contains("+clean"));
        r.restore_step(&format!("s{i}"), 1).unwrap();
        assert!(!w.dir.join("m.txt").exists());
        let pushed = journal::try_push_journals(&r).unwrap();
        assert_eq!(pushed["pushed"], *mode != "local", "{pushed}");
    }
    w.holds_nowhere(&token());
    let a = w.off().safe_check(true).unwrap();
    assert_eq!(a.report.lines(), Vec::<String>::new());
    // an old journal of each store is found
    for (i, mode) in ["normal", "local", "remote"].iter().enumerate() {
        w.private(mode, "");
        w.write("c.txt", token());
        w.off().journal_record(Step { session: format!("s{i}"), ..snapshot(&w) }).unwrap();
        std::fs::remove_file(w.dir.join("c.txt")).unwrap();
        let a = w.off().safe_check(true).unwrap();
        assert_eq!((a.report.findings.len(), a.report.failures.len()), (i + 1, 0), "{:?}", a.report);
        w.refused(|| w.on().safe_check(true).and_then(|a| a.out()));
    }
}

// ---- staging by git itself, aside --------------------------------------------------------------------------------

impl World {
    /// Safe mode through a git that runs `before` and `after` (shell, in the worktree) around its own `git add`.
    #[cfg(unix)]
    fn around_add(&self, before: &str, after: &str) -> Repo {
        use std::os::unix::fs::PermissionsExt;
        let (real, wrapper) = (spruce_vcs_core::git::program(), self.tmp.join("git-around-add"));
        let real = real.to_str().unwrap();
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in *\" add -A \"*) ;; *) exec '{real}' \"$@\";; esac\n\
             (cd '{dir}' && {before})\n'{real}' \"$@\"; code=$?\n(cd '{dir}' && {after})\nexit $code\n",
            dir = self.dir.display()
        );
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut r = self.on();
        r.git = r.git.clone().with_program(wrapper);
        r
    }

    /// Every file of the project, its worktree, its remote and its journals with bytes and times, but for spruce's own
    /// notes (what was found clean, which folders have no tracked file).
    fn every_file(&self) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
        let notes = self.dir.join(".git/spruce");
        let note = |p: &Path| {
            p.strip_prefix(&notes).is_ok_and(|p| {
                let first = p.iter().next().unwrap().to_str().unwrap();
                matches!(first, "safe" | "untracked-caches.json" | "path-rules-tracked.json")
                    || p.file_name().is_some_and(|n| ["made", "writers", "config", "HEAD"].iter().any(|x| n == *x))
            })
        };
        files(&self.tmp).into_iter().filter(|(p, _)| !note(p)).collect()
    }

    /// `f` is refused and not one file differs after it, but for `edited` (by someone else, meanwhile).
    fn untouched<T>(&self, slug: &str, edited: &[&str], f: impl FnOnce() -> Result<T, Error>) -> Error {
        self.same_after(slug, edited, |_| true, f)
    }

    /// [`World::untouched`]; `timed`: the files whose times count too.
    fn same_after<T>(
        &self,
        slug: &str,
        edited: &[&str],
        timed: impl Fn(&Path) -> bool,
        f: impl FnOnce() -> Result<T, Error>,
    ) -> Error {
        let before = self.every_file();
        let Err(e) = f() else { panic!("not refused") };
        assert_eq!(e.slug, slug, "{}", e.message);
        silent(&e, &token());
        let after = self.every_file();
        let paths: BTreeSet<&PathBuf> = before.keys().chain(after.keys()).collect();
        let same = |p: &Path| match (before.get(p), after.get(p)) {
            (Some(a), Some(b)) => a.0 == b.0 && (a.1 == b.1 || !timed(p)),
            _ => false,
        };
        let changed: Vec<&PathBuf> = paths.into_iter().filter(|p| !same(p)).collect();
        let edited: Vec<PathBuf> = edited.iter().map(|p| self.dir.join(p)).collect();
        assert_eq!(changed, edited.iter().collect::<Vec<_>>(), "{}", e.message);
        e
    }

    /// The blob at `path` of `rev`, byte for byte.
    fn stored_at(&self, rev: &str, path: &str) -> Vec<u8> {
        let args = ["cat-file", "blob", &format!("{rev}:{path}")];
        let out = Command::new("git").current_dir(&self.dir).args(args).envs(isolated()).output().unwrap();
        assert!(out.status.success(), "{rev}:{path}");
        out.stdout
    }
}

/// The same work with safe mode on and off gives the same trees.
#[test]
fn what_is_staged_aside_is_what_git_stages() {
    let (a, b) = (World::new(), World::new());
    let both = |what: &str, specs: &[&str], from: &str| {
        let specs: Vec<String> = specs.iter().map(|s| s.to_string()).collect();
        let trees = [(&a, opts().safe()), (&b, opts())].map(|(w, o)| {
            let r = Repo::open(&w.dir, Options { cwd: Some(w.dir.join(from)), ..o }).unwrap();
            work::commit_in(&r, &specs, false).unwrap().unwrap_or_else(|| panic!("{what}: nothing"));
            w.git(&["rev-parse", "HEAD^{tree}"])
        });
        assert_eq!(trees[0], trees[1], "{what}");
        assert_eq!(a.git(&["status", "--porcelain"]), b.git(&["status", "--porcelain"]), "{what}");
        assert_eq!(a.git(&["ls-files", "-s"]), b.git(&["ls-files", "-s"]), "{what}");
    };
    for w in [&a, &b] {
        w.write(".gitignore", "*.log\n");
        w.write(".gitattributes", "*.txt text\n*.id ident\n*.w working-tree-encoding=UTF-16LE-BOM\n*.n filter=none\n");
        for p in ["kept.log", "sub/one.txt", "sub/two.txt", "gone/x.txt", "staged.txt"] {
            w.write(p, "1\n");
        }
        w.git(&["add", "-f", "kept.log"]);
    }
    both("everything", &[], "");
    for w in [&a, &b] {
        w.write("kept.log", "tracked, and ignored\n");
        w.write("new.log", "ignored\n");
        w.write("staged.txt", "staged\n");
        w.git(&["add", "staged.txt"]);
        w.write("staged.txt", "changed since\n");
        w.write("sub/one.txt", "one\r\ntwo\r\n");
        w.write("sub/two.txt", "left alone\n");
        std::fs::remove_dir_all(w.dir.join("gone")).unwrap();
    }
    both("one file, as a folder names it, with what was staged", &["one.txt"], "sub");
    assert_eq!(a.stored_at("HEAD", "sub/one.txt"), b"one\ntwo\n");
    assert_eq!(a.stored_at("HEAD", "staged.txt"), b"staged\n");
    assert_eq!(a.stored_at("HEAD", "sub/two.txt"), b"1\n");
    both("a tracked file that is ignored", &["kept.log"], "");
    both("a folder that is gone", &["gone"], "");
    for w in [&a, &b] {
        w.write("v.id", "$Id: 0123 $\n");
        w.write("wide.w", utf16("text\n"));
        // a filter with no program is none
        w.write("x.n", "as it is\n");
    }
    both("the rest", &[], "");
    assert_eq!(a.stored_at("HEAD", "v.id"), b"$Id$\n");
    assert_eq!(a.stored_at("HEAD", "wide.w"), b"text\n");
    assert_eq!(a.stored_at("HEAD", "x.n"), b"as it is\n");
    // paths git does not take are git's to explain
    for spec in ["nowhere", "new.log"] {
        let (on, off) = (a.on(), b.off());
        let said = |r: &Repo| {
            let e = work::commit_in(r, &[spec.into()], false).unwrap_err();
            (e.slug.clone(), e.message.split_once(" -- ").unwrap().1.to_string())
        };
        assert_eq!(said(&on), said(&off));
    }
}

/// Named from a folder, a commit still takes the whole index, and looks at all of it by its paths from the root.
#[test]
fn a_commit_from_a_folder_is_of_the_whole_index() {
    let at = |w: &World, o: Options| Repo::open(&w.dir, Options { cwd: Some(w.dir.join("sub")), ..o }).unwrap();
    let (a, b) = (World::new(), World::new());
    let each = |f: &dyn Fn(&World)| [&a, &b].map(f);
    each(&|w| {
        w.write("sub/one.txt", "1\n");
        w.write("top.txt", "1\n");
        commit(&w.off()).unwrap().unwrap();
        // held by another task: files this one leaves alone, and one it does not have yet
        branch::start(&w.off(), vec!["Second".into()], Some("t2".into()), false, None).unwrap();
        locks::lock_cmd(&w.off(), vec!["a.txt".into(), "sub/held.txt".into()], None).unwrap();
        w.git(&["switch", "-q", "t1"]);
    });
    for (n, no_verify) in [true, false].into_iter().enumerate() {
        each(&|w| {
            w.write("top.txt", format!("staged {n}\n"));
            w.git(&["add", "top.txt"]);
            w.write("sub/one.txt", format!("changed {n}\n"));
            w.write(&format!("beside{n}.txt"), format!("beside {n}\n"));
        });
        let specs = ["one.txt".to_string(), format!("../beside{n}.txt")];
        let trees = [(&a, opts().safe()), (&b, opts())].map(|(w, o)| {
            work::commit_in(&at(w, o), &specs, no_verify).unwrap().unwrap();
            w.git(&["rev-parse", "HEAD^{tree}"])
        });
        assert_eq!(trees[0], trees[1]);
        assert_eq!(a.stored_at("HEAD", "top.txt"), format!("staged {n}\n").as_bytes());
        assert_eq!(a.git(&["status", "--porcelain"]), "");
        assert_eq!(work::commit_in(&at(&a, opts().safe()), &specs, no_verify).unwrap(), None, "nothing is left");
    }
    let r = at(&a, opts().safe());
    let of = |spec: &str| work::commit_in(&r, &[spec.into()], true);
    a.write("sub/held.txt", "x\n");
    a.untouched("locked", &[], || of("held.txt"));
    std::fs::remove_file(a.dir.join("sub/held.txt")).unwrap();
    // staged by git itself, outside the folder
    a.write("top.txt", token());
    a.git(&["add", "top.txt"]);
    a.write("sub/one.txt", "clean\n");
    let e = a.untouched(safe::BLOCKED, &[], || of("one.txt"));
    assert_eq!(found(&e), [("top.txt".to_string(), "secret/github-token".to_string())]);
    a.git(&["reset", "-q", "--hard"]);
    let ran = a.tmp.join("ran");
    a.git(&["config", "filter.up.clean", &format!("touch '{}'; cat", ran.display())]);
    a.write(".gitattributes", "/x.up filter=up\n/sub/y.up filter=up\n");
    for (spec, path) in [("../x.up", "x.up"), ("y.up", "sub/y.up")] {
        a.write(path, "clean\n");
        let e = a.untouched(safe::NOT_INSPECTED, &[], || of(spec));
        assert_eq!(e.data["safe"]["failures"][0]["what"], path);
    }
    assert!(!ran.exists(), "the program was run");
}

/// The side taken of a conflict, named from a folder: what is staged elsewhere is looked at too.
#[test]
fn a_side_taken_from_a_folder_leaves_nothing_unchecked() {
    let w = World::new();
    w.write("sub/a.txt", "base\n");
    commit(&w.off()).unwrap().unwrap();
    w.git(&["branch", "side"]);
    w.write("sub/a.txt", "ours\n");
    commit(&w.off()).unwrap().unwrap();
    w.git(&["switch", "-q", "side"]);
    w.write("sub/a.txt", "theirs\n");
    w.git(&["commit", "-qam", "theirs"]);
    w.git(&["switch", "-q", "t1"]);
    assert!(!try_git(&w.dir, &["merge", "-q", "side"]).0, "a conflict");
    w.write("top.txt", token());
    w.git(&["add", "top.txt"]);
    let r = Repo::open(&w.dir, Options { cwd: Some(w.dir.join("sub")), ..opts().safe() }).unwrap();
    let take = || work::conflict_take(&r, "a.txt".into(), false, true);
    let e = w.refused(take);
    assert_eq!(found(&e), [("top.txt".to_string(), "secret/github-token".to_string())]);
    w.git(&["rm", "-q", "--cached", "top.txt"]);
    take().unwrap();
    assert_eq!(w.git(&["ls-files", "-u"]), "");
    assert_eq!(w.git(&["show", ":sub/a.txt"]), "theirs");
}

/// Its object store cannot be named to git as another's: refused, with nothing made beside it.
#[cfg(unix)]
#[test]
fn a_path_with_a_line_break_is_refused() {
    let w = World::new();
    let at = w.tmp.join("odd");
    let dir = at.join("a\nb");
    std::fs::create_dir_all(&dir).unwrap();
    copy(&w.dir, &dir);
    write(&dir, "new.txt", "clean\n");
    let e = commit(&Repo::open(&dir, opts().safe()).unwrap()).unwrap_err();
    assert_eq!(e.slug, safe::NOT_INSPECTED);
    assert_eq!(std::fs::read_dir(at).unwrap().count(), 1);
}

/// Files outside the cone are behind folders of the index, which git reads from the store.
#[test]
fn a_sparse_index_loses_nothing() {
    let w = World::new();
    for p in ["in/a.txt", "out/deep/b.txt", "out/c.txt"] {
        w.write(p, "1\n");
    }
    commit(&w.off()).unwrap().unwrap();
    w.git(&["sparse-checkout", "set", "--cone", "--sparse-index", "in"]);
    assert!(w.git(&["ls-files", "--sparse"]).lines().any(|l| l == "out/"));
    w.write("in/a.txt", "2, and longer\n");
    w.write("out/deep/new.txt", "outside\n");
    journal::force_git_reads(true);
    let step = w.on().journal_record(snapshot(&w)).unwrap();
    journal::force_git_reads(false);
    commit(&w.on()).unwrap().unwrap();
    let names = w.git(&["ls-tree", "-r", "--name-only", "HEAD"]);
    for p in ["in/a.txt", "out/deep/b.txt", "out/c.txt", "out/deep/new.txt"] {
        assert!(names.lines().any(|l| l == p), "{p}: {names}");
    }
    assert_eq!(w.git(&["rev-parse", "HEAD^{tree}"]), step.tree.unwrap());
}

#[cfg(unix)]
#[test]
fn a_file_changed_while_git_stages_it() {
    let (t, plain) = (token(), "x".repeat(token().len()));
    let to = |text: &str| format!("printf '%s' {text} > late.txt");
    type Do = fn(&World, &Repo) -> Result<String, Error>;
    let commits: Do = |w, r| commit(r).map(|_| w.git(&["rev-parse", "HEAD"]));
    let snapshots: Do = |w, r| r.journal_record(snapshot(w)).map(|e| e.tree.unwrap());
    journal::force_git_reads(true);
    for run in [commits, snapshots] {
        // after git read it (the same size): the checked bytes are stored, and the edit stays
        let w = World::new();
        w.write("late.txt", &plain);
        let made = run(&w, &w.around_add("true", &to(&t))).unwrap();
        assert_eq!(w.stored_at(&made, "late.txt"), plain.as_bytes());
        assert_eq!(std::fs::read_to_string(w.dir.join("late.txt")).unwrap(), t);
        w.holds_nowhere(&t);
        // the next one sees it
        w.untouched(safe::BLOCKED, &[], || run(&w, &w.on()));
        // before git read it: what git read is what is looked at
        let w = World::new();
        w.write("late.txt", &plain);
        let r = w.around_add(&to(&t), "true");
        let e = w.untouched(safe::BLOCKED, &["late.txt"], || run(&w, &r));
        assert_eq!(found(&e), [("late.txt".to_string(), "secret/github-token".to_string())]);
        w.holds_nowhere(&t);
        // gone in between
        let w = World::new();
        w.write("late.txt", &plain);
        w.write("more.txt", "x\n");
        let made = run(&w, &w.around_add("rm late.txt", "true")).unwrap();
        assert!(!w.git(&["ls-tree", "-r", "--name-only", &made]).contains("late.txt"));
    }
    journal::force_git_reads(false);
}

/// Not one file differs, times included: no object looks newer than it is, nothing stays of what was staged aside.
#[cfg(unix)]
#[test]
fn a_refusal_leaves_every_file_as_it_was() {
    let w = World::new();
    w.write("dir/clean.txt", "clean\n");
    w.write("staged.txt", "staged\n");
    w.git(&["add", "staged.txt"]);
    // the store has these contents already, and one of them is forbidden
    w.write("c.txt", token());
    w.git(&["hash-object", "-w", "dir/clean.txt", "c.txt"]);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(1_000_000);
    for (p, _) in files(&w.dir.join(".git/objects")) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
    }
    let edit = || w.around_add("true", "echo mine >> dir/clean.txt; echo new > mine.txt");
    let own = ["dir/clean.txt", "mine.txt"];
    let r = edit();
    w.untouched(safe::BLOCKED, &own, || commit(&r));
    let r = w.on();
    w.untouched(safe::BLOCKED, &[], || commit(&r));
    w.untouched(safe::BLOCKED, &[], || work::commit_in(&r, &["c.txt".into()], true));
    // it would take the changes along
    let e = w.refused(|| revert::revert(&r, "origin/main".into(), None));
    assert_eq!(found(&e)[0].0, "c.txt");
    for through_git in [false, true] {
        journal::force_git_reads(through_git);
        w.untouched(safe::BLOCKED, &[], || r.journal_record(snapshot(&w)));
        assert_eq!(r.safe_check(false).unwrap().report.status(), Status::Findings);
        w.untouched(safe::BLOCKED, &[], || r.journal_record(snapshot(&w)));
    }
    journal::force_git_reads(false);
}

/// The snapshot is made and clean, the event of the step is not: in the project's store and in those beside it.
#[cfg(unix)]
#[test]
fn a_step_refused_after_its_snapshot_leaves_every_file_as_it_was() {
    journal::force_git_reads(true);
    for mode in ["normal", "local", "remote"] {
        let w = World::new();
        if mode != "normal" {
            w.private(mode, "");
        }
        w.write("new.txt", "clean\n");
        let r = w.around_add("true", "true");
        r.journal_record(snapshot(&w)).unwrap();
        w.write("new.txt", "clean, and changed\n");
        let edit = w.around_add("true", "echo mine > new.txt");
        // the event names the branch, which the caller did not give: it is looked at last
        w.git(&["branch", "-m", "t1", &token()]);
        // `git write-tree` gives a tree that the store has a new time; everything in it is checked by then
        let timed = |p: &Path| !p.iter().any(|c| c == "objects");
        let e = w.same_after(safe::BLOCKED, &["new.txt"], timed, || edit.journal_record(snapshot(&w)));
        assert_eq!(found(&e), [("event.json#branch".to_string(), "secret/github-token".to_string())]);
        w.same_after(safe::BLOCKED, &[], timed, || w.on().journal_record(snapshot(&w)));
        w.git(&["branch", "-m", &token(), "t1"]);
        let done = r.journal_record(snapshot(&w)).unwrap();
        assert!(r.journal_diff("s1", done.seq).unwrap().diff.contains("+mine"), "{mode}");
    }
    journal::force_git_reads(false);
}

/// A filter's program may keep what it is given: it is never started, whatever it is and whatever it is given.
#[cfg(unix)]
#[test]
fn programs_of_filters_are_never_run() {
    let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 12\n", sha256(b"payload"));
    for (name, key) in [("up", "clean"), ("lfs", "clean"), ("lfs", "process"), ("a b.C", "clean"), ("a=b", "clean")] {
        let w = World::new();
        w.write(".gitattributes", "*.up filter=up\n*.bin filter=lfs\n");
        let ext = if name == "lfs" { "bin" } else { "up" };
        // it keeps a copy, as git-lfs does, and says something else; without its payloads git-lfs would be a `tr` too
        let program = w.tmp.join("program");
        let kept = w.dir.join(".git/lfs/objects");
        let text = format!("#!/bin/sh\nmkdir -p '{0}'\ntee '{0}'/$$ | tr a-z A-Z\n", kept.display());
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        w.git(&["config", &format!("filter.{name}.{key}"), &format!("'{}'", program.display())]);
        w.git(&["config", &format!("filter.{name}.required"), "true"]);
        if name.starts_with('a') {
            w.write("x.up", "that filter is for no file\n");
            let done = commit(&w.on());
            // git takes no option that would turn this one off
            assert_eq!(
                done.map(|c| c.is_some()).map_err(|e| e.slug.clone()),
                match name {
                    "a=b" => Err(safe::NOT_INSPECTED.to_string()),
                    _ => Ok(true),
                }
            );
            assert!(!kept.exists());
            continue;
        }
        let r = w.on();
        commit(&r).unwrap().unwrap();
        let file = format!("x.{ext}");
        for text in ["clean\n".to_string(), token(), format!("{pointer}more\n")] {
            w.write(&file, &text);
            let e = w.untouched(safe::NOT_INSPECTED, &[], || commit(&r));
            assert_eq!(e.data["safe"]["failures"][0]["what"], file.as_str());
            for through_git in [false, true] {
                journal::force_git_reads(through_git);
                w.untouched(safe::NOT_INSPECTED, &[], || r.journal_record(snapshot(&w)));
            }
            journal::force_git_reads(false);
            let a = r.safe_check(false).unwrap();
            assert_eq!(a.report.status(), Status::InspectionFailed);
            // a file that git cannot take makes git list what is left, which compares contents
            w.write("closed.txt", "x\n");
            std::fs::set_permissions(w.dir.join("closed.txt"), std::os::unix::fs::PermissionsExt::from_mode(0o0))
                .unwrap();
            w.refused_as(safe::NOT_INSPECTED, &token(), || commit(&r));
            std::fs::remove_file(w.dir.join("closed.txt")).unwrap();
            assert!(!kept.exists(), "the program was run");
        }
        // the other files go on
        w.write("other.txt", "x\n");
        work::commit_in(&r, &["other.txt".into()], false).unwrap().unwrap();
        // a pointer where the file would be is what git-lfs stores: nothing has to be run for it
        w.write(&file, &pointer);
        if name == "lfs" {
            commit(&r).unwrap().unwrap();
            assert_eq!(w.stored_at("HEAD", &file), pointer.as_bytes());
            let step = r.journal_record(snapshot(&w)).unwrap();
            assert_eq!(w.stored_at(&step.tree.unwrap(), &file), pointer.as_bytes());
        } else {
            w.untouched(safe::NOT_INSPECTED, &[], || commit(&r));
        }
        assert!(!kept.exists(), "the program was run");
    }
}

// ---- audits ------------------------------------------------------------------------------------------------------

/// Every file of a folder with its bytes and times.
fn files(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut all = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            } else {
                let time = e.metadata().unwrap().modified().unwrap();
                all.insert(e.path(), (std::fs::read(e.path()).unwrap_or_default(), time));
            }
        }
    }
    all
}

#[test]
fn an_audit_covers_every_ref_and_changes_nothing() {
    let w = World::new();
    let r = w.off();
    let main = w.git(&["rev-parse", "origin/main"]);
    let check = |history: bool| {
        let before = files(&w.tmp);
        let a = r.safe_check(history).unwrap();
        let after = files(&w.tmp);
        let changed: Vec<_> = after.iter().filter(|(p, f)| before.get(*p) != Some(f)).map(|(p, _)| p).collect();
        assert!(changed.is_empty() && after.len() == before.len(), "changed: {changed:?}");
        let said = format!("{} {:?}", a.json(), a.out().map(|o| o.human).map_err(|e| e.message.clone()));
        assert!(!said.contains(&token()), "{said}");
        a
    };
    assert_eq!((check(false).report.status(), check(true).report.status()), (Status::Clean, Status::Clean));
    let bad = w.elsewhere(&main, &[("bad.txt", &token())]);
    let gone = w.git(&["commit-tree", &format!("{main}^{{tree}}"), "-p", &bad, "-m", "taken out"]);
    // a commit no ref names is nobody's history
    assert_eq!(check(true).report.status(), Status::Clean);
    let places = ["refs/heads/b", "refs/tags/v1", "refs/remotes/origin/b", "refs/spruce/journal/x", "refs/marks/m"];
    for name in places {
        w.git(&["update-ref", name, &gone]);
        let a = check(true);
        let f = &a.report.findings[0];
        assert_eq!(
            (a.report.status(), f.path.as_deref(), f.revision.as_deref()),
            (Status::Findings, Some("bad.txt"), Some(&*bad)),
            "{name}"
        );
        w.git(&["update-ref", "-d", name]);
    }
    w.git(&["switch", "-q", "--detach", &gone]);
    assert_eq!(check(true).report.status(), Status::Findings, "a detached HEAD");
    w.git(&["switch", "-q", "t1"]);
    w.git(&["tag", "-a", "v2", "-m", &token(), &main]);
    assert_eq!(check(true).report.findings[0].record.as_deref(), Some("commit-message"));
    w.git(&["tag", "-d", "v2"]);
    // the worktree: what a commit takes, what is staged, what a mark hides from git
    w.write("staged.txt", token());
    w.git(&["add", "staged.txt"]);
    w.write("staged.txt", "clean\n");
    w.write("new.txt", token());
    w.write("a.txt", token());
    w.git(&["update-index", "--assume-unchanged", "a.txt"]);
    let a = check(false);
    let paths: BTreeSet<_> = a.report.findings.iter().filter_map(|f| f.path.clone()).collect();
    assert_eq!(paths, BTreeSet::from(["a.txt", "new.txt", "staged.txt"].map(String::from)));
    assert_eq!(check(true).report.status(), Status::Clean);
    // a ref that names nothing here
    w.write(".git/refs/heads/broken", format!("{}\n", "1".repeat(40)));
    assert_eq!(check(true).report.status(), Status::InspectionFailed);
}

/// The stores beside the project's git database, the active one and the others.
#[test]
fn an_audit_reads_every_journal() {
    let w = World::new();
    let check = || {
        let r = w.off();
        let before = files(&w.tmp);
        let a = r.safe_check(true).unwrap();
        let after = files(&w.tmp);
        let changed: Vec<_> = after.iter().filter(|(p, f)| before.get(*p) != Some(f)).map(|(p, _)| p).collect();
        assert!(changed.is_empty() && after.len() == before.len(), "changed: {changed:?}");
        let said = format!("{} {:?}", a.json(), a.out().map(|o| o.human).map_err(|e| e.message.clone()));
        assert!(!said.contains(&token()) && !said.contains("zebra-7"), "{said}");
        a
    };
    let refs = check().refs;
    let step = |session: &str| Step { session: session.into(), ..snapshot(&w) };
    let deep = "dir/deeper/c.txt";
    for mode in PRIVATE {
        w.private(mode, "");
        w.write("dir/fine.txt", format!("fine in {mode}\n"));
        let session = format!("fine-{mode}");
        w.off().journal_record(step(&session)).unwrap();
        let mut rec = Rec::new("end", "", json!({}));
        rec.attach.push(("transcript.jsonl".into(), b"{}\n".to_vec()));
        journal::record(&w.off(), &session, "x", rec).unwrap();
    }
    // clean: the ids in the messages of the snapshots are no secrets
    w.personal("");
    let a = check();
    assert_eq!((a.report.lines(), a.refs), (vec![], refs + 2));
    let mut snapshots = BTreeMap::new();
    for mode in PRIVATE {
        w.private(mode, "");
        w.write(deep, token());
        let e = w.off().journal_record(step(&format!("fine-{mode}"))).unwrap();
        snapshots.insert(mode, e.snapshot.unwrap());
        let named = Step { summary: "about zebra-7".into(), ..step(&format!("named-{mode}")) };
        w.off().journal_record(Step { worktree: None, ..named }).unwrap();
        std::fs::remove_file(w.dir.join(deep)).unwrap();
    }
    // none of them is the active one, and the rule for the name came later
    w.personal(&CODENAME.replace("safe = true\n", ""));
    let store = w.journal_store().file_name().unwrap().to_str().unwrap().to_string();
    let a = check();
    let file = |source: &str| {
        let mut of = a.report.findings.iter().filter(|f| f.source.as_deref() == Some(source));
        let f = of.clone().find(|f| f.path.is_some()).unwrap();
        assert!(of.any(|f| f.record.as_deref() == Some("event.json#summary") && f.rule == "custom/codename"));
        (f.path.clone().unwrap(), f.rule.clone(), f.revision.clone().unwrap())
    };
    let rule = "secret/github-token".to_string();
    assert_eq!(file("local"), (deep.into(), rule.clone(), "fine-local:3".into()));
    let (path, found, rev) = file(&store);
    assert_eq!((path, found), (deep.into(), rule));
    assert_eq!(git(&w.journal_store(), &["cat-file", "-t", &rev]), "commit");
    let lines = a.report.lines();
    assert!(lines.iter().any(|l| l.starts_with(&format!("{deep}:1 in local:fine-local:3: secret/"))), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with(&format!("{deep}:1 in {store}:{}: secret/", &rev[..10]))), "{lines:?}");

    // what cannot be read is not clean, whatever is missing: a file, a folder, a snapshot, an event, the store itself
    w.personal("");
    let base = w.dir.join(".git/spruce/journal-local");
    let part = |kind: &str, id: &str| base.join(kind).join(&id[..2]).join(&id[2..]);
    let snap = &snapshots["local"];
    let text = std::fs::read_to_string(part("snapshots", snap)).unwrap();
    let tree = text.lines().next().unwrap().strip_prefix("tree ").unwrap().to_string();
    let content = w.dir.join("content");
    std::fs::write(&content, "fine in local\n").unwrap();
    let id = w.git(&["hash-object", content.to_str().unwrap()]);
    std::fs::remove_file(content).unwrap();
    for lost in [
        part("files", &id),
        part("trees", &tree),
        part("snapshots", snap),
        base.join("sessions/fine-local/00000001/event.json"),
        base.join("made"),
        w.journal_store().join("destination"),
    ] {
        let bytes = std::fs::read(&lost).unwrap();
        for other in [None, Some(b"else".as_slice())] {
            match other {
                None => std::fs::remove_file(&lost).unwrap(),
                Some(b) => std::fs::write(&lost, b).unwrap(),
            }
            assert_eq!(check().report.status(), Status::InspectionFailed, "{} {other:?}", lost.display());
        }
        std::fs::write(&lost, bytes).unwrap();
        assert_eq!(check().report.status(), Status::Findings);
    }
}

// ---- the cache ---------------------------------------------------------------------------------------------------

#[test]
fn clean_checks_are_kept_by_content_and_policy() {
    let w = World::new();
    let big = "a line of text\n".repeat(20_000);
    w.write("big.txt", &big);
    let r = w.on();
    commit(&r).unwrap().unwrap();
    let first = r.safe_stats();
    assert!(first.bytes_inspected >= big.len() as u64, "{first:?}");
    // another process: nothing of it is read by the detectors again
    let again = |r: &Repo| {
        r.journal_record(snapshot(&w)).unwrap();
        r.safe_stats()
    };
    let warm = again(&w.on());
    assert!(warm.bytes_inspected < 20_000 && warm.checks_reused > 0, "{warm:?}");
    // the same content under a name that is forbidden, or in another place: the path is judged each time
    w.write("id_rsa", &big);
    w.git(&["add", "-f", "id_rsa"]);
    assert_eq!(found(&w.refused(|| commit(&w.on()))), [("id_rsa".to_string(), "path/secret-file".to_string())]);
    w.git(&["rm", "-q", "--cached", "id_rsa"]);
    std::fs::remove_file(w.dir.join("id_rsa")).unwrap();
    // another policy knows nothing of what this one found clean
    w.personal("[[safe_rules.contents]]\nid = \"line\"\npattern = \"a line of t[e]xt\"\n");
    assert!(
        w.refused_as(safe::BLOCKED, "a line of text", || w.on().journal_record(snapshot(&w)))
            .message
            .contains("custom/line")
    );
    w.personal("[safe_rules]\nmax_file_bytes = 5000000\n");
    assert!(again(&w.on()).bytes_inspected >= big.len() as u64);
    // back to the first one: its checks are still there, unless the file was cut or altered
    w.personal("");
    assert!(again(&w.on()).bytes_inspected < 20_000);
    let dir = w.dir.join(".git/spruce/safe");
    for how in 0..3 {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let mut b = std::fs::read(e.path()).unwrap();
            assert!(!b.windows(6).any(|x| x == b"a line"), "no content in the cache");
            match how {
                0 => b.truncate(b.len() - 3),
                1 => b[5] ^= 1,
                _ => b = b"nothing like a cache".to_vec(),
            }
            std::fs::write(e.path(), b).unwrap();
        }
        assert!(again(&w.on()).bytes_inspected >= big.len() as u64, "{how}: checked again");
        assert!(again(&w.on()).bytes_inspected < 20_000, "{how}: and kept again");
    }
    // a refusal is never kept as a pass
    w.write("bad.txt", token());
    for _ in 0..2 {
        w.refused(|| commit(&w.on()));
    }
}

// ---- operations of several steps --------------------------------------------------------------------------------

/// What the rule of the test below forbids: the repository is full of it, from before safe mode.
const OLD: &str = "see zebra-7 here";

/// What is wrong, and the operations a later step of which would be refused for it (`STATE: OPERATION`, see
/// [`stage`]). Those of one step only are tried where their records are.
const STOPPED: [(&str, &[&str]); 20] = [
    ("review t1", &["finish", "split", "pull after a landing", "resolved: commit", "resolved: resolve"]),
    ("review t2", &["merge --stack", "on t2: finish", "parent landed: pull"]),
    ("review other", &["close t1 other"]),
    ("lock other", &["merge t1", "merge --stack", "close t1", "close t1 other"]),
    ("lock other, not t1", &["merge --stack"]),
    ("unpublished, lock other", &["lock"]),
    ("unpublished, summary", &["push", "finish", "ready", "desc", "lock"]),
    ("unpublished, history", &["commit --push", "finish", "ready", "desc", "lock"]),
    ("journal", &["commit --push", "finish", "push", "merge t1", "merge --stack", "undo landed"]),
    ("history t1", &["merge t1", "merge --stack", "start --on t1"]),
    ("history t2", &["merge --stack"]),
    ("unpushed history t1", &["commit --push", "finish", "split"]),
    ("halves t1 main", &["merge t1", "merge --stack", "pull", "end of a turn", "resolved: finish"]),
    ("halves t2 main", &["merge --stack", "parent landed: pull"]),
    ("halves t1 t2", &["merge --stack", "on t2: pull"]),
    ("old review of landed", &["undo landed"]),
    ("old history of landed", &["undo landed"]),
    ("new file", &["revert landed", "finish"]),
    ("changed file", &["revert landed"]),
    ("staged file", &["revert landed"]),
];

/// `t1` with a lock, `t2` on top of it, `other` with a lock, all ready; `landed` is on main (`old`: what was wrong with
/// it when it landed); main has moved since.
fn busy(old: &str) -> World {
    let w = World::new();
    w.personal("[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n");
    let off = w.off();
    w.move_main(&[("x.yml", HALVES[0])]);
    work::pull(&off, false, false).unwrap();
    w.finished(&[("one.txt", "1\n"), ("uno.txt", "1\n")]);
    locks::lock_cmd(&off, vec!["one.txt".into()], None).unwrap();
    branch::start_on(&off, "Second", Some("t2".into()), false, None, Some("t1".into())).unwrap();
    w.finished(&[("two.txt", "2\n")]);
    for name in ["other", "landed"] {
        branch::start(&off, vec![name.into()], Some(name.into()), false, None).unwrap();
        w.finished(&[(&format!("{name}.txt"), "x\n")]);
    }
    match old {
        "review" => drop(review::add(&off, "landed", Verdict::Comment, OLD).unwrap()),
        "history" => w.old_history(true),
        _ => {}
    }
    w.git(&["switch", "-q", "t1"]);
    land(&off, "landed", &MergeOpts { auto_pull: false, ..MergeOpts::default() }).unwrap();
    w.move_main(&[("b.txt", "b\n")]);
    off.fetch().unwrap();
    // few files: a copy is quick
    for d in [w.dir.join(".git"), w.remote.clone()] {
        git(&d, &["repack", "-a", "-d", "-q", "-k"]);
        let _ = std::fs::remove_dir_all(d.join("hooks"));
    }
    w
}

impl World {
    /// The task checked out has what is forbidden in a commit, and not in the next one.
    fn old_history(&self, pushed: bool) {
        self.write("n.txt", OLD);
        commit(&self.off()).unwrap().unwrap();
        std::fs::remove_file(self.dir.join("n.txt")).unwrap();
        if pushed { self.finished(&[]) } else { drop(commit(&self.off()).unwrap().unwrap()) }
    }

    fn on_task(&self, name: &str, f: impl FnOnce()) {
        self.git(&["switch", "-q", name]);
        f();
        self.git(&["switch", "-q", "t1"]);
    }

    /// Everything [`STOPPED`] names, done without safe mode.
    fn spoil(&self, what: &str) {
        let off = self.off();
        let lock = || {
            self.on_task("other", || {
                drop(locks::lock_cmd(&self.off(), vec!["zzz.txt".into()], Some(OLD.into())).unwrap())
            })
        };
        match what.split(' ').collect::<Vec<_>>()[..] {
            ["review", name] => drop(review::add(&off, name, Verdict::Comment, OLD).unwrap()),
            ["lock", "other"] => lock(),
            // the task landed first has none to release, the one on top of it has
            ["lock", "other,", "not", "t1"] => {
                locks::release(&off, "t1");
                self.on_task("t2", || drop(locks::lock_cmd(&self.off(), vec!["two.txt".into()], None).unwrap()));
                lock();
            }
            ["unpublished,", what, ..] => {
                if what == "lock" {
                    lock();
                }
                self.git(&["switch", "-q", "-c", "mine", "origin/main"]);
                self.git(&["config", "branch.mine.sprucesummary", if what == "summary" { OLD } else { "Mine" }]);
                if what == "history" {
                    self.old_history(false);
                }
                self.write("mine.txt", "m\n");
                commit(&self.off()).unwrap().unwrap();
            }
            ["journal"] => {
                let note = Step { session: "s1".into(), kind: "note".into(), summary: OLD.into(), ..Step::default() };
                off.journal_record(note).unwrap();
            }
            ["history", name] => self.on_task(name, || self.old_history(true)),
            ["unpushed", "history", "t1"] => self.old_history(false),
            ["halves", name, with] => {
                self.on_task(name, || self.finished(&[("x.yml", HALVES[2])]));
                match with {
                    "main" => drop(self.move_main(&[("x.yml", &s(HALVES[1]))])),
                    name => self.on_task(name, || self.finished(&[("x.yml", &s(HALVES[1]))])),
                }
                off.fetch().unwrap();
            }
            ["old", ..] => {} // `busy` made it
            ["new", "file"] => self.write("bad.txt", OLD),
            ["changed", "file"] => self.write("one.txt", OLD),
            ["staged", "file"] => {
                self.write("bad.txt", OLD);
                self.git(&["add", "bad.txt"]);
                std::fs::remove_file(self.dir.join("bad.txt")).unwrap();
            }
            _ => panic!("{what}"),
        }
    }

    /// What some operations need first.
    fn stage(&self, state: &str) {
        let off = self.off();
        match state {
            "" => {}
            "resolved" => {
                self.move_main(&[("one.txt", "theirs\n")]);
                off.fetch().unwrap();
                let _ = work::pull(&off, false, false);
                assert!(std::fs::read_to_string(self.dir.join("one.txt")).unwrap().contains("<<<<<<<"));
                self.write("one.txt", "both\n");
            }
            "on t2" => drop(self.git(&["switch", "-q", "t2"])),
            "parent landed" => {
                land(&off, "t1", &MergeOpts { auto_pull: false, ..MergeOpts::default() }).unwrap();
                self.git(&["switch", "-q", "t2"]);
            }
            _ => panic!("{state}"),
        }
    }

    /// The operation `what` of the task checked out.
    fn try_one(&self, r: &Repo, what: &str) -> Result<(), Error> {
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let refused = |e: Option<Error>| e.map_or(Ok(()), Err);
        if ["commit --push", "finish"].contains(&what) {
            self.write("new.txt", "new\n");
        }
        match what {
            "commit" => work::commit(r, vec![], false, false).map(drop),
            "commit --push" => work::commit(r, vec![], true, false).map(drop),
            "push" => work::push(r, false).map(drop),
            "pull" => work::pull(r, false, false).map(drop),
            "finish" => branch::finish(r, None).map(drop),
            "ready" => branch::ready(r, false).map(drop),
            "desc" => branch::desc(r, names(&["Fine"]), None, false).map(drop),
            "resolve" => work::resolve(r, vec![]).map(drop),
            "merge t1" => merge::merge(r, Some("t1".into()), false, false).map(drop),
            "merge --stack" => merge::merge_stack(r, "t2".into()).map(drop),
            "close t1" => branch::close(r, names(&["t1"]), None).map(drop),
            "close t1 other" => branch::close(r, names(&["t1", "other"]), None).map(drop),
            "lock" => locks::lock_cmd(r, names(&["b.txt"]), Some("mine".into())).map(drop),
            "split" => r.branch_split("t1", &names(&["uno.txt"]), Some("uno"), "Uno").map(drop),
            "start --on t1" => {
                branch::start_on(r, "Go on", Some("next".into()), false, None, Some("t1".into())).map(drop)
            }
            "revert landed" => revert::revert(r, "landed".into(), None).map(drop),
            "undo landed" => {
                let landing = r.op_log(None)?.into_iter().find(|o| o.op == "merge").unwrap().seq;
                r.op_undo(Some(landing), false).map(drop)
            }
            "end of a turn" => refused(autopull::end_of_turn(r).and_then(|(_, e)| e)),
            "pull after a landing" => {
                let skipped = autopull::after_merge(r, "other").json()["skipped"].clone();
                let of = |v: &serde_json::Value| Error::new(1, safe::BLOCKED, v["message"].to_string());
                let list = skipped.as_array().unwrap().iter();
                refused(list.filter(|v| v["reason"] == safe::BLOCKED).map(of).next())
            }
            _ => panic!("{what}"),
        }
    }

    /// The state, and what git's store does not have: the settings and the files.
    fn everything(&self) -> (State, String, BTreeMap<String, Vec<u8>>) {
        let list = self.git(&["ls-files", "-z", "--cached", "--others"]);
        let names = list.split('\0').filter(|f| !f.is_empty() && *f != "new.txt").chain([".git/MERGE_HEAD"]);
        let files = names.map(|f| (f.to_string(), std::fs::read(self.dir.join(f)).unwrap_or_default())).collect();
        (self.state(), std::fs::read_to_string(self.dir.join(".git/config")).unwrap(), files)
    }
}

/// What any step of an operation would be refused for refuses the whole of it: nothing has changed then, here or on the
/// remote, in the worktree or in the settings.
#[test]
fn a_refused_operation_has_changed_nothing() {
    let [fine, review, history] = std::thread::scope(|t| {
        ["", "review", "history"].map(|old| t.spawn(move || busy(old))).map(|w| w.join().unwrap())
    });
    let tried = |what: &str, ops: &[&str]| {
        let made = match what {
            "old review of landed" => review.copy(),
            "old history of landed" => history.copy(),
            _ => fine.copy(),
        };
        made.spoil(what);
        for (i, op) in ops.iter().enumerate() {
            let w = made.copy();
            let (state, op) = op.split_once(": ").unwrap_or(("", op));
            w.stage(state);
            let before = w.everything();
            let r = w.with_journal(JournalPush::All);
            // as the CLI does it (in the log of operations), or as a caller of the library
            let logged = (i + ops.len()).is_multiple_of(2);
            let done = if logged { r.op(op, &[], || w.try_one(&r, op)) } else { w.try_one(&r, op) };
            let e = done.err().unwrap_or_else(|| panic!("{state} {op}, {what}: not refused"));
            assert_eq!(e.slug, safe::BLOCKED, "{state} {op}, {what}: {}", e.message);
            silent(&e, "zebra-7");
            silent(&e, "hunter22x");
            assert!(w.everything() == before, "{state} {op}, {what}: something changed");
        }
    };
    // (four at a time: more are not faster, they only keep the machine busy)
    let next = AtomicUsize::new(0);
    let some = || {
        while let Some((what, ops)) = STOPPED.get(next.fetch_add(1, Ordering::Relaxed)) {
            tried(what, ops);
        }
    };
    std::thread::scope(|t| (0..4).for_each(|_| drop(t.spawn(some))));
}

/// The same for what is rarely wrong: it takes two texts together, who writes the record, a branch that never was on
/// the remote.
#[test]
fn a_later_step_is_asked_about_what_is_rarely_wrong_too() {
    let rule = |pattern: &str| format!("[[safe_rules.contents]]\nid = \"codename\"\npattern = \"{pattern}\"\n");
    // a task that is not published yet, and a description of two parts that say nothing by themselves
    let w = World::new();
    w.personal(&rule("zebra\\\\s+seven"));
    w.git(&["switch", "-q", "-c", "mine"]);
    w.git(&["config", "branch.mine.sprucesummary", "About zebra"]);
    w.write("mine.txt", "m\n");
    commit(&w.off()).unwrap().unwrap();
    let r = w.on();
    w.refused(|| branch::desc(&r, vec!["seven".into()], None, true));
    branch::desc(&r, vec!["eight".into()], None, true).unwrap();

    // the record names who starts the task
    let w = World::new();
    let me = Identity { name: token(), email: "x@example.com".into(), signing_key: None };
    let r = Repo::open(&w.dir, Options { identity: Some(me), ..opts() }.safe()).unwrap();
    let config = || std::fs::read_to_string(w.dir.join(".git/config")).unwrap();
    let had = config();
    w.refused(|| branch::start(&r, vec!["Go on".into()], Some("next".into()), false, None));
    assert_eq!(config(), had);

    // a landing of a commit nobody published (records stay here, as CM has them), undone: its branch would be
    let w = World::new();
    w.write("n.txt", token());
    commit(&w.off()).unwrap().unwrap();
    std::fs::remove_file(w.dir.join("n.txt")).unwrap();
    w.write("one.txt", "1\n");
    let head = commit(&w.off()).unwrap().unwrap();
    w.git(&["branch", "plain", &head]);
    let here = |o: Options| Repo::open(&w.dir, Options { local_records: true, ..o }).unwrap();
    let off = here(opts());
    off.branch_adopt(Adopt { name: "plain".into(), description: "Plain".into(), ..Adopt::default() }).unwrap();
    off.branch_ready("plain", Some(&head), None).unwrap();
    land(&off, "plain", &MergeOpts { head: Some(head), auto_pull: false, ..MergeOpts::default() }).unwrap();
    assert!(!git(&w.remote, &["for-each-ref"]).contains("refs/heads/plain"));
    let r = here(opts().safe());
    let landing = r.op_log(None).unwrap().into_iter().find(|o| o.op == "merge").unwrap().seq;
    w.refused(|| r.op_undo(Some(landing), false));
}

// ---- the project's own rule for one `*.env` file -----------------------------------------------------------------

/// `[paths] rules` of a config file.
fn path_rules(rules: &[&str]) -> String {
    format!("\n[paths]\nrules = {}\n", json!(rules))
}

impl World {
    /// The project's config with these rules for paths.
    fn project(&self, rules: &[&str]) {
        let config = DEFAULT_CONFIG.replace("[paths]\nrules = []", &format!("[paths]\nrules = {}", json!(rules)));
        assert!(rules.is_empty() || config != DEFAULT_CONFIG);
        self.write(".spruce/config.toml", config);
    }

    /// (path, rule) of the findings of `spruce safe check` now, and the paths let through by a rule of the project.
    fn checked(&self, history: bool) -> (Vec<(String, String)>, Vec<String>) {
        let a = self.off_or_on().safe_check(history).unwrap();
        assert!(a.report.failures.is_empty(), "{:?}", a.report.failures);
        let found = a.report.findings.into_iter().map(|f| (f.path.or(f.record).unwrap(), f.rule)).collect();
        for e in &a.source_exemptions {
            assert_eq!((&e.rule, e.config.as_str()), (&format!("source /{}", e.path), ".spruce/config.toml"));
        }
        (found, a.source_exemptions.into_iter().map(|e| e.path).collect())
    }
}

fn secret_name(path: &str) -> (String, String) {
    (path.to_string(), "path/secret-file".to_string())
}

#[test]
fn exact_source_policy_matrix() {
    let w = World::new();
    // (the files, the project's rules, the files of them that pass)
    type Case<'a> = (&'a [&'a str], &'a [&'a str], &'a [&'a str]);
    let cases: &[Case] = &[
        // one file each, from the root, and none of its namesakes
        (
            &["release.env", "version.env"],
            &["source /release.env", "source /version.env"],
            &["release.env", "version.env"],
        ),
        (&["release.env", "sub/release.env", "version.env"], &["source /release.env"], &["release.env"]),
        (&["release.env", "conf/release.env"], &["source /conf/release.env"], &["conf/release.env"]),
        (&["Release.env"], &["source /release.env"], &[]),
        (&["release.env"], &["source /Release.env"], &[]),
        (
            &["my release.env", "a{b}!.env"],
            &["source /my release.env", "source /a{b}!.env"],
            &["a{b}!.env", "my release.env"],
        ),
        // rules that say more, less or something else
        (&["release.env"], &[], &[]),
        (&["release.env"], &["source *.env"], &[]),
        (&["release.env"], &["source /*.env"], &[]),
        (&["release.env"], &["source /release.en?"], &[]),
        (&["release.env"], &["source /[r]elease.env"], &[]),
        (&["release.env"], &["source /release\\.env"], &[]),
        (&["release.env"], &["source /release.env/"], &[]),
        (&["release.env"], &["source release.env"], &[]),
        (&["release.env"], &["source secret"], &[]),
        (&["release.env"], &["source /./release.env", "source /x/../release.env", "source //release.env"], &[]),
        (&["config/release.env"], &["source config/"], &[]),
        (&["config/release.env"], &["source /config/"], &[]),
        (&["config/release.env"], &["source config/release.env"], &[]),
        (&["config/release.env"], &["source /config//release.env", "source /config/./release.env"], &[]),
        // (a name that is itself a pattern has no literal rule)
        (&["a[b].env", "a*.env"], &["source /a[b].env", "source /a*.env"], &[]),
        // the first rule that matches decides
        (&["release.env"], &["source *.env", "source /release.env"], &[]),
        (&["release.env"], &["source /release.env", "hidden *.env"], &["release.env"]),
        (&["release.env"], &["hidden *.env", "source /release.env"], &[]),
        // and so does a folder on the way
        (&["config/release.env"], &["hidden config/", "source /config/release.env"], &[]),
        (&["config/release.env"], &["source /config/release.env", "hidden config/"], &[]),
        (
            &["config/release.env"],
            &["source config/", "hidden config/", "source /config/release.env"],
            &["config/release.env"],
        ),
        (&["dist/release.env"], &["source /dist/release.env"], &[]),
        (&["dist/release.env"], &["source /dist/", "source /dist/release.env"], &["dist/release.env"]),
    ];
    for (files, rules, pass) in cases {
        w.project(rules);
        files.iter().for_each(|f| w.write(f, "VERSION=1.2.3\n"));
        let (found, exempt) = w.checked(false);
        let mut want: Vec<_> = files.iter().filter(|f| !pass.contains(f)).map(|f| secret_name(f)).collect();
        want.sort();
        assert_eq!(found, want, "{rules:?}");
        assert_eq!(exempt, *pass, "{rules:?}");
        files.iter().for_each(|f| std::fs::remove_file(w.dir.join(f)).unwrap());
    }

    // every other name of a secret stays one, whatever rule names it, and in any case
    let kept = [
        ".env",
        ".ENV",
        "sub/.env",
        ".env.local",
        ".Env.Prod",
        ".env.env",
        "RELEASE.ENV",
        ".envrc",
        "a.pem",
        "a.KEY",
        "a.p12",
        "a.pfx",
        "a.jks",
        "a.keystore",
        "id_rsa",
        "ID_RSA.env",
        "id_dsa.env",
        "id_ecdsa",
        "id_ed25519.env",
        ".npmrc",
        ".pypirc",
        ".netrc",
        "_netrc",
        ".git-credentials",
        ".htpasswd",
        "credentials.json",
        ".aws/x.env",
        ".ssh/deep/x.env",
        ".gnupg/x.env",
        "sub/.AWS/x.env",
    ];
    let rules: Vec<String> = [".aws/", ".AWS/", ".ssh/", ".gnupg/"]
        .map(|d| format!("source {d}"))
        .into_iter()
        .chain(kept.iter().map(|k| format!("source /{k}")))
        .collect();
    w.project(&rules.iter().map(String::as_str).collect::<Vec<_>>());
    for k in &kept {
        // (one by one: a file system may not tell .env from .ENV)
        w.write(k, "X=1\n");
        let a = w.off().safe_check(false).unwrap();
        let of = |f: &safe::Finding| (f.path.clone().unwrap(), f.rule.clone());
        assert_eq!(a.report.findings.iter().map(of).collect::<Vec<_>>(), [secret_name(k)]);
        assert!(a.source_exemptions.is_empty(), "{k}: {:?}", a.source_exemptions);
        // nobody is told of a rule that would not help
        assert!(!a.report.findings[0].remediation.contains("source"), "{k}: {}", a.report.findings[0].remediation);
        std::fs::remove_file(w.dir.join(k)).unwrap();
    }
    // examples and public keys need no rule, and none is reported
    w.project(&["source /release.env.example"]);
    for f in ["release.env.example", ".env.example", "x.env.template", "id_rsa.pub"] {
        w.write(f, "X=\n");
    }
    assert_eq!(w.checked(false), (vec![], vec![]));

    // what the refusal says to write is what lets the file through
    w.project(&["hidden *.env"]);
    w.write("conf/release.env", "VERSION=1.2.3\n");
    let e = w.refused(|| commit(&w.on()));
    let said = e.data["safe"]["findings"][0]["remediation"].as_str().unwrap();
    for part in ["conf/release.env", "\"source /conf/release.env\" first in [paths] rules of .spruce/config.toml"] {
        assert!(said.contains(part), "{said}");
    }
    w.project(&["source /conf/release.env", "hidden *.env"]);
    assert_eq!(w.checked(false), (vec![], vec!["conf/release.env".to_string()]));
    // a folder that is left out makes the rule useless
    w.project(&["hidden conf/"]);
    let a = w.off().safe_check(false).unwrap();
    assert!(!a.report.findings[0].remediation.contains("source"), "{:?}", a.report);

    // the personal config alone gives nothing; with rules of its own it can take away what the project gives
    let personal = |rules: &[&str]| w.personal(&path_rules(rules));
    let rule = "source /conf/release.env";
    let refused = (vec![secret_name("conf/release.env")], vec![]);
    let passes = (vec![], vec!["conf/release.env".to_string()]);
    for (project, own, want) in [
        (&[][..], &[rule][..], &refused),
        (&["source *.env"], &[rule], &refused),
        (&["hidden *.env", rule], &[rule], &refused),
        (&[rule], &["cache .cache/"], &refused),
        (&[rule], &["hidden *.env", rule], &refused),
        (&[rule], &["cache .cache/", rule], &passes),
    ] {
        w.project(project);
        personal(own);
        assert_eq!(w.checked(false), *want, "{project:?}, personal {own:?}");
    }
    let a = {
        w.project(&[]);
        w.off().safe_check(false).unwrap()
    };
    assert!(a.report.findings[0].remediation.contains("in those of the personal config"), "{:?}", a.report);
    // nor does it when the project's file is only a link to it
    #[cfg(unix)]
    {
        personal(&[rule]);
        std::fs::remove_file(w.dir.join(".spruce/config.toml")).unwrap();
        std::os::unix::fs::symlink("../.git/spruce/config.toml", w.dir.join(".spruce/config.toml")).unwrap();
        assert_eq!(w.checked(false), refused);
        std::fs::remove_file(w.dir.join(".spruce/config.toml")).unwrap();
    }
    w.personal("");

    // a tracked file is no exception, and the old keys and [safe_rules] go on as before
    w.project(&[]);
    commit(&w.off()).unwrap().unwrap();
    assert_eq!(w.checked(false), refused);
    w.project(&[rule]);
    w.personal("[[safe_rules.paths]]\nid = \"no-env\"\npattern = \"*.env\"\n");
    let custom = ("conf/release.env".to_string(), "custom/no-env".to_string());
    assert_eq!(w.checked(false), (vec![custom], passes.1.clone()));
    w.personal("[worktree]\ncopy = [\"conf\"]\n");
    assert_eq!(w.checked(false), refused, "a folder of the old key is on the way");
    // an exception for a content needs no rule, and is not reported as one
    w.project(&[]);
    w.personal(&except("path", "conf/release.env", "path/secret-file", "VERSION=1.2.3\n"));
    assert_eq!(w.checked(false), (vec![], vec![]));
    w.write("conf/release.env", "VERSION=1.2.4\n");
    assert_eq!(w.checked(false).0, refused.0);
}

#[test]
fn exact_source_content_and_cache() {
    let w = World::new();
    w.personal("safe = true\n");
    let (rule, name) = ("source /release.env", || "release.env".to_string());
    let on = || w.off_or_on();
    // (once for each content of the history)
    let is = |e: &Error, rule: &str| {
        let all: BTreeSet<_> = found(e).into_iter().collect();
        assert_eq!(all, BTreeSet::from([("release.env".to_string(), rule.to_string())]));
    };
    let key = s("-----BEGIN ~RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEAxyz\n-----END RSA PRIVATE KEY-----\n");
    let bad: [(Vec<u8>, &str); 4] = [
        (format!("T={}\n", token()).into_bytes(), "secret/github-token"),
        (key.into_bytes(), "secret/private-key"),
        (b"\x7fELF\0\x01\x02".to_vec(), "format/elf"),
        (vec![b'\n'; 20_001], "limit/file-size"),
    ];
    w.personal("safe = true\n[safe_rules]\nmax_file_bytes = 20000\n");
    // the rule and what it does not cover come in one change
    w.project(&[rule]);
    for (content, broken) in &bad {
        w.write("release.env", content);
        is(&w.refused(|| commit(&on())), broken);
        is(&w.refused(|| on().journal_record(snapshot(&w))), broken);
        assert_eq!(w.checked(false), (vec![("release.env".into(), broken.to_string())], vec![name()]));
    }
    // safe contents come and go without a word in the config
    for n in 1..3 {
        w.write("release.env", format!("VERSION=1.2.{n}\n"));
        assert_eq!(w.checked(false), (vec![], vec![name()]));
        commit(&on()).unwrap().expect("committed");
        assert_eq!(w.git(&["show", "HEAD:release.env"]), format!("VERSION=1.2.{n}"));
    }
    on().journal_record(snapshot(&w)).unwrap();
    // the index and the worktree have different bytes: both are looked at
    let two = ["VERSION=1.2.9\n".to_string(), format!("T={}\n", token())];
    for (staged, there) in [(&two[0], &two[1]), (&two[1], &two[0])] {
        w.write("release.env", staged);
        w.git(&["add", "release.env"]);
        w.write("release.env", there);
        assert_eq!(w.checked(false), (vec![("release.env".into(), "secret/github-token".into())], vec![name()]));
        // what a commit of another file takes is the index, and a commit of all of it the worktree
        w.write("other.txt", "x\n");
        let other = || work::commit_in(&on(), &["other.txt".into()], false);
        if staged == &two[1] {
            is(&w.refused(other), "secret/github-token");
        } else {
            is(&w.refused(|| commit(&on())), "secret/github-token");
        }
        w.git(&["reset", "-q", "--hard"]);
        std::fs::remove_file(w.dir.join("other.txt")).unwrap();
    }

    // everything is known to be clean now: without the rule the name is refused again, wherever it is looked at
    on().safe_check(true).unwrap();
    let push = |r: &Repo| work::push(r, false);
    w.project(&[]);
    let stats = on().safe_check(false).unwrap().stats;
    assert!(stats.checks_reused > 0, "{stats:?}");
    for _ in 0..2 {
        is(&w.refused(|| commit(&on())), "path/secret-file");
        is(&w.refused(|| on().journal_record(snapshot(&w))), "path/secret-file");
        is(&w.refused(|| push(&on())), "path/secret-file");
        assert_eq!(w.checked(false), (vec![secret_name("release.env")], vec![]));
        assert_eq!(w.checked(true).1, Vec::<String>::new());
        assert!(w.checked(true).0.iter().all(|f| *f == secret_name("release.env")));
    }
    // and with it again it is let through, all of it, by the rules of now
    w.project(&[rule]);
    assert_eq!(w.checked(true), (vec![], vec![name()]));
    // a secret in an old commit still stops the push of a clean tip
    w.write("release.env", &two[1]);
    let before = w.git(&["rev-parse", "HEAD"]);
    w.git(&["add", "-A"]);
    w.git(&["commit", "-qm", "by hand"]);
    w.write("release.env", "VERSION=2.0.0\n");
    commit(&on()).unwrap().unwrap();
    is(&w.refused(|| push(&on())), "secret/github-token");
    assert_eq!(w.checked(false), (vec![], vec![name()]));
    assert_eq!(w.checked(true), (vec![("release.env".into(), "secret/github-token".into())], vec![name()]));
    w.git(&["reset", "-q", "--soft", &before]);
    commit(&on()).unwrap().unwrap();
    push(&on()).unwrap();
    assert_eq!(git(&w.remote, &["show", "refs/heads/t1:release.env"]), "VERSION=2.0.0");

    // an attachment of a journal step with that name is a record, not the project's file
    let w = World::new();
    w.project(&[rule]);
    let mut rec = Rec::new("end", "", json!({}));
    rec.attach.push(("release.env".into(), b"VERSION=1\n".to_vec()));
    journal::record(&w.on(), "s1", "x", rec).unwrap();
    assert_eq!(w.checked(true), (vec![], vec![]));
}
