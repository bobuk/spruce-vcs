//! What the project's remote has of journals and records already, who can read it there, and how to take away what says
//! too much.
//!
//! The commands that delete are told in the reason and in `publications.servers[].cleanup` of the JSON, never among the
//! commands of the check: those are for whoever wants to go on, and an agent may run them by itself. Neither `doctor`
//! nor `--fix` deletes a ref.

use super::remote::{self, Reach};
use super::*;
use spruce_vcs_core::publications::{self as core, Class, LIMITS, Server};

const ID: &str = "publications";
const R: &str = "repository";
/// Refs of one class, and commands, that are written out for a person; the JSON has all.
const SHOWN: usize = 20;
const COMMANDS: usize = 5;

/// `spruce doctor --part publications`: the `publications` object of the JSON, with the destination in one `line` and
/// whether the answer about it is `late`. Null when nothing can be published from here.
pub fn part(until: Instant) -> Value {
    let Some(repo) = crate::open_repo().ok().filter(|r| r.is_spruce() && r.has_remote()) else { return Value::Null };
    let (servers, mut to) = std::thread::scope(|s| {
        let servers = s.spawn(|| core::servers(&repo, until));
        let to = core::destination(&repo, until);
        (servers.join().unwrap_or_default(), to)
    });
    for url in to.json["push_urls"].as_array_mut().into_iter().flatten() {
        *url = json!(shown_url(url.as_str().unwrap_or_default()));
    }
    // (with several push URLs `git push <remote>` would ask each of them for refs only one has)
    let address = |s: &Server| if servers.len() == 1 { repo.remote.clone() } else { shown_url(&s.url) };
    let list: Vec<Value> = servers.iter().map(|s| server(s, &address(s))).collect();
    let dirty = list.iter().any(|s| s["cleanup"].as_array().is_some_and(|c| !c.is_empty()));
    json!({ "destination": to.json, "servers": list, "warning": dirty.then_some(LIMITS), "line": to.line,
            "late": to.late })
}

/// One push URL; `to`: how a command names it.
fn server(s: &Server, to: &str) -> Value {
    let url = shown_url(&s.url);
    let away = |why: Reach| {
        // unknown is not zero
        json!({ "url": url, "state": "unreachable", "error": why.word(), "counts": null, "refs": [], "cleanup": [],
                "only_there": [], "fetch_first": [] })
    };
    let there = match &s.found {
        Ok(Some(there)) => there,
        Ok(None) => return away(Reach::Timeout),
        Err(e) => return away(remote::sorted(&e.message, &s.url)),
    };
    let state = match () {
        _ if there.empty => "empty",
        _ if there.refs.is_empty() => "no_publications",
        _ => "published",
    };
    let mut counts = json!({});
    for c in Class::ALL {
        counts[c.key()] = json!(there.refs.iter().filter(|f| f.class == c).count());
    }
    let refs = there.refs.iter().map(|f| json!({ "ref": f.name, "kind": f.class.key(), "checked": !f.unread }));
    // (what nobody could look at may be a copy that is fine)
    let gone = there.refs.iter().filter(|f| f.class.is_unsafe() && !f.unread);
    let gone: Vec<&str> = gone.map(|f| f.name.as_str()).collect();
    let lost: Vec<&str> = there.refs.iter().filter(|f| f.only_there).map(|f| f.name.as_str()).collect();
    json!({ "url": url, "state": state, "error": null, "counts": counts, "refs": refs.collect::<Vec<_>>(),
            "cleanup": core::removal(to, &gone), "only_there": lost, "fetch_first": core::bringing(to, &lost) })
}

/// Run [`part`] with an ssh that asks nobody.
pub fn ask(root: &Path, urls: &[String], limit: Limit) -> Option<Value> {
    let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
    let ssh = remote::unasked(root, &urls, limit);
    let mut v = part_with(ID, root, limit, ssh.as_ref().map(|s| s.command.as_str())).filter(|v| !v.is_null())?;
    if ssh.is_some_and(|s| s.without_agent) {
        for s in v["servers"].as_array_mut().into_iter().flatten() {
            if s["error"] == Reach::Auth.word() {
                s["error"] = json!(Reach::MayAsk.word());
            }
        }
    }
    Some(v)
}

/// The `publications` object of the JSON; `None`: there is none here, or it was not found out.
pub fn facts(f: &Facts) -> Option<Value> {
    if f.is_spruce() && f.repo()?["has_remote"] != true {
        return Some(json!({ "destination": null, "servers": [], "warning": null }));
    }
    let mut v = f.publications.clone()?;
    for ours in ["line", "late"] {
        v.as_object_mut()?.remove(ours);
    }
    Some(v)
}

fn list<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    v[key].as_array().into_iter().flatten().collect()
}

/// The first of the commands `all`, for a person.
fn commands(all: &[&str]) -> Vec<String> {
    let mut told: Vec<String> = all.iter().take(COMMANDS).map(|c| format!("  {c}")).collect();
    if all.len() > COMMANDS {
        told.push(format!("  and {} more commands (--json has all)", all.len() - COMMANDS));
    }
    told
}

/// What `server` has, for a person. The refs others should not read are named, unless the repository is private.
fn lines(server: &Value, private: bool) -> Vec<String> {
    let at = server["url"].as_str().unwrap_or_default();
    match server["state"].as_str() {
        Some("published") => {}
        Some("empty") => return vec![format!("{at}: empty, nothing is published there")],
        Some("no_publications") => return vec![format!("{at}: no journals or records of spruce there")],
        _ => {
            let why = server["error"].as_str().unwrap_or("unknown");
            return vec![format!("{at}: cannot be reached ({why}), so what is published there is not known")];
        }
    }
    let mut lines = vec![format!("{at}:")];
    for c in Class::ALL {
        let of: Vec<&Value> = list(server, "refs").into_iter().filter(|r| r["kind"] == c.key()).collect();
        if of.is_empty() {
            continue;
        }
        let unread = of.iter().filter(|r| r["checked"] == false).count();
        let more = if unread > 0 { format!(" ({unread} not looked at: taken for the worse)") } else { String::new() };
        lines.push(format!("  {} {}{more}", of.len(), c.says()));
        if c.is_unsafe() && !private {
            lines.extend(of.iter().take(SHOWN).filter_map(|r| r["ref"].as_str()).map(|r| format!("    {r}")));
            if of.len() > SHOWN {
                lines.push(format!("    and {} more (--json has all)", of.len() - SHOWN));
            }
        }
    }
    lines
}

pub fn check(f: &Facts) -> Check {
    let Some(repo) = f.repo().filter(|_| f.is_spruce()) else {
        return Check::not_applicable(ID, R, "only a repository set up with spruce publishes journals and records");
    };
    if repo["has_remote"] != true {
        return Check::not_applicable(ID, R, "this repository has no remote: everything stays in this clone");
    }
    // `git ls-remote <remote>` asks where a fetch goes: when pushes go elsewhere, that is named
    let name = repo["remote"].as_str().unwrap_or_default();
    let same = repo["fetch_urls"] == repo["push_urls"];
    let look = |to: &str| format!("git ls-remote {} 'refs/spruce/*' 'refs/marks/*'", sh_quote(to));
    let Some(p) = &f.publications else {
        let c = Check::timed_out(ID, R, "the project's remote");
        return if same { c.run(look(name)) } else { c };
    };
    let servers = list(p, "servers");
    let to = &p["destination"];
    let private = to["visibility"] == "private";
    let away = servers.is_empty() || servers.iter().any(|s| s["state"] == "unreachable");
    let unread = servers.iter().flat_map(|s| list(s, "refs")).any(|r| r["checked"] == false);
    let any = servers.iter().any(|s| s["state"] == "published");
    let words =
        |key: &str| -> Vec<&str> { servers.iter().flat_map(|s| list(s, key)).filter_map(Value::as_str).collect() };
    let (cleanup, lost) = (words("cleanup"), words("only_there"));

    let mut why = vec![p["line"].as_str().unwrap_or_default().to_string()];
    why.extend(servers.iter().flat_map(|s| lines(s, private)));
    if !cleanup.is_empty() {
        if let Some(one) = lost.first() {
            // (a journal goes from a clone by itself when the server has it: `journal.prune_after`)
            why.push(format!(
                "{} of those that say too much were not found in this clone, like {one}: there may be no other full copy. \
                 Bring them here before they are deleted there:",
                lost.len()
            ));
            why.extend(commands(&words("fetch_first")));
        }
        if private {
            why.push(
                "before this repository is made public, take away what says too much: publications.servers[].cleanup of \
                 --json has the commands"
                    .into(),
            );
        } else {
            let who = match to["visibility"] == "public" {
                true => "everybody can read these. To take them away",
                false => "who can read these is not known. Unless that is only who should, take them away",
            };
            why.push(format!("{who} (the full ones in this clone stay):"));
            why.extend(commands(&cleanup));
        }
        why.push(LIMITS.into());
    }
    let why = why.join("\n");
    let c = match () {
        // (who can read them is known, or it is not)
        _ if !cleanup.is_empty() && to["visibility"] == "public" => Check::warning(ID, R, "exposed", why),
        _ if !cleanup.is_empty() && !private => Check::incomplete(ID, R, "may_be_exposed", why),
        _ if away => Check::incomplete(ID, R, "unreachable", why),
        _ if unread && !private => Check::incomplete(ID, R, "unread", why),
        _ if private => return Check::ok(ID, R, "private", why),
        _ if any => return Check::ok(ID, R, "anonymous", why),
        _ => return Check::ok(ID, R, "none", why),
    };
    let mut c = if away || unread { Check { status: Status::Incomplete, ..c } } else { c };
    for s in servers {
        let ask = look(if same { name } else { s["url"].as_str().unwrap_or_default() });
        if !c.commands.contains(&ask) {
            c = c.run(ask);
        }
    }
    c
}
