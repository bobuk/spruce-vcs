//! Names for others to see: what a public copy says instead of a session, an agent, a task or a mark.
//!
//! The same name gives the same identifier in every copy this clone makes, so that a step, its session and its task can
//! be put together, and nothing more: the identifier is keyed (HMAC-SHA256) with a secret of the clone,
//! `<common dir>/spruce/anonymous.key`. Without it nobody can try likely names (`prod`, `fix-login`) against it.

use crate::error::Result;
use crate::repo::Repo;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Session,
    Agent,
    Task,
    Mark,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::Session => "session-",
            Kind::Agent => "agent-",
            Kind::Task => "task-",
            Kind::Mark => "mark-",
        }
    }
}

/// Hex digits of an identifier (128 bits).
const DIGITS: usize = 32;

/// `name` is an identifier already: one of another clone, read from its public copies.
pub(crate) fn is_id(kind: Kind, name: &str) -> bool {
    name.strip_prefix(kind.prefix()).is_some_and(|d| d.len() == DIGITS && is_hex(d))
}

fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A full object id, as git writes it.
pub(crate) fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && is_hex(s)
}

/// A time as a public copy has it: UTC, whole seconds. The beginning of time when it is none.
pub(crate) fn time(text: &str) -> String {
    let t = chrono::DateTime::parse_from_rfc3339(text).map(|t| t.to_utc()).unwrap_or_default();
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Author and committer of every commit of a public copy, at `when` (seconds since the epoch).
pub(crate) fn who(when: i64) -> String {
    format!("spruce <spruce@public> {when} +0000")
}

/// Write a commit of a public copy: by nobody, and on nothing but the copy before it.
pub(crate) fn commit(repo: &Repo, tree: &str, parent: Option<&str>, msg: &str, when: i64) -> Result<String> {
    let raw = commit_text(tree, parent, msg, when);
    match &repo.odb {
        Some(o) => o.write("commit", raw.as_bytes()),
        None => repo.git.write_raw("commit", raw.as_bytes()),
    }
}

pub(crate) fn commit_text(tree: &str, parent: Option<&str>, msg: &str, when: i64) -> String {
    let (from, who) = (parent.map(|p| format!("parent {p}\n")).unwrap_or_default(), who(when));
    format!("tree {tree}\n{from}author {who}\ncommitter {who}\n\n{msg}")
}

/// What makes the identifiers of one clone.
pub(crate) struct Ids {
    /// `None`: nothing is made, for reading a copy of someone else (see [`Ids::reader`]).
    key: Option<Vec<u8>>,
}

fn file(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce/anonymous.key")
}

fn random() -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut key = vec![0; 32];
    #[cfg(unix)]
    std::fs::File::open("/dev/urandom")?.read_exact(&mut key)?;
    #[cfg(not(unix))]
    {
        // each of them is keyed by the system's random numbers
        let more: String = (0..8).map(|_| crate::util::rand_hex(16)).collect();
        (&Sha256::digest(more.as_bytes())[..]).read_exact(&mut key)?;
    }
    Ok(key)
}

impl Ids {
    /// Those of this clone, when it has made any.
    pub(crate) fn existing(repo: &Repo) -> Option<Ids> {
        let key = std::fs::read(file(repo)).ok().filter(|k| k.len() == 32)?;
        Some(Ids { key: Some(key) })
    }

    pub(crate) fn of(repo: &Repo) -> Result<Ids> {
        if let Some(ids) = Ids::existing(repo) {
            return Ok(ids);
        }
        // several processes may be the first: one key wins, and all read that one
        let path = file(repo);
        let mine = path.with_extension(format!("key.{}-{}", std::process::id(), crate::util::rand_hex(8)));
        crate::git::write_new(&mine, &random()?)?;
        let linked = std::fs::hard_link(&mine, &path);
        let _ = std::fs::remove_file(&mine);
        match (Ids::existing(repo), linked) {
            (Some(ids), _) => Ok(ids),
            (None, Err(e)) => Err(e.into()),
            (None, Ok(())) => Err(crate::error::Error::new(
                crate::error::GENERAL,
                "anonymous_key",
                format!("{} cannot be read", path.display()),
            )),
        }
    }

    /// Keeps identifiers and drops every other name: a copy that comes out as it went in had none.
    pub(crate) fn reader() -> Ids {
        Ids { key: None }
    }

    pub(crate) fn id(&self, kind: Kind, name: &str) -> String {
        if is_id(kind, name) {
            return name.to_string();
        }
        let Some(key) = &self.key else { return String::new() };
        let mac = hmac(key, &[kind.prefix().as_bytes(), name.as_bytes()]);
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        format!("{}{}", kind.prefix(), &hex[..DIGITS])
    }
}

/// HMAC-SHA256 (RFC 2104) with a key no longer than a block.
fn hmac(key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let pad = |x: u8| -> Vec<u8> { (0..64).map(|i| key.get(i).copied().unwrap_or(0) ^ x).collect() };
    let mut inner = Sha256::new();
    inner.update(pad(0x36));
    parts.iter().for_each(|p| inner.update(p));
    let mut outer = Sha256::new();
    outer.update(pad(0x5c));
    outer.update(inner.finalize());
    outer.finalize().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_is_the_one_of_the_rfc() {
        let hex = |b: Vec<u8>| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        // RFC 4231, test case 2
        let mac = hmac(b"Jefe", &[b"what do ya want ", b"for nothing?"]);
        assert_eq!(hex(mac), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn identifiers_are_stable_apart_and_kept() {
        let (a, b) = (Ids { key: Some(vec![1; 32]) }, Ids { key: Some(vec![2; 32]) });
        let id = a.id(Kind::Task, "fix-login");
        assert_eq!(id, a.id(Kind::Task, "fix-login"));
        assert_eq!(id, b.id(Kind::Task, &id), "one of another clone stays");
        assert_ne!(id, b.id(Kind::Task, "fix-login"));
        assert_ne!(id, a.id(Kind::Task, "fix-logi"));
        assert!(!a.id(Kind::Mark, "fix-login").ends_with(&id[5..]));
        assert!(!is_id(Kind::Task, "task-1") && !is_id(Kind::Mark, &id));
        assert_eq!(Ids::reader().id(Kind::Task, "fix-login"), "");
        assert_eq!(Ids::reader().id(Kind::Task, &id), id);
    }
}
