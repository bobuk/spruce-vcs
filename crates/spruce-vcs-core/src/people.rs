//! `.spruce/people.toml` on main: who may land on main. When main has none, `<common git dir>/spruce/people.toml` (a
//! local file, not in the repository) is read instead; main's file always wins.
//!
//! ```toml
//! [[people]]
//! name = "Ann"
//! email = "ann@example.com"            # role defaults to "person"
//!
//! [[people]]
//! name = "Merge Queue"
//! email = "queue@example.com"
//! role = "external_agent"              # lands on main on behalf of a person
//! on_behalf_of = "ann@example.com"
//!
//! [[people]]
//! name = "Claude"
//! email = "claude@agents.example"
//! role = "agent"                       # works on branches; lands only by `spruce merge --agent`, where main allows it
//! on_behalf_of = "ann@example.com"     # who answers for its landings
//! ```
//! An entry matches a landing by email, else by name. With a `signing_key` it also has to be signed with that key: the
//! formats, and `[github]`, are in [`crate::signature`].

use crate::error::{Error, Result, USAGE};
use crate::repo::Repo;
use serde::{Deserialize, Serialize};

/// The file in the repository, as main has it.
pub const PATH: &str = ".spruce/people.toml";
/// The local file, relative to the common git dir: read only when main has no `PATH`.
pub const LOCAL: &str = "spruce/people.toml";

/// A policy file: main's copy (`in_main`, as read from main's tree) when main has one, else the local file
/// `<common git dir>/<local>` when it exists. The text and the name to show (`path`, or the local file's path).
pub(crate) fn policy_file(
    repo: &Repo,
    in_main: Option<String>,
    path: &str,
    local: &str,
) -> Result<Option<(String, String)>> {
    if let Some(t) = in_main {
        return Ok(Some((t, path.to_string())));
    }
    let f = repo.common_dir.join(local);
    match std::fs::read_to_string(&f) {
        Ok(t) => Ok(Some((t, f.display().to_string()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A human: may land.
    #[default]
    Person,
    /// A program a person allows to land on their behalf (merge queue, CI, build robot).
    ExternalAgent,
    /// A coding agent: works on branches; lands only as [`crate::agent_landing`] allows.
    Agent,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Person => "person",
            Role::ExternalAgent => "external_agent",
            Role::Agent => "agent",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub email: String,
    pub role: Role,
    /// Key that signs this identity's landings: a full fingerprint, or `revoked` (see [`crate::signature`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    /// For an external agent, and an agent that lands: the email (or name) of the person it acts for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct People {
    pub people: Vec<Person>,
}

/// `Name <email>` → (name, email).
pub fn split_ident(ident: &str) -> (String, String) {
    match ident.rsplit_once('<') {
        Some((n, e)) => (n.trim().to_string(), e.trim_end_matches('>').trim().to_string()),
        None => (ident.trim().to_string(), String::new()),
    }
}

impl People {
    pub fn parse(text: &str) -> Result<People> {
        People::parse_file(text, PATH)
    }

    /// `parse`, naming `file` in the error.
    pub(crate) fn parse_file(text: &str, file: &str) -> Result<People> {
        toml::from_str(text).map_err(|e| Error::new(USAGE, "bad_people", format!("{file}: {e}")))
    }

    /// The file as main has it: the policy in force (a worktree's copy is a proposal, not policy); when main has
    /// none, the local file (`LOCAL` in the common git dir). `None` when there is neither.
    pub fn load(repo: &Repo) -> Result<Option<People>> {
        let text = repo.main_head().and_then(|m| repo.git.show_file(&m, PATH));
        policy_file(repo, text, PATH, LOCAL)?.map(|(t, f)| People::parse_file(&t, &f)).transpose()
    }

    /// The entry for an identity (`Name <email>`), or for a signing key.
    pub fn find(&self, ident: &str, key: Option<&str>) -> Option<&Person> {
        let (name, email) = split_ident(ident);
        let key = key.filter(|k| !k.is_empty());
        key.and_then(|k| self.people.iter().find(|p| p.signing_key.as_deref() == Some(k)))
            .or_else(|| self.people.iter().find(|p| !email.is_empty() && p.email.eq_ignore_ascii_case(&email)))
            .or_else(|| self.people.iter().find(|p| !name.is_empty() && p.name == name))
    }

    /// The person an external agent acts for, if it names one that is listed as a person.
    pub fn sponsor(&self, agent: &Person) -> Option<&Person> {
        let who = agent.on_behalf_of.as_deref()?;
        self.people.iter().find(|p| p.role == Role::Person && (p.email.eq_ignore_ascii_case(who) || p.name == who))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_by_key_then_email_then_name() {
        let p = People::parse(
            r#"
[[people]]
name = "Ann"
email = "Ann@Example.com"
signing_key = "SHA256:abc"

[[people]]
name = "Queue"
email = "q@example.com"
role = "external_agent"
on_behalf_of = "ann@example.com"

[[people]]
name = "Bot"
role = "agent"
"#,
        )
        .unwrap();
        assert_eq!(p.find("Someone Else <x@y>", Some("SHA256:abc")).unwrap().name, "Ann");
        assert_eq!(p.find("Annie <ann@example.com>", None).unwrap().name, "Ann", "email, any case");
        assert_eq!(p.find("Bot <bot@ci>", None).unwrap().role, Role::Agent, "by name");
        assert!(p.find("Nobody <n@x>", None).is_none());
        let q = p.find("Queue <q@example.com>", None).unwrap();
        assert_eq!(p.sponsor(q).unwrap().name, "Ann");
        assert_eq!(split_ident("A B <a@b>"), ("A B".to_string(), "a@b".to_string()));
        assert!(People::parse("[[people]]\nrole = \"boss\"").is_err());
    }
}
