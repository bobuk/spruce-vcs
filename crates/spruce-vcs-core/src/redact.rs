//! Masking secrets in journal events and attachments (`journal.redact`, `journal.redact_patterns`).
//!
//! A rule replaces its whole match with `[REDACTED]`, or only the capture group named `secret` when it has one
//! (so `password = "hunter22"` becomes `password = "[REDACTED]"` and the reader still sees what was there).

use crate::error::{Error, Result, USAGE};
use regex::{Captures, Regex};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::OnceLock;

pub const MASK: &str = "[REDACTED]";

#[derive(Clone, Copy, PartialEq)]
enum Check {
    /// Always mask.
    None,
    /// Mask unless the value looks like code or a placeholder (`String`, `$DB_PASS`, `self.password`, `123`).
    Value,
    /// Like `Value`, and the value must look like a token (has a digit, or is long): `Bearer authentication` stays.
    Token,
}

struct Rule {
    /// Stable name of the rule: safe mode reports it as `secret/<id>` and exceptions name it.
    id: &'static str,
    re: Regex,
    check: Check,
}

const KEYS: &str = r"password|passwd|passphrase|secret|token|api[_\-]?key|access[_\-]?key|private[_\-]?key|[_\-]key\b|credentials?|\bdsn\b";

fn builtin() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let assignment = format!(
            r#"(?i)[a-z0-9_.\-]*(?:{KEYS})[a-z0-9_.\-]*\\?["']?\s*[:=]\s*\\?["']?(?P<secret>[^\s"'\\,;]{{6,}})"#
        );
        let rules: Vec<(&'static str, &str, Check)> = vec![
            // private key blocks, also cut short by output truncation (no END line)
            (
                "private-key",
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----(?:[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|[A-Za-z0-9+/=\s\\]*)",
                Check::None,
            ),
            ("aws-key-id", r"\b(?:AKIA|ASIA|ABIA|ACCA|AGPA|AIDA|AIPA|AROA|ANPA|ANVA|APKA)[0-9A-Z]{16}\b", Check::None),
            ("github-token", r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,}", Check::None),
            ("github-token", r"\bgithub_pat_[A-Za-z0-9_]{30,}", Check::None),
            ("gitlab-token", r"\bgl(?:pat|dt|rt|cbt|ptt|ft|imt|oas|soat|agent)-[A-Za-z0-9_\-]{20,}", Check::None),
            ("slack-token", r"\bxox[abposre]-[A-Za-z0-9\-]{10,}", Check::None),
            ("slack-token", r"\bxapp-\d-[A-Za-z0-9\-]{10,}", Check::None),
            ("slack-webhook", r"https://hooks\.slack\.com/(?:services|workflows|triggers)/[A-Za-z0-9/_\-]+", Check::None),
            ("sk-token", r"\bsk-[A-Za-z0-9_\-]{20,}", Check::None),
            ("stripe-key", r"\b[rs]k_(?:live|test)_[A-Za-z0-9]{16,}", Check::None),
            ("npm-token", r"\bnpm_[A-Za-z0-9]{36}\b", Check::None),
            ("google-api-key", r"\bAIza[0-9A-Za-z_\-]{35}", Check::None),
            // what `spruce serve relay pair` prints: whoever has it first gets into the viewer
            ("relay-code", r"\bspruce1:[A-Za-z0-9_\-]{80,}", Check::None),
            // JSON Web Tokens: header.payload.signature, both JSON parts start with `{"` = `eyJ`
            ("jwt", r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]*", Check::None),
            ("bearer-token", r"(?i)\bbearer\s+(?P<secret>[A-Za-z0-9._~+/\-]{8,}=*)", Check::Token),
            (
                "authorization",
                r#"(?i)\bauthorization\\?["']?\s*[:=]\s*\\?["']?\s*(?:basic|token|digest)\s+(?P<secret>[A-Za-z0-9._~+/\-]{8,}=*)"#,
                Check::Token,
            ),
            // credentials in URLs: scheme://user:password@host
            ("url-credentials", r#"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^/\s:@'"]+:(?P<secret>[^@\s/'"]+)@"#, Check::Value),
            // password=…, "api_key": "…", GITHUB_TOKEN=…, aws_secret_access_key = …
            ("assignment", &assignment, Check::Value),
        ];
        rules.into_iter().map(|(id, p, check)| Rule { id, re: Regex::new(p).expect("valid regex"), check }).collect()
    })
}

/// `.env` lines, also in a diff: every `KEY=value` is a secret when the text comes from an env file.
fn env_line() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"(?m)^[+\-]?[ \t]*(?:export[ \t]+)?[A-Za-z_][A-Za-z0-9_]*[ \t]*=[ \t]*["']?(?P<secret>[^\s"'#][^\r\n"']*)"#,
        )
        .expect("valid regex")
    })
}

/// Does a tool event touch an env file (`.env`, `.env.local`, `cat config/.env`)?
fn env_file_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"(?:^|[/\s'"=])\.env(?:\.[A-Za-z0-9_\-]+)?(?:$|[\s'";|&)])"#).expect("valid regex"))
}

fn plausible(v: &str, check: Check) -> bool {
    if check == Check::None {
        return true;
    }
    let lower = v.to_ascii_lowercase();
    let placeholder = v.starts_with(['$', '&', '*', '<', '{', '(', '%', '[', '@'])
        || v.contains(['(', ')', '[', ']', '<', '>', '{', '}'])
        || v.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_')
        || v == MASK
        || ["true", "false", "null", "none", "undefined", "required", "optional"].contains(&lower.as_str())
        || lower.contains("redacted")
        // a reference, not a value: self.password, config.api_token, process.env.SECRET
        || (v.contains('.') && ["password", "passwd", "secret", "token", "environ"].iter().any(|w| lower.contains(w)));
    if placeholder {
        return false;
    }
    let tokenish = v.chars().any(|c| c.is_ascii_digit()) || v.len() >= 24;
    let mixed = tokenish || v.chars().any(|c| !c.is_ascii_alphanumeric()) || v.len() >= 10;
    if check == Check::Token { tokenish } else { mixed }
}

fn apply<'a>(re: &Regex, check: Check, s: &'a str) -> Cow<'a, str> {
    re.replace_all(s, |c: &Captures| {
        let m = c.get(0).expect("whole match");
        match c.name("secret") {
            Some(sec) => {
                if !plausible(sec.as_str(), check) {
                    return m.as_str().to_string();
                }
                let (a, b) = (sec.start() - m.start(), sec.end() - m.start());
                format!("{}{MASK}{}", &m.as_str()[..a], &m.as_str()[b..])
            }
            None => MASK.to_string(),
        }
    })
}

/// A place a built-in rule recognises, for safe mode (`safe.rs`), which refuses what `redact` masks.
pub(crate) struct Hit {
    pub rule: &'static str,
    /// The secret itself (the whole match, or its `secret` group).
    pub range: std::ops::Range<usize>,
}

/// Every place the built-in rules would mask, but for those of `assignment` and `url-credentials` (safe mode judges
/// a password given to a name or in an address itself: here a wrong guess only masks a word, there it stops a commit).
pub(crate) fn hits(s: &str) -> Vec<Hit> {
    let mut found = vec![];
    for r in builtin().iter().filter(|r| r.id != "assignment" && r.id != "url-credentials") {
        for c in r.re.captures_iter(s) {
            let whole = c.get(0).expect("whole match");
            let m = c.name("secret").unwrap_or(whole);
            if c.name("secret").is_none() || plausible(m.as_str(), r.check) {
                found.push(Hit { rule: r.id, range: m.range() });
            }
        }
    }
    found
}

pub struct Redactor {
    extra: Vec<Regex>,
    /// Masks nothing.
    off: bool,
}

impl Redactor {
    /// Built-in rules plus `journal.redact_patterns` (regexes; a `(?P<secret>…)` group masks only that part).
    pub fn new(extra: &[String]) -> Result<Redactor> {
        let extra = extra
            .iter()
            .map(|p| {
                Regex::new(p).map_err(|e| {
                    Error::new(USAGE, "bad_redact_pattern", format!("journal.redact_patterns: bad regex '{p}': {e}"))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Redactor { extra, off: false })
    }

    /// One that changes nothing: safe mode looks at texts as they came.
    pub(crate) fn off() -> Redactor {
        Redactor { extra: vec![], off: true }
    }

    pub fn redact(&self, s: &str) -> String {
        if self.off {
            return s.to_string();
        }
        let mut out = s.to_string();
        for r in builtin() {
            if let Cow::Owned(o) = apply(&r.re, r.check, &out) {
                out = o;
            }
        }
        for re in &self.extra {
            if let Cow::Owned(o) = apply(re, Check::None, &out) {
                out = o;
            }
        }
        out
    }

    /// Text read from (or written to) an env file: mask every value, then the usual rules.
    pub fn redact_env(&self, s: &str) -> String {
        self.redact(&apply(env_line(), Check::None, s))
    }

    /// Redact every string in an event payload; tool events on env files get every `KEY=value` masked.
    pub fn redact_value(&self, v: &mut Value) {
        let env = touches_env_file(v);
        walk_strings(v, &|s| if env { self.redact_env(s) } else { self.redact(s) });
    }
}

fn touches_env_file(data: &Value) -> bool {
    let input = &data["input"];
    // every agent names its arguments its own way (Antigravity: `Path`, `CommandLine`)
    let named =
        ["file_path", "path", "notebook_path", "command", "absolute_path", "target_file", "Path", "CommandLine"]
            .iter()
            .filter_map(|k| input[*k].as_str());
    // Codex: {"changes": {"<path>": {…}}}
    let changed = input["changes"].as_object().into_iter().flat_map(|c| c.keys()).map(String::as_str);
    named.chain(changed).any(|s| env_file_re().is_match(s))
}

pub fn walk_strings(v: &mut Value, f: &dyn Fn(&str) -> String) {
    match v {
        Value::String(s) => *s = f(s),
        Value::Array(a) => a.iter_mut().for_each(|x| walk_strings(x, f)),
        Value::Object(o) => o.values_mut().for_each(|x| walk_strings(x, f)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn r(s: &str) -> String {
        Redactor::new(&[]).unwrap().redact(s)
    }

    #[test]
    fn tokens() {
        let cases = [
            "AKIAIOSFODNN7EXAMPLE",
            "ghp_0123456789abcdefghijABCDEFGHIJ0123",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz",
            "glpat-AbCdEf0123456789xYz-_q",
            "xoxb-123456789012-abcdefghijkl",
            "xapp-1-A0123456789-abcdefghij",
            "https://hooks.slack.com/services/T000/B000/XXXXXXXX",
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz",
            "spruce1:AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA_-aa",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        ];
        for c in cases {
            let out = r(&format!("x {c} y"));
            assert_eq!(out, format!("x {MASK} y"), "{c}");
        }
    }

    #[test]
    fn assignments_and_headers() {
        assert_eq!(r("password=hunter22"), format!("password={MASK}"));
        assert_eq!(r(r#"{"api_key": "abc123def456"}"#), format!(r#"{{"api_key": "{MASK}"}}"#));
        assert_eq!(r(r#"\"db_password\": \"s3cr3t!x\""#), format!(r#"\"db_password\": \"{MASK}\""#));
        assert_eq!(
            r("aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            format!("aws_secret_access_key = {MASK}")
        );
        assert_eq!(r("GITHUB_TOKEN=abcdef123456"), format!("GITHUB_TOKEN={MASK}"));
        assert_eq!(r("Authorization: Bearer abc.def-123456"), format!("Authorization: Bearer {MASK}"));
        assert_eq!(r("Authorization: Basic dXNlcjpwYXNzd29yZA=="), format!("Authorization: Basic {MASK}"));
        assert_eq!(r("postgres://app:hunter22@db/x"), format!("postgres://app:{MASK}@db/x"));
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(r(&format!("k: {key} end")), format!("k: {MASK} end"));
        assert_eq!(r("-----BEGIN RSA PRIVATE KEY-----\\nMIIEpAIBAAKCAQEA"), MASK);
    }

    #[test]
    fn leaves_code_and_prose_alone() {
        for s in [
            "fn login(password: String) -> bool",
            "let password = self.password.clone();",
            "max_tokens: 100000",
            "password=$DB_PASSWORD",
            "use a bearer token for authentication",
            "Bearer authentication is configured",
            "token: Option<String>",
        ] {
            assert_eq!(r(s), s);
        }
    }

    #[test]
    fn env_files_and_extra_patterns() {
        let red = Redactor::new(&["ACME-[0-9]{4}".into(), "pin=(?P<secret>[0-9]+)".into()]).unwrap();
        assert_eq!(red.redact("id ACME-1234, pin=9876"), format!("id {MASK}, pin={MASK}"));
        assert!(Redactor::new(&["(".into()]).is_err());
        let mut v = json!({ "input": { "file_path": "/app/.env" }, "output": "PORT=8080\nexport DB_HOST=db.local\n" });
        red.redact_value(&mut v);
        assert_eq!(v["output"], format!("PORT={MASK}\nexport DB_HOST={MASK}\n"));
        let mut v = json!({ "input": { "file_path": "/app/main.rs" }, "output": "PORT=8080" });
        red.redact_value(&mut v);
        assert_eq!(v["output"], "PORT=8080");
        let mut v = json!({ "input": { "changes": { "/app/.env": { "type": "update", "unified_diff": "@@ -1 +1 @@\n-PORT=8080\n+PORT=9090\n" } } } });
        red.redact_value(&mut v);
        let diff = &v["input"]["changes"]["/app/.env"]["unified_diff"];
        assert_eq!(*diff, format!("@@ -1 +1 @@\n-PORT={MASK}\n+PORT={MASK}\n"));
        let mut v = json!({ "input": { "CommandLine": "cat .env" }, "output": "PORT=8080" });
        red.redact_value(&mut v);
        assert_eq!(v["output"], format!("PORT={MASK}"));
    }

    #[test]
    fn idempotent() {
        let s = "password=hunter22 Bearer abc123456789 AKIAIOSFODNN7EXAMPLE";
        assert_eq!(r(&r(s)), r(s));
    }
}
