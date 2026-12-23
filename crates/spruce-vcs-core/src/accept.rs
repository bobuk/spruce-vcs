//! `.spruce/verify.toml` on main: violations of `spruce verify` that were reviewed and accepted.
//!
//! History on a shared main cannot be rewritten, so a commit landed around spruce (before a repository adopted it,
//! or by a program that wrote no trailers) would fail verify forever. An entry accepts that commit's violations:
//!
//! ```toml
//! [[accept]]
//! commit = "91c392c483f5a2e1c3b9d0e8f7a6b5c4d3e2f1a0"   # the full commit id
//! reason = "landed by CM in jj mode, before spruce mode"
//! kinds = ["no_trailers"]                            # optional: only these kinds (default: all of them)
//! ```
//! Like `people.toml`, the file is read from main's tree: a branch's copy is a proposal. When main has none,
//! `<common git dir>/spruce/verify.toml` (`LOCAL`, not in the repository, edited by hand) is read instead. `verify` takes the
//! last version of main that a landing which passed brought (`trust.rs`): an exception cannot excuse the commit it came with.

use crate::error::{Error, Result, USAGE};
use crate::repo::Repo;
use serde::{Deserialize, Serialize};

pub const PATH: &str = ".spruce/verify.toml";
/// The local file, relative to the common git dir: read only when main has no `PATH`.
pub const LOCAL: &str = "spruce/verify.toml";

/// One accepted exception.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Accept {
    /// The full id of a first-parent commit of main.
    pub commit: String,
    /// Why it is accepted (required: the file is reviewed like code).
    pub reason: String,
    /// Only these violation kinds are accepted (None: every violation of the commit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
}

impl Accept {
    pub fn covers(&self, kind: &str) -> bool {
        self.kinds.as_ref().is_none_or(|ks| ks.iter().any(|k| k == kind))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Accepts {
    pub accept: Vec<Accept>,
}

fn bad(file: &str, msg: String) -> Error {
    Error::new(USAGE, "bad_verify_toml", format!("{file}: {msg}"))
}

impl Accepts {
    /// Parse and check the file: full commit ids (40 or 64 hex digits), one entry per commit, a reason, and
    /// `kinds` either left out or not empty.
    pub fn parse(text: &str) -> Result<Accepts> {
        Accepts::parse_file(text, PATH)
    }

    /// `parse`, naming `file` in the errors.
    pub(crate) fn parse_file(text: &str, file: &str) -> Result<Accepts> {
        let bad = |msg: String| bad(file, msg);
        let mut a: Accepts = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
        let mut seen = std::collections::HashSet::new();
        for e in &mut a.accept {
            e.commit = e.commit.trim().to_ascii_lowercase();
            if !matches!(e.commit.len(), 40 | 64) || !e.commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad(format!("commit = \"{}\": a full commit id is required", e.commit)));
            }
            if !seen.insert(e.commit.clone()) {
                return Err(bad(format!("commit {} is listed twice", e.commit)));
            }
            if e.reason.trim().is_empty() {
                return Err(bad(format!("commit {}: reason is empty", e.commit)));
            }
            if e.kinds.as_ref().is_some_and(|k| k.is_empty()) {
                return Err(bad(format!("commit {}: kinds is empty (leave it out to accept every kind)", e.commit)));
            }
        }
        Ok(a)
    }

    /// The file as main has it; when main has none, the local file (`LOCAL`). `None` when there is neither.
    pub fn load(repo: &Repo) -> Result<Option<Accepts>> {
        let text = repo.main_head().and_then(|m| repo.git.show_file(&m, PATH));
        crate::people::policy_file(repo, text, PATH, LOCAL)?.map(|(t, f)| Accepts::parse_file(&t, &f)).transpose()
    }

    pub fn find(&self, commit: &str) -> Option<&Accept> {
        self.accept.iter().find(|a| a.commit == commit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "91c392c483f5a2e1c3b9d0e8f7a6b5c4d3e2f1a0";

    #[test]
    fn parse_and_check() {
        let a = Accepts::parse(&format!(
            "[[accept]]\ncommit = \"{}\"\nreason = \"old\"\nkinds = [\"no_trailers\"]\n",
            A.to_uppercase()
        ))
        .unwrap();
        let e = a.find(A).unwrap();
        assert!(e.covers("no_trailers") && !e.covers("unknown_lander"));
        assert!(
            Accepts::parse(&format!("[[accept]]\ncommit = \"{A}\"\nreason = \"r\"\n")).unwrap().accept[0]
                .covers("anything")
        );
        assert!(Accepts::parse("").unwrap().accept.is_empty());
        for bad in [
            "[[accept]]\ncommit = \"91c392c\"\nreason = \"short\"".to_string(),
            format!("[[accept]]\ncommit = \"{A}\"\nreason = \" \""),
            format!("[[accept]]\ncommit = \"{A}\""),
            format!("[[accept]]\ncommit = \"{A}\"\nreason = \"r\"\nkinds = []"),
            format!("[[accept]]\ncommit = \"{A}\"\nreason = \"r\"\nkind = [\"no_trailers\"]"),
            format!("[[accept]]\ncommit = \"{A}\"\nreason = \"r\"\n[[accept]]\ncommit = \"{A}\"\nreason = \"again\""),
        ] {
            let e = Accepts::parse(&bad).unwrap_err();
            assert_eq!(e.slug, "bad_verify_toml", "{bad}");
        }
    }
}
