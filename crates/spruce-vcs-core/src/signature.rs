//! Whose signature a landing has. spruce does no cryptography: `ssh-keygen` and `gpg` verify the commit, and what is
//! compared here is the full fingerprint of the key they verified it with.
//!
//! ```toml
//! # .spruce/people.toml
//! [[people]]
//! name = "Ann"
//! email = "ann@example.com"
//! signing_key = "SHA256:EUrc0u15bOhmLU+rZZQggRUj8o+LVxjJooNiN33BkQ8"   # SSH: as `ssh-keygen -l` prints it
//!
//! [[people]]
//! name = "Bob"
//! email = "bob@example.com"
//! signing_key = "7D454E910DABCD116EAA78EF647DC7CEA10B42E3"             # OpenPGP: 40 (or 64) hex digits
//!
//! [[people]]
//! name = "Eve"
//! email = "eve@example.com"
//! signing_key = "revoked"                                              # had a key; nothing she signs counts
//!
//! [github]
//! signing_keys = ["968479A1AFF927E37D1A566BB5690EEEBB952194"]          # the key GitHub signs merged pull requests with
//! ```
//! An SSH signature brings its public key along; an OpenPGP one is verified with the public keys gpg has. Neither has to
//! be trusted for that: the fingerprint in the policy says which key it must be. When a key expires, or is revoked in
//! gpg's keyring, does not count: only the policy takes a key's right away, from that landing on.

use crate::error::{Error, Result, USAGE};
use crate::people::{self, People, Person};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// `signing_key` of someone whose key was taken away and who has no new one.
pub const REVOKED: &str = "revoked";

/// The full fingerprint of a key as the policy writes it: `SHA256:` and 43 base64 digits (SSH), or 40 or 64 hex digits
/// (OpenPGP, in capitals here). `None`: something else, such as a short key id.
pub fn fingerprint(s: &str) -> Option<String> {
    if let Some(hash) = s.strip_prefix("SHA256:") {
        let base64 = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/';
        return (hash.len() == 43 && hash.bytes().all(base64)).then(|| s.to_string());
    }
    (matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_uppercase())
}

/// The keys a people file names, checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Keys {
    /// `[github] signing_keys`: what they sign was merged on GitHub; they are nobody's personal key.
    pub github: Vec<String>,
}

impl Keys {
    /// Read them from the text of a people file; an error names `file`, and any key that is not a full fingerprint.
    pub fn parse(text: &str, file: &str) -> Result<Keys> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct File {
            github: GitHub,
            people: Vec<Person>,
        }
        #[derive(Deserialize, Default)]
        #[serde(default, deny_unknown_fields)]
        struct GitHub {
            signing_keys: Vec<String>,
        }
        let bad = |why: String| Error::new(USAGE, "bad_people", format!("{file}: {why}"));
        let full = "a full fingerprint is needed: SHA256:<43 characters> of an SSH key, or the 40 or 64 hex digits of an \
                    OpenPGP key without spaces";
        let f: File = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
        let github = f.github.signing_keys.iter();
        let github: Vec<String> = github
            .map(|k| fingerprint(k).ok_or_else(|| bad(format!("[github] signing_keys has \"{k}\": {full}"))))
            .collect::<Result<_>>()?;
        for p in &f.people {
            let Some(k) = p.signing_key.as_deref().filter(|k| *k != REVOKED) else { continue };
            let print = fingerprint(k)
                .ok_or_else(|| bad(format!("signing_key = \"{k}\" of {}: {full}; or \"revoked\"", p.name)))?;
            if github.contains(&print) {
                return Err(bad(format!("signing_key of {} is a key of [github]: GitHub's is nobody's own", p.name)));
            }
        }
        Ok(Keys { github })
    }
}

/// What the tools say of the signature of a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Found {
    /// The commit is not signed.
    Missing,
    /// It is what the holder of this key signed. `fingerprints`: of the key; of an OpenPGP subkey, the main key's after it.
    Good { format: &'static str, fingerprints: Vec<String> },
    /// The signature is not one of this commit, or cannot be read.
    Invalid { format: Option<&'static str>, why: String },
    /// Nobody can tell here: the public key or the program is missing.
    Unavailable { format: Option<&'static str>, why: String },
}

/// Who signed a landing, and whether that is who it says landed it.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Signature {
    /// `verified`: signed with the lander's own key; `not_authenticated`: nobody's own key is asked for, so who landed is
    /// what the commit says. With a key required, violations: `missing`, `wrong_key` (a valid signature with another key),
    /// `invalid`, `unavailable` (it could not be verified here), `revoked` (the lander has no key any more).
    pub status: String,
    /// The policy names a signing key for the lander.
    pub required: bool,
    /// The lander's own signature was verified.
    pub authenticated: bool,
    /// The entry of the people file the landing is judged as, `Name <email>`.
    pub participant: Option<String>,
    /// `ssh`, `openpgp` or `x509`, when the signature was looked at.
    pub format: Option<String>,
    /// The key of a valid signature.
    pub fingerprint: Option<String>,
    /// `personal` (the lander's own key) or `github` (a key of `[github]`); `None`: nobody the policy knows.
    pub signer: Option<String>,
    pub message: String,
}

impl Signature {
    /// The kind of the violation it is, with a key required.
    pub(crate) fn violation(&self) -> Option<String> {
        (self.required && !self.authenticated).then(|| format!("signature_{}", self.status))
    }
}

/// Judge a landing by `who` (its entry in the people file, if it has one). `find` verifies the commit; it is asked only
/// when the answer counts.
pub fn judge(who: Option<&Person>, keys: &Keys, find: impl FnOnce() -> Result<Found>) -> Result<Signature> {
    let participant = who.map(|p| format!("{} <{}>", p.name, p.email));
    let name = participant.clone().unwrap_or_else(|| "the lander".into());
    let own = who.and_then(|p| p.signing_key.as_deref());
    let mut s = Signature {
        status: "not_authenticated".into(),
        required: own.is_some(),
        authenticated: false,
        participant,
        format: None,
        fingerprint: None,
        signer: None,
        message: format!("the identity of {name} is not authenticated by a personal signature"),
    };
    if own.is_none() && keys.github.is_empty() {
        return Ok(s);
    }
    let found = find()?;
    if let Found::Good { format, fingerprints } = &found {
        let is = |k: &String| fingerprints.contains(k);
        let github = keys.github.iter().find(|k| is(k));
        // (a key of [github] is never someone's own, whatever their entry says)
        let personal = own.and_then(fingerprint).filter(|k| github.is_none() && is(k));
        s.format = Some(format.to_string());
        s.fingerprint = github.or(personal.as_ref()).or(fingerprints.last()).cloned();
        s.signer = github.map(|_| "github").or(personal.as_ref().map(|_| "personal")).map(String::from);
    }
    let key = s.fingerprint.clone().unwrap_or_default();
    let by_github = s.signer.as_deref() == Some("github");
    let Some(own) = own else {
        match found {
            Found::Good { .. } if by_github => s.message.push_str(&format!("; signed by GitHub ({key})")),
            Found::Good { .. } => s.message.push_str(&format!("; signed with a key the policy does not name ({key})")),
            Found::Missing => {}
            Found::Invalid { format, why } | Found::Unavailable { format, why } => {
                s.format = format.map(String::from);
                s.message.push_str(&format!("; its signature was not verified: {why}"));
            }
        }
        return Ok(s);
    };
    let (status, message) = match found {
        _ if own == REVOKED => ("revoked", format!("the signing key of {name} was revoked and no new one registered")),
        Found::Good { .. } if s.signer.as_deref() == Some("personal") => {
            s.authenticated = true;
            ("verified", format!("signed by {name} ({key})"))
        }
        Found::Good { .. } => {
            let whose = if by_github { "GitHub's key" } else { "another key" };
            ("wrong_key", format!("signed with {whose} ({key}), not with the one of {name} ({own})"))
        }
        Found::Missing => ("missing", format!("not signed; {name} signs with {own}")),
        Found::Invalid { format, why } => {
            s.format = format.map(String::from);
            ("invalid", format!("the signature is not valid ({why}); {name} signs with {own}"))
        }
        Found::Unavailable { format, why } => {
            s.format = format.map(String::from);
            ("unavailable", format!("the signature cannot be verified here ({why}); {name} signs with {own}"))
        }
    };
    (s.status, s.message) = (status.into(), message);
    Ok(s)
}

const SSH: &str = "ssh";
const OPENPGP: &str = "openpgp";

/// Verify the signature of a commit, `raw` as `git cat-file commit` gives it, with `ssh-keygen` or `gpg` (found in PATH).
/// Nothing is fetched and no config is read: not git's, not gpg's. `env`: more environment for them (`GNUPGHOME`).
pub fn verify_commit(raw: &[u8], sha256: bool, env: &[(String, String)]) -> Result<Found> {
    let (payload, signature) = match split(raw, sha256) {
        Ok(Some(s)) => s,
        Ok(None) => return Ok(Found::Missing),
        Err(why) => return Ok(Found::Invalid { format: None, why: why.into() }),
    };
    if signature.starts_with(b"-----BEGIN SSH SIGNATURE-----") {
        ssh(&payload, &signature, env)
    } else if signature.starts_with(b"-----BEGIN PGP ") {
        openpgp(&payload, &signature, env)
    } else if signature.starts_with(b"-----BEGIN SIGNED MESSAGE-----") {
        Ok(Found::Unavailable { format: Some("x509"), why: "X.509 signatures are not supported".into() })
    } else {
        Ok(Found::Invalid { format: None, why: "neither an SSH nor an OpenPGP signature".into() })
    }
}

/// A signature and what it is of, as git takes a commit apart: the commit without its signature headers.
type Signed = (Vec<u8>, Vec<u8>);

fn split(raw: &[u8], sha256: bool) -> std::result::Result<Option<Signed>, &'static str> {
    let ours: &[u8] = if sha256 { b"gpgsig-sha256 " } else { b"gpgsig " };
    let headers = raw.windows(2).position(|w| w == b"\n\n").map_or(raw.len(), |i| i + 1);
    let (mut payload, mut signature) = (vec![], None::<Vec<u8>>);
    // the signature header the line goes on with: ours, or the one for the other object format
    let mut inside = None::<bool>;
    for line in raw[..headers].split_inclusive(|&b| b == b'\n') {
        if let (Some(own), Some(more)) = (inside, line.strip_prefix(b" ")) {
            if let (true, Some(s)) = (own, &mut signature) {
                s.extend_from_slice(more);
            }
        } else if let Some(start) = line.strip_prefix(ours) {
            if signature.replace(start.to_vec()).is_some() {
                return Err("the commit has more than one");
            }
            inside = Some(true);
        } else if line.starts_with(b"gpgsig") {
            inside = Some(false);
        } else {
            inside = None;
            payload.extend_from_slice(line);
        }
    }
    payload.extend_from_slice(&raw[headers..]);
    Ok(signature.map(|s| (payload, s)))
}

/// A file only this user can read, gone when dropped: both programs want the signature in one.
struct TempFile(PathBuf);

impl TempFile {
    fn new(data: &[u8]) -> Result<TempFile> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
            let name = format!("spruce-sig-{}-{}-{now}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = std::env::temp_dir().join(name);
            match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(mut f) => {
                    let file = TempFile(path);
                    f.write_all(data)?;
                    return Ok(file);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run a verifier on `payload`; `Err`: why it could not be run to its end.
fn run(
    program: &str,
    args: &[&str],
    payload: &[u8],
    env: &[(String, String)],
) -> Result<std::result::Result<Output, String>> {
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.envs(env.iter().map(|(k, v)| (k, v))).env("LC_ALL", "C");
    let mut child = match crate::git::spawn(&mut c) {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Err(format!("{program} is not installed"))),
        Err(e) => return Ok(Err(format!("{program} cannot be run: {e}"))),
    };
    let mut stdin = child.stdin.take().expect("stdin piped");
    let data = payload.to_vec();
    let writer = std::thread::spawn(move || drop(stdin.write_all(&data)));
    let out = child.wait_with_output()?;
    let _ = writer.join();
    Ok(match out.status.code() {
        Some(_) => Ok(out),
        None => Err(format!("{program} was stopped by a signal")),
    })
}

/// The first line a program said, for a message.
fn said(program: &str, out: &Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("[GNUPG:]"));
    line.map_or_else(|| format!("{program} failed ({})", out.status), String::from)
}

/// The signature has the public key in it: `check-novalidate` verifies it with that one and names it, and asks nobody
/// whether to trust it.
fn ssh(payload: &[u8], signature: &[u8], env: &[(String, String)]) -> Result<Found> {
    let (format, program) = (Some(SSH), "ssh-keygen");
    let file = TempFile::new(signature)?;
    let path = file.0.to_string_lossy();
    let out = match run(program, &["-Y", "check-novalidate", "-n", "git", "-s", &path], payload, env)? {
        Ok(out) => out,
        Err(why) => return Ok(Found::Unavailable { format, why }),
    };
    if out.status.success() {
        // Good "git" signature with ED25519 key SHA256:...
        let text = String::from_utf8_lossy(&out.stdout);
        let good = text.lines().find_map(|l| l.strip_prefix("Good \"git\" signature with "));
        let key = good.and_then(|l| l.rsplit(' ').next()).filter(|k| k.starts_with("SHA256:")).and_then(fingerprint);
        return Ok(match key {
            Some(key) => Found::Good { format: SSH, fingerprints: vec![key] },
            None => Found::Unavailable { format, why: format!("{program} did not name the key") },
        });
    }
    let why = said(program, &out);
    // a version that cannot verify says how it is called
    let old = ["unknown option", "illegal option", "invalid option", "usage:", "Unsupported operation"];
    let all = String::from_utf8_lossy(&out.stderr);
    Ok(match old.iter().any(|o| all.contains(o)) {
        true => Found::Unavailable { format, why: format!("this {program} cannot verify signatures: {why}") },
        false => Found::Invalid { format, why },
    })
}

/// gpg says what it found in lines for programs (`--status-fd`, GnuPG's doc/DETAILS).
fn openpgp(payload: &[u8], signature: &[u8], env: &[(String, String)]) -> Result<Found> {
    let (format, program) = (Some(OPENPGP), "gpg");
    let file = TempFile::new(signature)?;
    let path = file.0.to_string_lossy();
    let offline = ["--no-autostart", "--disable-dirmngr", "--no-auto-key-retrieve"];
    let quiet = ["--no-options", "--batch", "--no-tty", "--lock-never", "--trust-model", "always", "--status-fd", "1"];
    let args = [&quiet[..], &offline, &["--verify", "--", &path, "-"]].concat();
    let out = match run(program, &args, payload, env)? {
        Ok(out) => out,
        Err(why) => return Ok(Found::Unavailable { format, why }),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let status: Vec<Vec<&str>> =
        text.lines().filter_map(|l| l.strip_prefix("[GNUPG:] ")).map(|l| l.split(' ').collect()).collect();
    let of = |name: &str| status.iter().filter(|l| l[0] == name).collect::<Vec<_>>();
    if !of("BADSIG").is_empty() {
        return Ok(Found::Invalid { format, why: "it does not match the commit".into() });
    }
    if let Some(e) = of("ERRSIG").first() {
        // ERRSIG <keyid> <pkalgo> <hashalgo> <class> <time> <rc> <fingerprint>; rc 9: no public key
        let key = e.get(7).filter(|k| k.len() >= 40).or(e.get(1)).unwrap_or(&"?");
        let why = match e.get(6) {
            Some(&"9") => format!("no public key {key} in gpg's keyring"),
            _ => format!("gpg cannot check a signature by {key}: {}", said(program, &out)),
        };
        return Ok(Found::Unavailable { format, why });
    }
    Ok(match of("VALIDSIG")[..] {
        // VALIDSIG <fingerprint> <date> <time> <expires> <version> 0 <pkalgo> <hashalgo> <class> <fingerprint of main key>
        [valid] => {
            let mut fingerprints: Vec<String> =
                [valid.get(1), valid.get(10)].into_iter().flatten().filter_map(|k| fingerprint(k)).collect();
            fingerprints.dedup();
            match fingerprints.is_empty() {
                true => Found::Unavailable { format, why: "gpg did not name the key".into() },
                false => Found::Good { format: OPENPGP, fingerprints },
            }
        }
        [_, _, ..] => Found::Invalid { format, why: "there is more than one".into() },
        [] if !of("NODATA").is_empty() => Found::Invalid { format, why: said(program, &out) },
        [] => Found::Unavailable { format, why: said(program, &out) },
    })
}

/// [`Keys`] and [`People`] of one people file.
pub(crate) fn parse(text: &str, file: &str) -> Result<(People, Keys)> {
    Ok((People::parse_file(text, file)?, Keys::parse(text, file)?))
}

/// The entry an agent's landing is judged as: exactly its address, as [`crate::agent_landing`] asks.
pub(crate) fn agent<'a>(people: &'a People, ident: &str) -> Option<&'a Person> {
    let email = people::split_ident(ident).1;
    people.people.iter().find(|p| !p.email.is_empty() && p.email.eq_ignore_ascii_case(&email))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SSH_KEY: &str = "SHA256:EUrc0u15bOhmLU+rZZQggRUj8o+LVxjJooNiN33BkQ8";
    const PGP_KEY: &str = "7D454E910DABCD116EAA78EF647DC7CEA10B42E3";

    #[test]
    fn only_full_fingerprints_are_keys() {
        assert_eq!(fingerprint(SSH_KEY).as_deref(), Some(SSH_KEY));
        assert_eq!(fingerprint(&PGP_KEY.to_lowercase()).as_deref(), Some(PGP_KEY));
        assert!(fingerprint(&"a1".repeat(32)).is_some());
        for bad in ["", "revoked", "647DC7CEA10B42E3", "SHA256:abc", &format!("{SSH_KEY}="), &format!("0x{PGP_KEY}")] {
            assert_eq!(fingerprint(bad), None, "{bad}");
        }
        let person = |key: &str| format!("[[people]]\nname = \"Ann\"\nsigning_key = \"{key}\"\n");
        for good in [SSH_KEY, PGP_KEY, "revoked"] {
            assert_eq!(Keys::parse(&person(good), "f").unwrap(), Keys::default());
        }
        let github = |key: &str| format!("[github]\nsigning_keys = [\"{key}\"]\n");
        assert_eq!(Keys::parse(&(person(SSH_KEY) + &github(PGP_KEY)), "f").unwrap().github, [PGP_KEY]);
        for bad in [
            person(""),
            person("647DC7CEA10B42E3"),
            person("Revoked"),
            github("B5690EEEBB952194"),
            github("revoked"),
            // GitHub's key is nobody's own
            person(PGP_KEY) + &github(&PGP_KEY.to_lowercase()),
            "[github]\nsigning_key = []".into(),
        ] {
            let e = Keys::parse(&bad, "people file").unwrap_err();
            assert!(e.slug == "bad_people" && e.message.starts_with("people file: "), "{bad}: {e:?}");
        }
    }

    #[test]
    fn a_commit_is_taken_apart_like_git_does() {
        let head = "tree 1\nauthor A\n";
        let sig = "gpgsig one\n two\n \n three\n";
        let other = "gpgsig-sha256 x\n y\n";
        let commit = |headers: &str| format!("{head}{headers}encoding x\n\ngpgsig in the message\n two\n").into_bytes();
        let of = |headers: &str, sha256| split(&commit(headers), sha256);
        let signed = |s: &str| Ok(Some((commit(""), s.as_bytes().to_vec())));
        assert_eq!(of("", false), Ok(None));
        assert_eq!(of(sig, false), signed("one\ntwo\n\nthree\n"));
        assert_eq!(of(&format!("{other}{sig}"), false), signed("one\ntwo\n\nthree\n"));
        assert_eq!(of(&format!("{sig}{other}"), true), signed("x\ny\n"));
        assert_eq!(of(other, false), Ok(None), "not of this object format");
        assert!(of(&format!("{sig}{sig}"), false).is_err());
    }
}
