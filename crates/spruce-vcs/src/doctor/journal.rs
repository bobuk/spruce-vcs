//! The journal: what is set, where steps go and who may read them there, and which steps are not where they should be.

use super::remote::Seen;
use super::*;
use crate::transcripts::{self, Missing};
use spruce_vcs_core::{journal_gc, journal_spool, journal_sync, ops::paths, records};

const R: &str = "repository";

/// `spruce doctor --part contents`: what the core finds in the repository. A field that is not there was not found out.
pub fn contents_part() -> Value {
    let Ok(repo) = crate::open_repo() else { return Value::Null };
    let mut v = json!({});
    let lines = |out: &Out| out.human.trim().to_string();
    let mut out = Out::new("", json!({}));
    if paths::doctor(&repo, &mut out).is_ok() {
        v["tracked_secrets"] = out.data["tracked_secrets"].clone();
        (v["secret_lines"], v["secret_next"]) = (json!(lines(&out)), json!(out.next));
    }
    let mut out = Out::new("", json!({}));
    records::doctor(&repo, &mut out);
    (v["records"], v["record_lines"]) = (out.data["records"].clone(), json!(lines(&out)));
    let mut out = Out::new("", json!({}));
    journal_spool::doctor(&repo, &mut out);
    (v["unrecorded"], v["unrecorded_lines"]) = (out.data["unrecorded"].clone(), json!(lines(&out)));
    v
}

/// `spruce doctor --part journal`: steps the agents' own histories have and the journal lacks, and journals that were not
/// sent. Nothing is imported or sent.
pub fn missing_part(until: Instant) -> Value {
    let Ok(repo) = crate::open_repo() else { return Value::Null };
    let unsent = match journal_sync::unsent(&repo) {
        Ok(n) => json!({ "known": true, "sessions": n }),
        Err(_) => json!({ "known": false }),
    };
    json!({ "unsent": unsent, "missing": transcripts::missing(&repo, until).ok() })
}

/// `spruce doctor --part space`: how much the journals take, as `spruce journal stats` counts it, and how they are pruned.
/// Nothing is pruned.
pub fn space_part() -> Value {
    let Ok(repo) = crate::open_repo() else { return Value::Null };
    let mut out = Out::new("", json!({}));
    journal_gc::doctor(&repo, &mut out);
    json!({ "journal_space": out.data["journal_space"], "lines": out.human.trim() })
}

/// What a push sends of the journal: `journal.push`, or without one what follows from who can read the project's remote.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Push {
    All,
    Metadata,
    Nothing,
    /// The value that is set is none there is: nothing is sent.
    Bad,
    /// Who can read the remote decides, and that was not found out.
    Undecided,
}

impl Push {
    /// The value of `journal.push`.
    fn value(self) -> Option<&'static str> {
        match self {
            Push::All => Some("all"),
            Push::Metadata => Some("metadata"),
            Push::Nothing => Some("none"),
            Push::Bad | Push::Undecided => None,
        }
    }
}

/// What is known of the journal, sorted out once for the checks and the `journal` object.
struct Journal<'a> {
    config: &'a Value,
    enabled: bool,
    mode: Option<&'a str>,
    push: Push,
    /// Who decided that.
    by: &'a str,
    /// Steps leave this machine, by the configuration.
    sent: bool,
    seen: Option<Seen>,
    destination: Option<String>,
    missing: Option<Missing>,
    unsent: Option<Option<u64>>,
}

fn known(f: &Facts) -> Option<Journal<'_>> {
    let repo = f.repo().filter(|_| f.is_spruce())?;
    let config = &repo["journal"];
    let active = &config["active"];
    let mode = active["mode"].as_str();
    let seen = match mode {
        Some("remote") => f.journal_seen,
        Some("normal") => f.seen_by(),
        _ => None,
    };
    let answer = f.publications.as_ref().filter(|p| p["late"] != true);
    let decided = answer.and_then(|p| p["destination"]["journal"]["push"].as_str());
    let push = match config["push"].as_str().or(decided) {
        Some("all") => Push::All,
        Some("metadata") => Push::Metadata,
        Some("none") => Push::Nothing,
        Some(_) => Push::Bad,
        // (whatever a push is told, it is not told that this is private)
        None if seen == Some(Seen::Public) => Push::Metadata,
        None => Push::Undecided,
    };
    let by = config["push_by"].as_str().unwrap_or("by default");
    let to_project = mode == Some("normal") && repo["has_remote"] == true && repo["local_records"] != true;
    let enabled = config["enabled"] == true;
    let sent = enabled && !matches!(push, Push::Nothing | Push::Bad) && (to_project || mode == Some("remote"));
    let destination = match mode {
        Some("normal") if repo["has_remote"] == true => {
            repo["push_urls"].as_array().and_then(|u| u.first()).and_then(Value::as_str).map(shown_url)
        }
        Some("remote") => active["url"].as_str().map(shown_url),
        _ => None,
    };
    let part = f.journal.as_ref();
    let unsent = part.map(|p| &p["unsent"]).filter(|u| u["known"] == true).map(|u| u["sessions"].as_u64());
    let missing = part.and_then(|p| serde_json::from_value::<Option<Missing>>(p["missing"].clone()).ok().flatten());
    Some(Journal { config, enabled, mode, push, by, sent, seen, destination, missing, unsent })
}

/// The `journal` object of the JSON.
pub fn facts(f: &Facts) -> Value {
    let Some(j) = known(f) else { return Value::Null };
    let visibility = match j.seen {
        _ if !j.sent => Value::Null,
        Some(Seen::Public) => json!("public"),
        Some(Seen::Private) => json!("private"),
        Some(Seen::Path) => json!("path"),
        _ => json!("unknown"),
    };
    let m = j.missing.as_ref();
    json!({
        "enabled": j.enabled, "mode": j.mode.map_or(Value::Null, |m| json!(m)),
        "push": j.push.value(),
        "storage": j.config["active"]["dir"], "destination": j.destination, "sent": j.sent, "visibility": visibility,
        "unrecorded_steps": m.map(|m| m.steps), "affected_sessions": m.map(|m| m.sessions),
        "affected_subagents": m.map(|m| m.subagents), "unchecked_sessions": m.map(|m| m.unavailable),
        "unsent_sessions": j.unsent.flatten(),
    })
}

pub fn checks(f: &Facts) -> Vec<Check> {
    const IDS: [&str; 7] = [
        "journal.mode",
        "journal.delivery",
        "journal.content",
        "journal.queue",
        "journal.transcripts",
        "journal.unsent",
        "journal.space",
    ];
    let Some(j) = known(f) else {
        let why = "only a repository set up with spruce has a journal";
        return IDS.map(|id| Check::not_applicable(id, R, why)).into();
    };
    let me = me(f);
    let all = [
        mode_check(&j, &me),
        delivery_check(&j, &me),
        content_check(&j, &me),
        queue_check(f, &j, &me),
        transcripts_check(&j, &me),
        unsent_check(&j, &me),
        space_check(f, &me),
    ];
    all.into()
}

/// The file of a person's own settings, and what to put in it.
const HOW: &str = "in .git/spruce/config.toml";

fn mode_check(j: &Journal, me: &str) -> Check {
    const ID: &str = "journal.mode";
    if !j.enabled {
        return Check::ok(ID, R, "disabled", "journal.enabled is false: no step is kept");
    }
    let show = format!("{me} journal sources");
    let Some(mode) = j.mode else {
        let (outcome, why) = match j.config["problem"].as_str().unwrap_or_default() {
            "journal_mode" => ("bad_mode", "journal.mode is none of normal, local and remote"),
            "journal_remote_is_project" => (
                "remote_is_project",
                "journal.remote is the project's own repository: journals need a private one of their own",
            ),
            "journal_remote_substituted" => (
                "remote_substituted",
                "git's config leads journal.remote to another repository than the one that is set",
            ),
            "journal_remote" if j.config["remote_ignored"] == true => (
                "bad_remote",
                "journal.remote is only taken from your own settings, not from .spruce/config.toml of the project",
            ),
            "journal_remote" => ("bad_remote", "journal.remote is not set, or not an address journals can go to"),
            _ => ("unusable", "the place for the journal cannot be used"),
        };
        return Check::blocker(ID, R, outcome, format!("{why}: nothing can be kept until it is right {HOW}")).run(show);
    };
    let push = match (j.push, j.push.value()) {
        (Push::Bad, _) => {
            let why = format!("journal.push is none of all, metadata and none, so nothing is sent: correct it {HOW}");
            return Check::warning(ID, R, "bad_push", why).run(show);
        }
        (_, Some(push)) => format!("{push} ({})", j.by),
        (_, None) => "not set: who can read the project's remote decides".into(),
    };
    let what = match mode {
        "local" => "steps are kept in files of this clone",
        "remote" => "steps are kept in a git database of their own",
        _ => "steps are kept in the project's git objects",
    };
    let c = Check::ok(
        ID,
        R,
        if mode == "local" {
            "local"
        } else if mode == "remote" {
            "remote"
        } else {
            "normal"
        },
        format!("{what}; journal.push = {push}"),
    );
    match j.config["active"]["dir"].as_str() {
        Some(d) => c.at(d),
        None => c,
    }
}

fn delivery_check(j: &Journal, me: &str) -> Check {
    const ID: &str = "journal.delivery";
    if !j.sent {
        let why = match (j.enabled, j.mode) {
            (false, _) => "nothing is kept, so nothing is sent",
            (_, Some("local")) => "journal.mode = local: steps never leave this machine",
            (_, None) => "the place for the journal cannot be used: nothing is sent",
            _ if j.push == Push::Nothing => "journal.push = none: steps stay in this clone",
            _ if j.push == Push::Bad => "journal.push has a value there is not: nothing is sent",
            _ => "the project has no remote it shares with others: steps stay in this clone",
        };
        return Check::ok(ID, R, "never_sent", why);
    }
    let to = j.destination.as_deref().unwrap_or("its remote");
    let stop = format!("to keep them here set journal.push = \"none\" or journal.mode = \"local\" {HOW}");
    if j.push == Push::Metadata {
        // a copy made for everybody: who reads it is nothing to worry about
        let (outcome, who) = match j.seen {
            Some(Seen::Private) => ("private", "which is private"),
            Some(Seen::Path) => ("path", "a path"),
            Some(Seen::Public) => ("public", "which everybody can read"),
            _ => ("unknown", "handled as public, for it is not known who can read that"),
        };
        return Check::ok(ID, R, outcome, format!("pushes take copies without text or names to {to}, {who}; {stop}"));
    }
    match j.seen {
        Some(Seen::Private) => {
            Check::ok(ID, R, "private", format!("pushes take the journal to {to}, which is private"))
        }
        Some(Seen::Path) => Check::ok(ID, R, "path", format!("pushes take the journal to {to}, a path")),
        Some(Seen::Public) => {
            let why = format!("pushes take the journal to {to}, which everybody can read; {stop}");
            Check::warning(ID, R, "public", why).run(format!("{me} journal sources"))
        }
        _ => {
            let why =
                format!("pushes take the journal to {to}, and whether everybody can read that is not known; {stop}");
            Check::incomplete(ID, R, "unknown", why).run(format!("{me} journal sources"))
        }
    }
}

fn content_check(j: &Journal, me: &str) -> Check {
    const ID: &str = "journal.content";
    if !j.sent {
        return Check::not_applicable(ID, R, "no journal is sent");
    }
    match j.push {
        Push::Metadata => {
            let what = "only what kind of steps there were and when is sent, without text, names or files";
            return Check::ok(ID, R, "metadata", format!("journal.push = metadata ({}): {what}", j.by));
        }
        Push::Undecided => {
            let why = "journal.push is not set, so who can read the project's remote decides what is sent: all of it when \
                       that is private, copies without text or names otherwise. Its host did not answer in time";
            return Check::incomplete(ID, R, "timeout", why).run(format!("{me} journal sources"));
        }
        _ => {}
    }
    let what = "prompts, replies, commands with their output and snapshots of files";
    match j.seen {
        Some(Seen::Private | Seen::Path) => Check::ok(ID, R, "full", format!("all of it is sent: {what}")),
        seen => {
            let who = if seen == Some(Seen::Public) { "everybody can read" } else { "everybody may be able to read" };
            let why = format!(
                "FULL CONTENT is sent to a place {who}: {what}; for less set journal.push = \"metadata\" {HOW}. What was \
                 sent already stays there"
            );
            Check::warning(ID, R, "full_public", why).run(format!("{me} journal sources"))
        }
    }
}

/// The steps hooks could not write, which wait beside the journal.
fn queue_check(f: &Facts, j: &Journal, me: &str) -> Check {
    const ID: &str = "journal.queue";
    let Some(c) = &f.contents else { return Check::timed_out(ID, R, "the repository") };
    let sum = |k: &str| -> u64 { c["unrecorded"].as_array().into_iter().flatten().filter_map(|c| c[k].as_u64()).sum() };
    let said = c["unrecorded_lines"].as_str().unwrap_or_default().to_string();
    if sum("pending") > 0 {
        let why = format!("{said}\nthe next command of spruce that succeeds writes what waits (doctor only looks)");
        return Check::warning(ID, R, "waiting", why).run(format!("{me} journal"));
    }
    if sum("skipped") > 0 {
        let why = format!("{said}\nwhat was skipped is described there");
        return Check::warning(ID, R, "skipped", why).run(format!("{me} journal"));
    }
    if !j.enabled {
        return Check::not_applicable(ID, R, "no step is kept");
    }
    Check::ok(ID, R, "empty", "no step waits to be written")
}

fn transcripts_check(j: &Journal, me: &str) -> Check {
    const ID: &str = "journal.transcripts";
    if !j.enabled || j.mode.is_none() {
        return Check::not_applicable(ID, R, "no step is kept");
    }
    let resync = format!("{me} journal resync --all");
    let Some(m) = &j.missing else {
        return Check::timed_out(ID, R, "comparing the agents' histories with the journal").run(resync);
    };
    let mut why = vec![];
    if m.sessions > 0 {
        why.push(format!(
            "{} finished step(s) and the work of {} subagent(s) in {} session(s) are missing from the journal",
            m.steps, m.subagents, m.sessions
        ));
    }
    if m.unavailable > 0 {
        why.push(format!(
            "{} session(s) could not be compared: their history is gone, not one spruce reads, or time ran out",
            m.unavailable
        ));
    }
    if m.elsewhere > 0 {
        why.push(format!("{} session(s) belong to other worktrees, clones or journals", m.elsewhere));
    }
    if m.sessions > 0 {
        let c = Check::warning(ID, R, "missing_steps", why.join("\n")).run(resync);
        return if m.unavailable > 0 { Check { status: Status::Incomplete, ..c } } else { c };
    }
    if m.unavailable > 0 {
        return Check::incomplete(ID, R, "unavailable", why.join("\n")).run(format!("{me} journal sessions"));
    }
    why.insert(0, format!("the journal has every finished step of the {} session(s) compared", m.checked));
    Check::ok(ID, R, "complete", why.join("\n"))
}

fn unsent_check(j: &Journal, me: &str) -> Check {
    const ID: &str = "journal.unsent";
    if !j.sent {
        return Check::not_applicable(ID, R, "no journal is sent");
    }
    match j.unsent {
        None => Check::timed_out(ID, R, "comparing the journal with what was sent"),
        Some(None) => Check::not_applicable(ID, R, "no journal is sent"),
        Some(Some(0)) => Check::ok(ID, R, "sent", "every session was sent, as far as this clone knows"),
        Some(Some(n)) => {
            let why = format!("{n} session(s) have steps that are in the journal here and were not sent yet");
            Check::warning(ID, R, "unsent", why).run(format!("{me} push"))
        }
    }
}

/// The space journals take. What deletes them is not among the commands: an agent may run those by itself.
fn space_check(f: &Facts, me: &str) -> Check {
    const ID: &str = "journal.space";
    let Some(part) = &f.space else {
        return Check::timed_out(ID, R, "measuring the journals").run(format!("{me} journal stats"));
    };
    let (space, said) = (&part["journal_space"], part["lines"].as_str().unwrap_or_default());
    if !space["settings_error"].is_null() {
        return Check::warning(ID, R, "bad_settings", format!("{said}\ncorrect it {HOW}"));
    }
    let active = space["sources"].as_array().into_iter().flatten().find(|s| s["active"] == true);
    let (size, limit) = (active.and_then(|s| s["size_bytes"].as_u64()), space["settings"]["prune_max_bytes"].as_u64());
    if let (Some(size), Some(limit)) = (size, limit.filter(|l| *l > 0))
        && size > limit
    {
        let why =
            format!("{said}\nthe journals take more than journal.prune_max_bytes; what stays all the same, and why:");
        return Check::warning(ID, R, "over_limit", why).run(format!("{me} journal prune --auto --dry-run"));
    }
    Check::ok(ID, R, "measured", said)
}
