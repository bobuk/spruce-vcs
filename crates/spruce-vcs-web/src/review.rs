//! Review on the branch page: comments, the agent's steps, and actions (merge, request changes, comment,
//! close, reopen) as plain HTML forms. Whether the visitor may act is decided once per request (`auth.rs`), for the
//! forms and the POSTs alike; a POST needs the per-server CSRF token too. It answers with 303 back to the branch page,
//! carrying the outcome as a short-lived flash.

use super::auth::{self, Access, same};
use super::html::{ago, enc, esc, pill, text};
use spruce_vcs_core::error::{Error, Result};
use spruce_vcs_core::journal::{self, Event};
use spruce_vcs_core::journal_store::short_id;
use spruce_vcs_core::meta::{BranchMeta, Status};
use spruce_vcs_core::ops::{branch as branch_cmd, merge as merge_cmd};
use spruce_vcs_core::policy::{self, Blocker};
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::review::{self, Comment, Verdict};
use spruce_vcs_core::util::{one_line, short};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

struct Server {
    token: String,
    flashes: Mutex<HashMap<String, Flash>>,
}

#[derive(Clone)]
struct Flash {
    ok: bool,
    text: String,
    paths: Vec<String>,
    next: Vec<String>,
}

static SERVER: OnceLock<Server> = OnceLock::new();

/// Called once when the server starts listening.
pub fn init() -> Result<()> {
    let _ = SERVER.set(Server { token: auth::random_hex(16)?, flashes: Mutex::new(HashMap::new()) });
    Ok(())
}

fn token() -> &'static str {
    SERVER.get().map(|s| s.token.as_str()).unwrap_or("")
}

pub fn form(body: &[u8]) -> HashMap<String, String> {
    let dec = |s: &str| super::html::pct_decode(&s.replace('+', " "));
    String::from_utf8_lossy(body)
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (dec(k), dec(v)))
        .collect()
}

pub struct Resp {
    pub status: u16,
    pub body: String,
    pub location: Option<String>,
}

fn refuse(status: u16, msg: &str) -> Resp {
    Resp { status, body: msg.to_string(), location: None }
}

/// Handle a POST to `/branch/<name>/<action>`. `access` was decided before: Host, Origin and login are in it.
pub fn post(root: &Path, path: &str, access: Access, body: &[u8]) -> Resp {
    if !access.act {
        // whatever key came along
        return refuse(
            403,
            if access.guest() { "forbidden: log in first" } else { "forbidden: this server is read-only" },
        );
    }
    let Some(srv) = SERVER.get() else { return refuse(403, "forbidden") };
    let f = form(body);
    if srv.token.is_empty() || !f.get("token").is_some_and(|t| same(t, &srv.token)) {
        return refuse(403, "forbidden: missing or stale form token; reload the page");
    }
    let segs: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(super::html::pct_decode).collect();
    if let [j, session, step, fork] = segs.as_slice()
        && j == "journal"
        && fork == "fork"
    {
        return fork_step(srv, root, session, step, &f);
    }
    // `/branch/<name>/<action>`; the name may span several segments when its `/` was not encoded
    let [b, name @ .., action] = segs.as_slice() else { return refuse(404, "not found") };
    if b != "branch" || name.is_empty() || !["review", "merge", "close", "reopen"].contains(&action.as_str()) {
        return refuse(404, "not found");
    }
    let name = &name.join("/");
    let repo = match crate::open(root) {
        Ok(r) => r,
        Err(e) => return refuse(500, &e.message),
    };
    let field = |k: &str| f.get(k).map(|s| s.trim().to_string()).unwrap_or_default();
    let op_args = vec!["(viewer)".to_string(), action.clone(), name.clone()];
    let res = repo.op(action, &op_args, || match action.as_str() {
        "review" => {
            let verdict = match field("action").as_str() {
                "comment" => Verdict::Comment,
                "request_changes" => Verdict::RequestChanges,
                "approve" => Verdict::Approve,
                _ => return Err(Error::new(spruce_vcs_core::error::USAGE, "bad_action", "bad action")),
            };
            review::add(&repo, name, verdict, &field("text")).map(|_| match verdict {
                Verdict::Comment => "Comment added.".to_string(),
                Verdict::RequestChanges => "Changes requested; the branch is no longer ready.".to_string(),
                Verdict::Approve => "Approved.".to_string(),
            })
        }
        "merge" => merge_cmd::merge_in(&repo, name.clone(), &merge_cmd::MergeOpts::default()).map(|o| o.human),
        "close" => {
            let reason = Some(field("reason")).filter(|r| !r.is_empty());
            branch_cmd::close_in(&repo, vec![name.clone()], reason).map(|o| o.human)
        }
        "reopen" => branch_cmd::reopen_in(&repo, name.clone()).map(|o| o.human),
        _ => Err(Error::new(spruce_vcs_core::error::USAGE, "not_found", "not found")),
    });
    let flash = match res {
        Ok(t) => Flash { ok: true, text: t, paths: vec![], next: vec![] },
        Err(e) => flash_err(e),
    };
    Resp { status: 303, body: String::new(), location: Some(stash(srv, flash, &format!("/branch/{}", enc(name)))) }
}

/// POST `/journal/<session>/<step>/fork`: start a branch from that step's working tree (not checked out).
fn fork_step(srv: &Server, root: &Path, session: &str, step: &str, f: &HashMap<String, String>) -> Resp {
    let Ok(step) = step.parse::<u64>() else { return refuse(404, "not found") };
    let repo = match crate::open(root) {
        Ok(r) => r,
        Err(e) => return refuse(500, &e.message),
    };
    let summary = f.get("summary").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    // the summary is published with the task: it does not name a session that is not
    let own = spruce_vcs_core::journal_store::source_of(&repo, session) == spruce_vcs_core::journal_store::NORMAL;
    let of = if own { short_id(session) } else { "a session" };
    let summary = summary.unwrap_or_else(|| format!("From step {step} of {of}"));
    let args = vec!["(viewer)".to_string(), "fork".into(), session.to_string(), step.to_string()];
    let res = repo.op("start", &args, || {
        branch_cmd::start_from(
            &repo,
            &summary,
            None,
            branch_cmd::Place::Nowhere,
            branch_cmd::Origin::Step { session: Some(session.to_string()), step },
        )
    });
    match res {
        Ok(o) => {
            let name = o.data["branch"].as_str().unwrap_or_default().to_string();
            let text = format!("{}. Check it out with `spruce switch {name}`.", o.human);
            Resp {
                status: 303,
                body: String::new(),
                location: Some(stash(
                    srv,
                    Flash { ok: true, text, paths: vec![], next: vec![] },
                    &format!("/branch/{}", enc(&name)),
                )),
            }
        }
        Err(e) => {
            let back = format!("/journal/{}/{step}", enc(session));
            Resp { status: 303, body: String::new(), location: Some(stash(srv, flash_err(e), &back)) }
        }
    }
}

/// Keep a flash for the page at `path`; the URL to redirect to.
fn stash(srv: &Server, flash: Flash, path: &str) -> String {
    let Ok(id) = auth::random_hex(6) else { return path.to_string() };
    if let Ok(mut m) = srv.flashes.lock() {
        if m.len() > 200 {
            m.clear();
        }
        m.insert(id.clone(), flash);
    }
    format!("{path}?flash={id}")
}

/// "Start a branch from here" on a journal step page, for who may act.
pub fn fork_card(session: &str, step: u64) -> String {
    if !auth::current().act {
        return String::new();
    }
    format!(
        "<section class=\"card\"><h2>Start a branch from here</h2><form class=\"act\" method=\"post\" \
         action=\"/journal/{}/{step}/fork\">{}<input name=\"summary\" placeholder=\"What the new task is (optional)\">\
         <button class=\"primary\">Start branch</button><span class=\"muted\">Its first checkpoint is the working \
         tree after this step, on the main commit it was based on. Not checked out: <code>spruce switch</code> it.\
         </span></form></section>",
        enc(session),
        hidden_token()
    )
}

fn flash_err(e: Error) -> Flash {
    let paths = e.data["conflict_paths"]
        .as_array()
        .map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let e = *e.0;
    Flash { ok: false, text: e.message, paths, next: e.next }
}

// ---------- rendering ----------

/// The outcome of the last action, if the page was reached through its redirect.
pub fn flash(query: &str) -> String {
    if !auth::current().act {
        return String::new();
    }
    let Some(id) = super::html::qparam(query, "flash") else { return String::new() };
    let Some(f) = SERVER.get().and_then(|s| s.flashes.lock().ok().and_then(|m| m.get(&id).cloned())) else {
        return String::new();
    };
    let mut s =
        format!("<div class=\"hint flash{}\" role=\"status\"><span>{}", if f.ok { "" } else { " warn" }, esc(&f.text));
    if !f.paths.is_empty() {
        s.push_str(&format!(": {}", f.paths.iter().map(|p| format!("<code>{}</code>", esc(p))).collect::<String>()));
    }
    s.push_str("</span>");
    if !f.next.is_empty() {
        s.push_str(&format!("<code>{}</code>", f.next.iter().map(|n| esc(n)).collect::<Vec<_>>().join(" · ")));
    }
    s.push_str("</div>");
    s
}

/// "changes requested" pill for rows and the branch header.
pub fn pill_for(repo: &Repo, m: &BranchMeta) -> String {
    if review::changes_requested(repo, m) { pill("warn", "changes requested") } else { String::new() }
}

fn hidden_token() -> String {
    format!("<input type=\"hidden\" name=\"token\" value=\"{}\">", esc(token()))
}

fn comment_html(c: &Comment, current_head: &str) -> String {
    let (cls, what) = match c.verdict {
        Verdict::Comment => ("", String::new()),
        Verdict::RequestChanges => (" request", pill("warn", "requested changes")),
        Verdict::Approve => (" approve", pill("ready", "approved")),
    };
    let outdated = if c.head != current_head { "<span class=\"faint\">earlier push</span>" } else { "" };
    format!(
        "<div class=\"rc{cls}\"><div class=\"who\"><b>{}</b>{what}<span>at <a href=\"/commit/{}\"><code>{}</code></a></span>\
         {outdated}<span>{}</span></div><div class=\"rbody\">{}</div></div>",
        esc(&c.author),
        esc(&c.head),
        short(&c.head),
        ago(&c.time),
        text(&c.text)
    )
}

/// Comments plus the comment / request changes / approve form.
pub fn review_card(repo: &Repo, m: &BranchMeta) -> String {
    let r = review::read(&repo.git, &m.name);
    let head = review::head_of(repo, m);
    let mut inner = String::new();
    if let Some(i) = r.open_request(m, &head) {
        let c = &r.comments[i];
        inner.push_str(&format!(
            "<div class=\"hint warn\"><span>{} requested changes; open until an approval or the next push</span></div>",
            esc(&c.author)
        ));
    }
    if r.comments.is_empty() {
        inner.push_str("<div class=\"empty\">No review comments yet.</div>");
    } else {
        inner.push_str("<div class=\"rcs\">");
        for c in &r.comments {
            inner.push_str(&comment_html(c, &head));
        }
        inner.push_str("</div>");
    }
    let open = m.status == Status::Open;
    if !auth::current().act {
        return format!(
            "<section class=\"card\" id=\"review\"><h2>Review · {}</h2>{inner}</section>",
            r.comments.len()
        );
    }
    inner.push_str(&format!(
        "<form class=\"rform\" method=\"post\" action=\"/branch/{}/review\">{}\
         <textarea name=\"text\" rows=\"4\" placeholder=\"Leave a comment or say what to change…\"></textarea>\
         <div class=\"buttons\"><button name=\"action\" value=\"comment\">Comment</button>{}</div></form>",
        enc(&m.name),
        hidden_token(),
        if open {
            "<button name=\"action\" value=\"request_changes\" class=\"warn\">Request changes</button>\
             <button name=\"action\" value=\"approve\" class=\"primary\">Approve</button>"
        } else {
            ""
        }
    ));
    format!("<section class=\"card\" id=\"review\"><h2>Review · {}</h2>{inner}</section>", r.comments.len())
}

/// What the merge policy has against landing the branch, with what removes it; the way past it is the CLI's alone.
fn blockers_html(m: &BranchMeta, blockers: &[Blocker]) -> String {
    let items: String = blockers
        .iter()
        .map(|b| {
            let next: Vec<String> = b.next.iter().map(|n| format!("<code>{}</code>", esc(n))).collect();
            format!("<li data-blocker=\"{}\">{}: {}</li>", b.kind.as_str(), esc(&b.message), next.join(" · "))
        })
        .collect();
    format!(
        "<div class=\"hint warn\" id=\"blockers\"><div>It cannot land now:<ul>{items}</ul>\
         To land it anyway, on the command line: <code>spruce merge {} --override &quot;&lt;reason&gt;&quot;</code></div></div>",
        esc(&m.name)
    )
}

/// Merge / close / reopen. `blockers`: what the merge policy has against landing the branch as the page shows it; the
/// POST asks again.
pub fn actions_card(repo: &Repo, m: &BranchMeta, blockers: &[Blocker]) -> String {
    if !auth::current().act {
        return String::new();
    }
    let action = |what: &str| format!("/branch/{}/{what}", enc(&m.name));
    let inner = match m.status {
        Status::Open => {
            let has = |k| blockers.iter().any(|b| b.kind == k);
            let state = match (has(policy::BlockerKind::NotReady), has(policy::BlockerKind::ChangesRequested)) {
                (false, false) => "Marked ready by the agent.",
                (false, true) => "Marked ready, changes requested.",
                (true, true) => "Changes requested; not ready.",
                (true, false) => "Not marked ready yet.",
            };
            format!(
                "<form class=\"act\" method=\"post\" action=\"{}\">{}<button class=\"primary\">Squash-merge into {}</button>\
                 <span class=\"muted\">{state}</span></form>{}\
                 <form class=\"act\" method=\"post\" action=\"{}\">{}<input name=\"reason\" placeholder=\"Reason (optional)\">\
                 <button>Close</button></form>",
                action("merge"),
                hidden_token(),
                esc(&repo.main),
                if blockers.is_empty() { String::new() } else { blockers_html(m, blockers) },
                action("close"),
                hidden_token()
            )
        }
        Status::Closed => format!(
            "<form class=\"act\" method=\"post\" action=\"{}\">{}<button>Reopen</button><span class=\"muted\">{}</span></form>",
            action("reopen"),
            hidden_token(),
            esc(&m.closed_reason.as_ref().map(|r| format!("Closed: {r}")).unwrap_or_else(|| "Closed.".into()))
        ),
        Status::Merged => return String::new(),
    };
    format!("<section class=\"card\"><h2>Actions</h2>{inner}</section>")
}

fn step_label(e: &Event) -> String {
    let t = e.data["prompt"].as_str().or(e.data["text"].as_str()).unwrap_or(&e.summary);
    one_line(t, 90)
}

/// The agent's steps on this branch across its sessions, oldest first, each linking to its step page.
/// A task split off another (`spruce split`) also lists the source's steps from before the split.
pub fn steps_card(repo: &Repo, m: &BranchMeta, sessions: &[String]) -> String {
    const SHOW: usize = 80;
    let name = m.name.as_str();
    let split_at = super::pages::ts_ms(&m.created);
    let mut steps: Vec<(i64, String, Event)> = vec![];
    for s in sessions {
        for (_, e) in journal::read_events(repo, s).unwrap_or_default() {
            let from_source = m.split_from.is_some()
                && e.branch.as_deref() == m.split_from.as_deref()
                && super::pages::ts_ms(&e.time) <= split_at;
            if e.branch.as_deref() == Some(name) || from_source {
                steps.push((super::pages::ts_ms(&e.time), s.clone(), e));
            }
        }
    }
    steps.sort_by_key(|(t, _, e)| (*t, e.seq));
    let total = steps.len();
    let skipped = total.saturating_sub(SHOW);
    let mut rows = String::new();
    if skipped > 0 {
        rows.push_str(&format!("<div class=\"note\">{skipped} earlier steps are in the sessions below.</div>"));
    }
    for (_, s, e) in steps.iter().skip(skipped) {
        let dot = if e.changed { "<span class=\"dot\" title=\"changed files\"></span>" } else { "" };
        rows.push_str(&format!(
            "<a class=\"tool{}\" href=\"/journal/{}/{}\"><span class=\"seq\">#{}</span><span class=\"k {}\">{}</span>\
             <span class=\"sum\">{}</span><span class=\"time\">{}{dot}</span></a>",
            if e.kind == "prompt" && journal::is_user_prompt(e) { " is-prompt" } else { "" },
            enc(s),
            e.seq,
            e.seq,
            super::pages::kind_class(&e.kind),
            esc(&e.kind),
            esc(&step_label(e)),
            esc(e.time.get(11..16).unwrap_or(""))
        ));
    }
    let inner = if total == 0 {
        "<div class=\"empty\">No agent steps recorded on this branch.</div>".to_string()
    } else {
        format!("<div class=\"steps\">{rows}</div>")
    };
    format!("<section class=\"card\"><h2>Agent steps · {total}</h2>{inner}</section>")
}
