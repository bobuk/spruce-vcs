use super::diff::{self, Place, diff};
use super::graph::{self, Opts};
use super::html::{ago, diffstat, enc, esc, json_block, page, pill, qparam, text};
use super::overlap::{self as ov, Overlaps};
use super::threads::Comments;
use serde_json::Value;
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::{self, Event};
use spruce_vcs_core::journal_store::{self, short_id};
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::util::{first_line, one_line, short};
use std::path::Path;

pub(super) type Page = Result<Option<String>>;

pub fn route(repo: &Repo, segs: &[String], query: &str) -> Page {
    let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
    match segs.as_slice() {
        [] => overview(repo),
        ["history"] => history(repo, query),
        ["ops"] => ops(repo),
        ["locks"] => locks(repo),
        ["marks"] => super::marks::list_page(repo),
        ["mark", name] => super::marks::page(repo, name),
        ["branches"] => branches(repo, query),
        // a branch name may hold `/` (`cm/t1`): links encode it as %2F, a typed path takes the rest of the segments
        ["branch", rest @ ..] if !rest.is_empty() => branch(repo, &rest.join("/"), query),
        ["commit", sha] => commit(repo, sha, query),
        ["journal"] => sessions(repo),
        ["journal", id] | ["session", id] => session(repo, id),
        ["journal", id, n] | ["session", id, n] => step(repo, id, n, query),
        ["why"] => why(repo, None, query),
        ["why", rest @ ..] => why(repo, Some(rest.join("/")), query),
        ["usage"] => super::usage::page_html(repo, &repo_name(&repo.root), query),
        ["search"] => super::search::page_html(repo, query),
        ["tree"] => tree(repo, "main", ""),
        ["tree", rev, rest @ ..] => tree(repo, rev, &rest.join("/")),
        _ => Ok(None),
    }
}

/// The form for the one-time code; `next` is where the visitor was going, a path of this server.
pub fn login(next: &str, error: Option<&str>) -> String {
    let error = error.map(|e| format!("<div class=\"hint warn\" role=\"alert\"><span>{}</span></div>", esc(e)));
    super::html::bare_page(
        "Log in",
        &format!(
            "{}<section class=\"card\"><h2>One-time code</h2><div class=\"note\">The terminal where \
             <code>spruce serve</code> was started shows it. It works once, for 10 minutes.</div>\
             <form class=\"act\" method=\"post\" action=\"/login\"><input type=\"hidden\" name=\"next\" value=\"{1}\">\
             <input type=\"password\" name=\"code\" autocomplete=\"one-time-code\" aria-label=\"One-time code\" \
             required autofocus><button class=\"primary\">Log in</button></form>\
             <div class=\"note\">Logged in already, and came here from another site? <a href=\"{1}\" style=\"text-decoration:underline\">Go on</a></div></section>",
            error.unwrap_or_default(),
            esc(next)
        ),
    )
}

/// For who came over plain HTTP from the network: no form, a code must not travel this way.
pub fn network_setup(public_url: Option<&str>) -> String {
    let how = match public_url {
        Some(u) => format!("<p>Log in at <a href=\"{0}/login\">{0}</a>.</p>", esc(u)),
        None => {
            "<p>To log in from the network, put an HTTPS reverse proxy in front of the viewer, on the same machine, \
                 and start it with</p><pre class=\"block\">spruce serve --public-url https://host[:port]</pre>\
                 <p>The README of spruce has a proxy configuration that works, under \u{201c}The viewer from the \
                 network\u{201d}.</p>"
                .to_string()
        }
    };
    super::html::bare_page(
        "No login here",
        &format!(
            "<section class=\"card\"><h2>Plain HTTP</h2><div class=\"body\"><p>This address is not encrypted, so the \
             viewer takes no login code on it.</p>{how}<p>On the machine it runs on, the viewer needs no login: open it \
             at its local address.</p></div></section>"
        ),
    )
}

/// A repository is called as its folder.
pub(super) fn repo_name(root: &Path) -> String {
    root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into())
}

pub(super) fn layout(repo: &Repo, active: &str, title: &str, body: String) -> Page {
    Ok(Some(page(&repo_name(&repo.root), active, title, &body)))
}

// ---------- git data ----------

pub(super) struct Commit {
    pub sha: String,
    pub author: String,
    pub time: String,
    pub ts: i64,
    pub parents: usize,
    pub subject: String,
    pub body: String,
    pub branch: String,
    pub stat: String,
}

pub(super) fn log(repo: &Repo, args: &[&str]) -> Result<Vec<Commit>> {
    let mut a = vec![
        "log",
        "--shortstat",
        "--format=%x1e%H%x1f%an%x1f%aI%x1f%s%x1f%(trailers:key=Spruce-Branch,valueonly,separator=)%x1f%ct%x1f%P%x1f%b%x1d",
    ];
    a.extend_from_slice(args);
    let out = repo.git.run(&a)?;
    Ok(out
        .split('\x1e')
        .filter(|c| !c.trim().is_empty())
        .filter_map(|chunk| {
            let (rec, stat) = chunk.split_once('\x1d').unwrap_or((chunk, ""));
            let f: Vec<&str> = rec.splitn(8, '\x1f').collect();
            (f.len() == 8).then(|| Commit {
                sha: f[0].into(),
                author: f[1].into(),
                time: f[2].into(),
                subject: f[3].into(),
                branch: f[4].trim().into(),
                ts: f[5].trim().parse().unwrap_or(0),
                parents: f[6].split_whitespace().count(),
                body: f[7].into(),
                stat: stat.trim().into(),
            })
        })
        .collect())
}

fn strip_trailers(body: &str) -> (String, Vec<(String, String)>) {
    let mut trailers = vec![];
    let mut lines: Vec<&str> = body.trim_end().lines().collect();
    while let Some(l) = lines.last() {
        match l.split_once(": ") {
            Some((k, v)) if k.starts_with("Spruce-") || k == "Co-Authored-By" => {
                trailers.insert(0, (k.to_string(), v.to_string()));
                lines.pop();
            }
            _ => break,
        }
    }
    (lines.join("\n").trim().to_string(), trailers)
}

fn shortstat(repo: &Repo, a: &str, b: &str) -> String {
    repo.git.run(&["diff", "--shortstat", a, b]).unwrap_or_default()
}

fn branch_head(repo: &Repo, m: &BranchMeta) -> String {
    repo.remote_head(&m.name).unwrap_or_else(|| m.head.clone())
}

fn merge_base(repo: &Repo, head: &str) -> Option<String> {
    repo.main_head().and_then(|mh| repo.git.run(&["merge-base", &mh, head]).ok())
}

/// The diff between two commits, whatever the git config says.
fn diff_of(repo: &Repo, from: &str, to: &str) -> Result<String> {
    let args = [&spruce_vcs_core::threads::DIFF[..], &[from, to, "--"]].concat();
    Ok(String::from_utf8_lossy(&repo.git.run_bytes(&args, None)?).into_owned())
}

/// The stack around a branch: what it is stacked on, and the open branches stacked on it.
fn stack_card(repo: &Repo, m: &BranchMeta) -> String {
    let all: Vec<BranchMeta> = meta::list(&repo.git).unwrap_or_default().into_iter().map(|(m, _)| m).collect();
    let children: Vec<&BranchMeta> =
        all.iter().filter(|c| c.parent.as_deref() == Some(m.name.as_str()) && c.status == Status::Open).collect();
    let parent = m.parent.as_ref().and_then(|p| all.iter().find(|x| &x.name == p));
    if parent.is_none() && children.is_empty() {
        return String::new();
    }
    let row = |b: &BranchMeta, rel: &str| {
        format!(
            "<a class=\"row\" href=\"/branch/{}\"><div class=\"title\">{}</div><div class=\"sub\"><span>{rel}</span>\
             <code>{}</code></div><div class=\"side\">{}</div></a>",
            enc(&b.name),
            esc(first_line(&b.description)),
            esc(&b.name),
            status_pills(repo, b)
        )
    };
    let mut rows = String::new();
    if let Some(p) = parent {
        rows.push_str(&row(p, "stacked on"));
        if p.status != Status::Open {
            rows.push_str(&format!(
                "<div class=\"note\">{} is {}: <code>spruce pull</code> in this branch replays its own changes onto {}.</div>",
                esc(&p.name),
                p.status.as_str(),
                esc(&repo.main)
            ));
        }
    }
    for c in children {
        rows.push_str(&row(c, "stacked on this"));
    }
    card("Stack", None, rows)
}

fn resolve(repo: &Repo, rev: &str) -> Option<String> {
    if rev == "main" || rev == repo.main {
        return repo.main_head();
    }
    if let Some(h) = repo.remote_head(rev) {
        return Some(h);
    }
    if let Ok(Some((m, _))) = meta::read(&repo.git, rev) {
        return Some(m.head);
    }
    if rev.len() >= 4 && rev.len() <= 64 && rev.chars().all(|c| c.is_ascii_hexdigit()) {
        return repo.git.rev(rev);
    }
    None
}

// ---------- rows ----------

fn status_pills(repo: &Repo, m: &BranchMeta) -> String {
    let p = if meta::is_ready(repo, m) { pill("ready", "ready") } else { pill(m.status.as_str(), m.status.as_str()) };
    let c = if m.conflicts.is_empty() || m.status != Status::Open {
        String::new()
    } else {
        pill("warn", &format!("conflicted {}", m.conflicts.len()))
    };
    let st = if m.structural.is_empty() {
        String::new()
    } else {
        format!(
            "<span title=\"merged by declarations: {}\">{}</span>",
            esc(&m.structural.join(", ")),
            pill("plain", "structural merge")
        )
    };
    p + &c + &st + &super::review::pill_for(repo, m)
}

/// Every file lock of open branches.
fn locks(repo: &Repo) -> Page {
    let locks = spruce_vcs_core::locks::held(repo);
    let rows: String = locks.iter().map(lock_row).collect();
    let required = &repo.config.locks.required;
    let body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/branches\">Branches</a> / locks</div><h1>File locks</h1>\
         <div class=\"line\"><span>{} held</span>{}</div></div>{}",
        locks.len(),
        if required.is_empty() {
            String::new()
        } else {
            format!("<span>lock required for <code>{}</code></span>", esc(&required.join(" ")))
        },
        card(
            "Locks",
            None,
            if rows.is_empty() {
                "<div class=\"empty\">No locks. <code>spruce lock PATH</code> takes one.</div>".into()
            } else {
                rows
            }
        )
    );
    layout(repo, "Branches", "locks", body)
}

fn lock_row(l: &spruce_vcs_core::locks::Lock) -> String {
    format!(
        "<a class=\"row\" href=\"/branch/{}\"><div class=\"title\"><code>{}</code></div><div class=\"sub\"><span>{}</span>\
         <span>{}</span><span>{}</span>{}</div></a>",
        enc(&l.branch),
        esc(&l.path),
        esc(&l.branch),
        esc(l.owner.split(" <").next().unwrap_or(&l.owner)),
        ago(&l.time),
        if l.reason.is_empty() { String::new() } else { format!("<span>{}</span>", esc(&l.reason)) }
    )
}

/// Locks the branch holds.
fn locks_card(repo: &Repo, m: &BranchMeta) -> String {
    let mine: Vec<spruce_vcs_core::locks::Lock> =
        spruce_vcs_core::locks::held(repo).into_iter().filter(|l| l.branch == m.name).collect();
    if mine.is_empty() {
        return String::new();
    }
    card(&format!("Locks · {}", mine.len()), Some(("/locks", "all locks")), mine.iter().map(lock_row).collect())
}

/// Revisions (heads it was marked ready at), with interdiff links; "since last review" when a review exists.
fn revisions_card(repo: &Repo, m: &BranchMeta) -> String {
    use spruce_vcs_core::revisions;
    let reviewed = revisions::reviewed_head(repo, &m.name);
    if m.revisions.is_empty() && reviewed.is_none() {
        return String::new();
    }
    let head = repo.remote_head(&m.name).unwrap_or_else(|| m.head.clone());
    let mut rows = String::new();
    if let Some(r) = reviewed.as_ref().filter(|r| **r != head)
        && let Ok(d) = revisions::interdiff(repo, &m.name, Some(r), Some("head"))
    {
        rows.push_str(&format!(
            "<a class=\"row\" href=\"/branch/{}?interdiff={}..head\"><div class=\"title\">Changes since the last review</div>\
             <div class=\"sub\"><span>{} file(s)</span>{}</div><div class=\"side\">{}</div></a>",
            enc(&m.name),
            r,
            d.files.len(),
            if d.rebased { "<span>main's changes left out</span>" } else { "" },
            diffstat(&d.stat)
        ));
    }
    for (i, r) in m.revisions.iter().enumerate().rev() {
        let link = match i {
            0 => String::new(),
            _ => format!(
                "<a href=\"/branch/{}?interdiff={}..{}\">vs #{}</a>",
                enc(&m.name),
                m.revisions[i - 1].n,
                r.n,
                m.revisions[i - 1].n
            ),
        };
        rows.push_str(&format!(
            "<div class=\"row\"><div class=\"title\">Revision {}</div><div class=\"sub\"><code>{}</code><span>{}</span>{}{}</div>\
             <div class=\"side\">{link}</div></div>",
            r.n,
            short(&r.head),
            ago(&r.time),
            if reviewed.as_deref() == Some(r.head.as_str()) { "<span>reviewed</span>" } else { "" },
            if i > 0 && m.revisions[i - 1].desc != r.desc { "<span>description changed</span>" } else { "" }
        ));
    }
    card(&format!("Revisions · {}", m.revisions.len()), None, rows)
}

/// Files a merge into the branch left conflicted, still to resolve.
fn conflicts_card(m: &BranchMeta) -> String {
    if m.conflicts.is_empty() || m.status != Status::Open {
        return String::new();
    }
    let rows: String = m
        .conflicts
        .iter()
        .map(|c| {
            format!(
                "<div class=\"row\"><div class=\"title\"><code>{}</code></div><div class=\"sub\"><span>merging {}</span>\
                 <span>{}</span></div></div>",
                esc(&c.path),
                esc(&c.with),
                if c.markers { "committed with conflict markers" } else { "no markers: resolve by name" }
            )
        })
        .collect();
    card(
        &format!("Conflicted · {}", m.conflicts.len()),
        None,
        format!(
            "{rows}<div class=\"note\">Edit the files, then <code>spruce resolve</code>; the branch cannot be \
             marked ready or merged until then.</div>"
        ),
    )
    .replacen("<section class=\"card\">", "<section class=\"card attn\">", 1)
}

fn branch_row(repo: &Repo, m: &BranchMeta, overlaps: &Overlaps, checks: &super::checks::ByTask) -> String {
    let title = first_line(&m.description);
    let stat =
        spruce_vcs_core::threads::range(repo, m).map(|(a, b)| diffstat(&shortstat(repo, &a, &b))).unwrap_or_default();
    format!(
        "<a class=\"row\" href=\"/branch/{}\"><div class=\"title\">{}</div>\
         <div class=\"sub\"><code>{}</code><span>{}</span><span>{}</span>{}</div>\
         <div class=\"side\">{stat}{}{}{}</div></a>",
        enc(&m.name),
        esc(if title.is_empty() { &m.name } else { title }),
        esc(&m.name),
        esc(&m.author),
        ago(&m.created),
        match (&m.parent, m.status) {
            (Some(p), Status::Open) => format!("<span>stacked on {}</span>", esc(p)),
            _ => String::new(),
        },
        ov::marker(overlaps, &m.name),
        super::checks::pills(checks, &m.name),
        status_pills(repo, m)
    )
}

fn commit_row(c: &Commit) -> String {
    let branch = if c.branch.is_empty() { String::new() } else { format!("<span>⑂ {}</span>", esc(&c.branch)) };
    format!(
        "<a class=\"row\" href=\"/commit/{}\"><div class=\"title\">{}</div>\
         <div class=\"sub\"><code>{}</code><span>{}</span><span>{}</span>{branch}</div>\
         <div class=\"side\">{}</div></a>",
        c.sha,
        esc(if c.subject.is_empty() { "(checkpoint)" } else { &c.subject }),
        short(&c.sha),
        esc(&c.author),
        ago(&c.time),
        diffstat(&c.stat)
    )
}

fn first_prompt(repo: &Repo, s: &str) -> Option<String> {
    let evs = journal::events(repo, s).ok()?;
    let mut evs: Vec<&Event> = evs.iter().map(|(_, e)| e).collect();
    evs.sort_by_key(|e| ts_ms(&e.time));
    evs.iter()
        .find(|e| journal::is_user_prompt(e))
        .map(|e| one_line(e.data["prompt"].as_str().unwrap_or(&e.summary), 110))
}

pub(super) fn ts_ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.timestamp_millis()).unwrap_or(0)
}

fn session_row(repo: &Repo, s: &str, e: &Event) -> String {
    let title = first_prompt(repo, s).unwrap_or_else(|| e.branch.clone().unwrap_or_else(|| "(no prompts)".into()));
    format!(
        "<a class=\"row\" href=\"/journal/{}\"><div class=\"title\">{}</div>\
         <div class=\"sub\"><code>{}</code><span>{}</span><span>{}</span><span>{} steps</span><span>{}</span></div>\
         <div class=\"side\">{}</div></a>",
        enc(s),
        esc(&title),
        esc(short_id(s)),
        esc(e.branch.as_deref().unwrap_or("-")),
        esc(&e.agent),
        e.seq,
        ago(&e.time),
        pill("plain", &e.kind)
            + if e.keep {
                pill("plain", "kept").replace("<span ", "<span title=\"journal prune never deletes it\" ")
            } else {
                String::new()
            }
            .as_str()
    )
}

/// CSS class for an event kind: `k-tool`, `k-session-start`, ...
pub(super) fn kind_class(kind: &str) -> String {
    let k: String =
        kind.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    format!("k-{k}")
}

pub(super) fn card(title: &str, link: Option<(&str, &str)>, inner: String) -> String {
    let link = link.map(|(href, label)| format!("<a href=\"{href}\">{}</a>", esc(label))).unwrap_or_default();
    format!("<section class=\"card\"><h2>{}{link}</h2>{inner}</section>", esc(title))
}

pub(super) fn rows_or_empty(rows: Vec<String>, empty: &str) -> String {
    if rows.is_empty() {
        format!("<div class=\"empty\">{}</div>", esc(empty))
    } else {
        format!("<div class=\"rows\">{}</div>", rows.join(""))
    }
}

// ---------- pages ----------

fn overview(repo: &Repo) -> Page {
    let found = meta::list(&repo.git)?;
    let mut metas: Vec<BranchMeta> = found.iter().map(|(m, _)| m.clone()).collect();
    metas.sort_by(|a, b| b.created.cmp(&a.created));
    let main_ref = repo.main_ref();
    let main_head = repo.main_head();
    // the cards read different things: build them side by side
    let (branches, main, sessions, graph, usage) = std::thread::scope(|sc| {
        let branches = sc.spawn(|| {
            let open: Vec<&BranchMeta> = metas.iter().filter(|m| m.status == Status::Open).collect();
            let overlaps = ov::load(repo);
            let tasks: Vec<_> = found.iter().filter(|(m, _)| m.status == Status::Open).cloned().collect();
            let checks = super::checks::load(repo, &tasks);
            // what waits for a person comes first: ready, changes requested (the agent's turn, but someone must check;
            // also when it was marked ready again without them)
            let (asked, rest): (Vec<&BranchMeta>, Vec<&BranchMeta>) =
                open.iter().partition(|m| spruce_vcs_core::review::changes_requested(repo, m));
            let (ready, wip): (Vec<&BranchMeta>, Vec<&BranchMeta>) =
                rest.into_iter().partition(|m| meta::is_ready(repo, m));
            let waiting: Vec<String> =
                ready.iter().chain(asked.iter()).map(|m| branch_row(repo, m, &overlaps, &checks)).collect();
            let wip_rows: Vec<String> = wip.iter().map(|m| branch_row(repo, m, &overlaps, &checks)).collect();
            (ready.len(), asked.len(), waiting, wip_rows)
        });
        let main = sc.spawn(|| -> Result<(Vec<Commit>, u64)> {
            let commits =
                if main_head.is_some() { log(repo, &["--first-parent", "-n", "8", &main_ref])? } else { vec![] };
            let total: u64 = main_head
                .as_ref()
                .and_then(|_| repo.git.run(&["rev-list", "--first-parent", "--count", &main_ref]).ok())
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            Ok((commits, total))
        });
        let sessions = sc.spawn(|| -> Result<(usize, String, String)> {
            let sessions = journal::sessions(repo)?;
            let worktrees = worktrees_card(repo, &sessions);
            let rows = rows_or_empty(
                sessions.iter().take(6).map(|(s, e)| session_row(repo, s, e)).collect(),
                "No journal yet.",
            );
            Ok((sessions.len(), worktrees, card("Agent sessions", Some(("/journal", "all sessions")), rows)))
        });
        let graph = sc.spawn(|| graph::render(repo, Opts { main_limit: 10, per_branch: 6 }));
        let usage = sc.spawn(|| super::usage::overview_card(repo));
        const W: &str = "overview worker";
        (
            branches.join().expect(W),
            main.join().expect(W),
            sessions.join().expect(W),
            graph.join().expect(W),
            usage.join().expect(W),
        )
    });
    let (n_ready, n_asked, waiting, wip) = branches;
    let (commits, total) = main?;
    let (n_sessions, worktrees, sessions_card) = sessions?;
    let remote = repo.git.run(&["remote", "get-url", &repo.remote]).unwrap_or_default();

    let mut body = format!("<div class=\"head\"><h1>{}</h1><div class=\"line\">", esc(&repo_name(&repo.root)));
    body.push_str(&format!("<span>remote <code>{}</code></span>", esc(&remote)));
    if let Some(c) = commits.first() {
        body.push_str(&format!(
            "<span>{} <a href=\"/commit/{}\"><code>{}</code></a> updated {}</span>",
            esc(&repo.main),
            c.sha,
            short(&c.sha),
            ago(&c.time)
        ));
    }
    body.push_str("</div></div>");
    let item = |n: usize, label: &str, cls: &str, href: &str| {
        format!("<a class=\"{cls}\" href=\"{href}\"><b>{n}</b><span>{}</span></a>", esc(label))
    };
    body.push_str(&format!(
        "<div class=\"strip\">{}{}{}{}{}</div>",
        item(n_ready, "ready to merge", if n_ready == 0 { "" } else { "hot" }, "/branches"),
        item(n_asked, "changes requested", if n_asked == 0 { "" } else { "attn" }, "/branches"),
        item(wip.len(), "in progress", "", "/branches"),
        item(total as usize, &format!("landed on {}", repo.main), "", "/history"),
        item(n_sessions, "agent sessions", "", "/journal"),
    ));

    let mut left = String::new();
    let waiting_card = card(
        &format!("Waiting for you · {}", waiting.len()),
        None,
        rows_or_empty(
            waiting,
            "Nothing waits for you. Branches marked ready by an agent, and branches with changes requested, show up here.",
        ),
    );
    left.push_str(&if n_ready + n_asked == 0 {
        waiting_card
    } else {
        waiting_card.replacen("<section class=\"card\">", "<section class=\"card go\">", 1)
    });
    left.push_str(&card(
        &format!("In progress · {}", wip.len()),
        Some(("/branches", "all branches")),
        rows_or_empty(wip, "No open branches."),
    ));
    left.push_str(&card("Activity", Some(("/history", "full history")), graph?));
    let right = worktrees + &usage + &sessions_card;
    body.push_str(&format!(
        "<div class=\"grid\"><div class=\"stack\">{left}</div><div class=\"stack\">{right}</div></div>"
    ));
    layout(repo, "Overview", "Overview", body)
}

fn history(repo: &Repo, query: &str) -> Page {
    let n: usize = qparam(query, "n").and_then(|n| n.parse().ok()).unwrap_or(60);
    let total: usize = repo
        .main_head()
        .and_then(|_| repo.git.run(&["rev-list", "--first-parent", "--count", &repo.main_ref()]).ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let more = if total > n {
        format!("<div class=\"note\"><a href=\"/history?n={}\">Show older</a></div>", n * 2)
    } else {
        String::new()
    };
    let body = format!(
        "<div class=\"head\"><h1>History</h1><div class=\"line\">{} trunk · each lane is a task branch: it forks off, \
         collects checkpoints and comes back as one squash commit · <a href=\"/ops\">operations</a> · \
         <a href=\"/marks\">marks</a></div></div>{}",
        esc(&repo.main),
        card("Graph", None, graph::render(repo, Opts { main_limit: n, per_branch: 30 })? + &more)
    );
    layout(repo, "History", "History", body)
}

/// The operation log of this clone: every spruce operation that moved refs, newest first.
fn ops(repo: &Repo) -> Page {
    use spruce_vcs_core::oplog;
    let all = oplog::list(repo, Some(200))?;
    let undone = |n: u64| all.iter().find(|o| o.undoes == Some(n)).map(|o| o.seq);
    let rows: Vec<String> = all
        .iter()
        .map(|o| {
            let refs: String = o
                .refs
                .iter()
                .map(|c| {
                    let s = |x: &Option<String>| x.as_deref().map(short).unwrap_or("–").to_string();
                    format!(
                        "<span><code>{}</code>{} {} → {}</span>",
                        esc(c.name.trim_start_matches("refs/")),
                        if c.scope == oplog::Scope::Remote { " <span class=\"faint\">remote</span>" } else { "" },
                        s(&c.before),
                        s(&c.after)
                    )
                })
                .collect();
            let mut side = String::new();
            if let Some(n) = o.undoes {
                side.push_str(&pill("plain", &format!("undoes {n}")));
            }
            if let Some(n) = undone(o.seq) {
                side.push_str(&pill("warn", &format!("undone by {n}")));
            }
            format!(
                "<div class=\"row\"><div class=\"title\"><code>{}</code> {} <span class=\"faint\">{}</span></div>\
                 <div class=\"sub\"><span>{}</span>{}{refs}</div><div class=\"side\">{side}</div></div>",
                o.seq,
                esc(&o.op),
                esc(&o.args.join(" ")),
                esc(&o.actor),
                ago(&o.time)
            )
        })
        .collect();
    let body = format!(
        "<div class=\"head\"><h1>Operations</h1><div class=\"line\">what spruce did in this clone; \
         <code>spruce op undo N</code> puts an operation's refs back</div></div>{}",
        card("Operation log", None, rows_or_empty(rows, "No operations recorded yet."))
    );
    layout(repo, "History", "Operations", body)
}

fn branches(repo: &Repo, query: &str) -> Page {
    let found = meta::list(&repo.git)?;
    let mut metas: Vec<BranchMeta> = found.iter().map(|(m, _)| m.clone()).collect();
    metas.sort_by(|a, b| b.created.cmp(&a.created));
    let show = qparam(query, "show").unwrap_or_else(|| "open".into());
    let tabs = ["open", "merged", "closed", "all"]
        .iter()
        .map(|t| {
            let n = metas.iter().filter(|m| *t == "all" || m.status.as_str() == *t).count();
            let cls = if *t == show { " class=\"active\"" } else { "" };
            format!("<a href=\"/branches?show={t}\"{cls}>{t} <span class=\"faint\">{n}</span></a>")
        })
        .collect::<String>();
    let mut rows: Vec<&BranchMeta> = metas.iter().filter(|m| show == "all" || m.status.as_str() == show).collect();
    rows.sort_by_key(|m| !meta::is_ready(repo, m));
    let overlaps = if rows.iter().any(|m| m.status == Status::Open) { ov::load(repo) } else { Overlaps::new() };
    let listed = |m: &BranchMeta| show == "all" || m.status.as_str() == show;
    let tasks: Vec<_> = found.iter().filter(|(m, _)| listed(m)).cloned().collect();
    let checks = super::checks::load(repo, &tasks);
    let body = format!(
        "<div class=\"head\"><h1>Branches</h1><div class=\"line\"><span>one branch per task</span><a href=\"/locks\">file locks</a></div></div>\
         <div class=\"tabs\">{tabs}</div><section class=\"card\">{}</section>",
        rows_or_empty(rows.iter().map(|m| branch_row(repo, m, &overlaps, &checks)).collect(), "Nothing here.")
    );
    layout(repo, "Branches", "Branches", body)
}

fn branch(repo: &Repo, name: &str, query: &str) -> Page {
    let Some((m, commit)) = meta::read(&repo.git, name)? else { return Ok(None) };
    let head = branch_head(repo, &m);
    let standing = spruce_vcs_core::policy::standing(repo, &m, &commit);
    let blockers = standing.blockers;
    let title = first_line(&m.description);
    let rest: String = m.description.trim().lines().skip(1).collect::<Vec<_>>().join("\n");

    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/branches\">Branches</a> / {}</div>\
         <h1>{}</h1><div class=\"line\">{}<code>{}</code><span>by {}</span><span>started {}</span>\
         <span>head <a href=\"/tree/{}\"><code>{}</code></a></span>{}</div></div>",
        esc(&m.name),
        esc(if title.is_empty() { &m.name } else { title }),
        status_pills(repo, &m),
        esc(&m.name),
        esc(&m.author),
        ago(&m.created),
        head,
        short(&head),
        m.forked_from
            .as_ref()
            .map(|f| format!(
                "<span>from <a href=\"/journal/{}/{}\">step {} of {}</a></span>",
                enc(&f.session),
                f.step,
                f.step,
                esc(short_id(&f.session))
            ))
            .unwrap_or_default()
            + &m.split_from
                .as_ref()
                .map(|f| format!("<span>split from <a href=\"/branch/{}\">{}</a></span>", enc(f), esc(f)))
                .unwrap_or_default()
    );

    body.push_str(&super::review::flash(query));
    let mut main_col = String::new();
    if m.status == Status::Open
        && let Some(mh) = repo.main_head()
    {
        let conflicts = spruce_vcs_core::overlap::try_conflicts(repo, &mh, &head)?;
        if !m.conflicts.is_empty() {
            main_col.push_str(
                "<div class=\"hint warn\"><span>Conflicted files committed with markers: resolve them before it can \
                 be merged</span><code>spruce resolve</code></div>",
            );
        } else if let Some(files) = conflicts {
            let files: Vec<String> = files.iter().map(|f| esc(f)).collect();
            main_col.push_str(&format!(
                "<div class=\"hint warn\"><span>Conflicts with {} in {}</span><code>spruce pull</code></div>",
                esc(&repo.main),
                files.join(", ")
            ));
        } else if blockers.is_empty() {
            main_col.push_str(&format!(
                "<div class=\"hint\"><span>Ready and merges cleanly</span><code>spruce merge {}</code></div>",
                esc(&m.name)
            ));
        } else if meta::is_ready(repo, &m) {
            let why: Vec<String> = blockers.iter().map(|b| esc(&b.message)).collect();
            main_col.push_str(&format!(
                "<div class=\"hint warn\"><span>Marked ready and merges cleanly, but {}</span></div>",
                why.join("; ")
            ));
        } else {
            main_col.push_str("<div class=\"hint\" style=\"background:var(--surface-2);color:var(--muted)\"><span>In progress, merges cleanly</span><code>spruce finish</code></div>");
        }
    }
    if m.status == Status::Open {
        main_col.push_str(&conflicts_card(&m));
        main_col.push_str(&ov::card(repo, &m.name, &head));
    }
    if let Some(sq) = &m.merged_as {
        main_col.push_str(&format!(
            "<div class=\"hint\" style=\"background:var(--merged-soft);color:var(--merged)\"><span>Merged into {}</span>\
             <a href=\"/commit/{sq}\"><code>{}</code></a></div>",
            esc(&repo.main),
            short(sq)
        ));
        if let Some(o) = &m.policy_override {
            main_col.push_str(&format!(
                "<div class=\"hint warn\"><span>Landed over the merge policy ({})</span></div>",
                esc(&o.human())
            ));
        }
    }
    if !rest.trim().is_empty() {
        main_col.push_str(&card("Description", None, format!("<div class=\"body\">{}</div>", text(&rest))));
    }
    main_col.push_str(&standing.path_owners.as_ref().map(super::review::owners_card).unwrap_or_default());
    main_col.push_str(&super::checks::card(&spruce_vcs_core::checks::of_task(repo, &m, &commit, &head)));
    main_col.push_str(&super::review::review_card(repo, &m));
    // the diff first: the card of the threads links to those that stand in it
    let range = spruce_vcs_core::threads::range(repo, &m);
    let threads = spruce_vcs_core::review::threads_at(repo, &m, &commit);
    let to = range.as_ref().map(|(_, to)| to.as_str()).unwrap_or("");
    let comments = Comments::new(&m, &threads, to, query);
    let changes = match &range {
        Some((from, to)) => diff::render(&diff_of(repo, from, to)?, Place::new(query), Some(&comments)),
        None => "<div class=\"card\"><div class=\"note\">No diff available.</div></div>".to_string(),
    };
    main_col.push_str(&comments.card());
    main_col.push_str(&stack_card(repo, &m));
    main_col.push_str(&locks_card(repo, &m));
    main_col.push_str(&revisions_card(repo, &m));
    if let Some(spec) = qparam(query, "interdiff") {
        let (a, b) = spec.split_once("..").unwrap_or((spec.as_str(), "head"));
        match spruce_vcs_core::revisions::interdiff(repo, &m.name, Some(a), Some(b)) {
            Ok(d) => {
                let side = |s: &spruce_vcs_core::revisions::Side| match s.n {
                    Some(n) => format!("revision {n}"),
                    None => short(&s.head).to_string(),
                };
                main_col.push_str(&format!(
                    "<h2 style=\"margin-top:4px\">Interdiff: {} → {}{}</h2>",
                    esc(&side(&d.from)),
                    esc(&side(&d.to)),
                    if d.rebased { " <span class=\"faint\">(main's changes left out)</span>" } else { "" }
                ));
                main_col.push_str(&diff(&d.diff, Place { query, param: "ichunk", id: "interdiff" }));
            }
            Err(e) => main_col.push_str(&format!("<div class=\"hint warn\"><span>{}</span></div>", esc(&e.message))),
        }
    }
    main_col.push_str(&format!("<h2 style=\"margin-top:4px\">Changes</h2>{}", comments.hint()));
    main_col.push_str(&comments.form_elsewhere(&Place::new(query)));
    main_col.push_str(&changes);

    // side column
    let mut side = super::review::actions_card(repo, &m, &blockers);
    let items: String = meta::events(&repo.git, &m.name)?
        .iter()
        .map(|(time, who, ev)| {
            format!(
                "<li><span class=\"ev\">{}</span> <span class=\"muted\">{}</span><div class=\"when\">{}</div></li>",
                esc(ev),
                esc(who),
                ago(time)
            )
        })
        .collect();
    side.push_str(&card("Activity", None, format!("<ul class=\"events\">{items}</ul>")));

    let base =
        m.merged_as.clone().map(|_| m.base.clone()).or_else(|| merge_base(repo, &head)).unwrap_or(m.base.clone());
    let commits = log(repo, &["--first-parent", "-n", "50", &format!("{base}..{head}")]).unwrap_or_default();
    side.push_str(&card(
        &format!("Checkpoints · {}", commits.len()),
        None,
        rows_or_empty(commits.iter().map(commit_row).collect(), "No commits yet."),
    ));
    let mut sessions = journal::sessions_for_branch(repo, &m.name).unwrap_or_default();
    // a task split off another one: the steps that made its changes are in the source's sessions
    if let Some(src) = &m.split_from {
        for s in journal::sessions_for_branch(repo, src).unwrap_or_default() {
            if !sessions.contains(&s) {
                sessions.push(s);
            }
        }
    }
    let all = journal::sessions(repo)?;
    let mut asked: Vec<(i64, String, String, u64)> = vec![];
    for s in &sessions {
        for e in journal::prompts_of_branch(repo, s, &m.name) {
            asked.push((ts_ms(&e.time), e.data["prompt"].as_str().unwrap_or(&e.summary).to_string(), s.clone(), e.seq));
        }
    }
    asked.sort();
    if !asked.is_empty() {
        let bubbles: String = asked
            .iter()
            .map(|(_, t, s, seq)| {
                format!(
                    "<div class=\"msg user\" style=\"align-self:stretch;max-width:none\"><div class=\"who\"><a href=\"/journal/{}/{seq}\">#{seq}</a></div>\
                     <div class=\"bubble\">{}</div></div>",
                    enc(s),
                    text(t)
                )
            })
            .collect();
        main_col.insert_str(0, &card("Asked", None, format!("<div class=\"chat\">{bubbles}</div>")));
    }
    side.push_str(&super::review::steps_card(repo, &m, &sessions));
    let srows: Vec<String> =
        all.iter().filter(|(s, _)| sessions.contains(s)).map(|(s, e)| session_row(repo, s, e)).collect();
    side.push_str(&card("Agent sessions", None, rows_or_empty(srows, "No agent sessions recorded.")));
    side.push_str(&super::usage::branch_card(repo, &m.name, &sessions));

    body.push_str(&format!(
        "<div class=\"grid\"><div class=\"stack\">{main_col}</div><div class=\"stack\">{side}</div></div>"
    ));
    layout(repo, "Branches", &m.name, body)
}

fn commit(repo: &Repo, sha: &str, query: &str) -> Page {
    let Some(full) = resolve(repo, sha) else { return Ok(None) };
    let Some(c) = log(repo, &["-n", "1", &full])?.into_iter().next() else { return Ok(None) };
    let (desc, trailers) = strip_trailers(&c.body);
    let parent = repo.git.rev(&format!("{full}^"));
    let raw = match &parent {
        Some(p) => diff_of(repo, p, &full)?,
        None => repo.git.run(&["diff-tree", "-p", "-M", "--root", "--no-color", "--no-commit-id", &full])?,
    };
    let mut line = format!("<code>{}</code><span>{}</span><span>{}</span>", short(&full), esc(&c.author), ago(&c.time));
    if let Some(p) = &parent {
        line.push_str(&format!("<span>parent <a href=\"/commit/{p}\"><code>{}</code></a></span>", short(p)));
    }
    line.push_str(&format!("<span><a href=\"/tree/{full}\">browse files</a></span>"));
    line.push_str(&super::marks::badge_links(&super::marks::by_target(repo), &full));
    let mut links = String::new();
    for (k, v) in &trailers {
        let val = match k.as_str() {
            "Spruce-Branch" => format!("<a href=\"/branch/{}\">{}</a>", enc(v), esc(v)),
            "Spruce-Journal" => {
                format!("<a href=\"/journal/{}\"><code>{}</code></a>", enc(v), esc(short_id(v)))
            }
            "Spruce-Head" => format!("<a href=\"/commit/{}\"><code>{}</code></a>", esc(v), short(v)),
            _ => esc(v),
        };
        links.push_str(&format!("<span class=\"muted\">{}: {val}</span>", esc(k.trim_start_matches("Spruce-"))));
    }
    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/history\">History</a> / {}</div><h1>{}</h1>\
         <div class=\"line\">{line}</div><div class=\"line\">{links}</div></div><div class=\"stack\">",
        short(&full),
        esc(if c.subject.is_empty() { "(checkpoint)" } else { &c.subject })
    );
    if !desc.is_empty() {
        body.push_str(&card("Description", None, format!("<div class=\"body\">{}</div>", text(&desc))));
    }
    body.push_str(&diff(&raw, Place::new(query)));
    body.push_str("</div>");
    layout(repo, "History", &c.subject, body)
}

fn sessions(repo: &Repo) -> Page {
    let all = journal::sessions(repo)?;
    let body = format!(
        "<div class=\"head\"><h1>Agent journal</h1><div class=\"line\">every step of every agent session, with a snapshot of the working tree</div></div>{}",
        card(
            "Sessions",
            None,
            rows_or_empty(
                all.iter().map(|(s, e)| session_row(repo, s, e)).collect(),
                "No journal yet. Run `spruce agent install claude`."
            )
        )
    );
    layout(repo, "Journal", "Journal", body)
}

fn find_session(repo: &Repo, id: &str) -> Result<Option<String>> {
    Ok(journal::sessions(repo)?.into_iter().map(|(s, _)| s).find(|s| s == id || s.starts_with(id)))
}

fn time_of(e: &Event) -> &str {
    e.time.get(11..19).unwrap_or(&e.time)
}

fn session(repo: &Repo, id: &str) -> Page {
    let Some(s) = find_session(repo, id)? else { return Ok(None) };
    let mut evs = journal::read_events(repo, &s)?;
    evs.sort_by_key(|(_, e)| ts_ms(&e.time));
    let mut branches: Vec<String> = vec![];
    for (_, e) in &evs {
        if let Some(b) = &e.branch
            && !branches.contains(b)
        {
            branches.push(b.clone());
        }
    }
    let blinks: String = branches
        .iter()
        .map(|b| format!("<a href=\"/branch/{}\"><code>{}</code></a>", enc(b), esc(b)))
        .collect::<Vec<_>>()
        .join(" ");
    let agent = evs.first().map(|(_, e)| e.agent.clone()).unwrap_or_default();
    let kept =
        if evs.iter().any(|(_, e)| e.keep) { "<span title=\"journal prune never deletes it\">kept</span>" } else { "" };
    let mut chat = String::new();
    for (_, e) in &evs {
        let link = format!("/journal/{}/{}", enc(&s), e.seq);
        let dot = if e.changed { "<span class=\"dot\" title=\"changed files\"></span>" } else { "" };
        let kind = if e.kind == "prompt" && !journal::is_user_prompt(e) { "system" } else { e.kind.as_str() };
        match kind {
            "usage" => {}
            "prompt" | "message" | "thinking" => {
                let (cls, who) = match kind {
                    "prompt" => ("user", "user"),
                    "message" => ("agent", "agent"),
                    _ => ("thinking", "thinking"),
                };
                let body = e.data["prompt"].as_str().or(e.data["text"].as_str()).unwrap_or(&e.summary);
                chat.push_str(&format!(
                    "<div class=\"msg {cls}\"><div class=\"who\"><a href=\"{link}\">#{}</a><span>{who}</span><span>{}</span>{dot}</div>\
                     <div class=\"bubble\">{}</div></div>",
                    e.seq,
                    time_of(e),
                    text(body)
                ));
            }
            _ => chat.push_str(&format!(
                "<a class=\"tool\" href=\"{link}\"><span class=\"seq\">#{}</span><span class=\"k {}\">{}</span>\
                 <span class=\"sum\">{}</span><span class=\"time\">{}{dot}</span></a>",
                e.seq,
                kind_class(kind),
                esc(kind),
                esc(&e.summary),
                time_of(e)
            )),
        }
    }
    let started = evs.first().map(|(_, e)| ago(&e.time)).unwrap_or_default();
    let body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/journal\">Journal</a> / {}</div><h1>{}</h1>\
         <div class=\"line\"><code>{}</code><span>{}</span><span>{} steps</span><span>started {started}</span>{kept}{blinks}</div></div>\
         {}<section class=\"card\"><div class=\"chat\" style=\"padding-top:16px\">{chat}</div></section>",
        esc(short_id(&s)),
        esc(&first_prompt(repo, &s).unwrap_or_else(|| "Session".into())),
        esc(&s),
        esc(&agent),
        evs.len(),
        super::usage::session_card(repo, &s, &evs)
    );
    layout(repo, "Journal", &format!("session {}", short_id(&s)), body)
}

fn step(repo: &Repo, id: &str, step: &str, query: &str) -> Page {
    let Some(s) = find_session(repo, id)? else { return Ok(None) };
    let Ok(n) = step.parse::<u64>() else { return Ok(None) };
    let evs = journal::read_events(repo, &s)?;
    let Some(i) = evs.iter().position(|(_, e)| e.seq == n) else { return Ok(None) };
    let e = &evs[i].1;
    let sl = enc(&s);
    let prev = if i > 0 {
        format!("<a href=\"/journal/{sl}/{}\">← step {}</a>", evs[i - 1].1.seq, evs[i - 1].1.seq)
    } else {
        "<span></span>".into()
    };
    let next = evs
        .get(i + 1)
        .map(|(_, x)| format!("<a href=\"/journal/{sl}/{}\">step {} →</a>", x.seq, x.seq))
        .unwrap_or_else(|| "<span></span>".into());

    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/journal\">Journal</a> / <a href=\"/journal/{sl}\">{}</a> / step {}</div>\
         <h1>{}</h1><div class=\"line\">{}<span>{}</span>{}</div></div><div class=\"pager\">{prev}{next}</div><div class=\"stack\">",
        esc(short_id(&s)),
        e.seq,
        esc(&if matches!(e.kind.as_str(), "prompt" | "message" | "thinking") || e.summary.is_empty() {
            format!("Step {}", e.seq)
        } else {
            e.summary.clone()
        }),
        pill("plain", &e.kind),
        ago(&e.time),
        e.branch
            .as_deref()
            .map(|b| format!("<a href=\"/branch/{}\"><code>{}</code></a>", enc(b), esc(b)))
            .unwrap_or_default()
    );
    body.push_str(&super::review::flash(query));
    let d = &e.data;
    if let Some(t) = d["prompt"].as_str().or(d["text"].as_str()) {
        body.push_str(&card("Text", None, format!("<div class=\"body\">{}</div>", text(t))));
    }
    if !d["input"].is_null() {
        let inner = match d["input"]["command"].as_str() {
            Some(cmd) => format!("<pre class=\"block\">{}</pre>", esc(cmd)),
            None => json_block(&d["input"]),
        };
        body.push_str(&card("Input", None, format!("<div class=\"body\">{inner}</div>")));
    }
    if !d["output"].is_null() {
        let o = &d["output"];
        let inner = match (o["stdout"].as_str(), o["stderr"].as_str()) {
            (Some(out), err) => format!(
                "<pre class=\"block\">{}</pre>{}",
                esc(out),
                err.filter(|e| !e.is_empty())
                    .map(|e| format!("<pre class=\"block\" style=\"margin-top:8px\">{}</pre>", esc(e)))
                    .unwrap_or_default()
            ),
            _ => json_block(o),
        };
        body.push_str(&card("Output", None, format!("<div class=\"body\">{inner}</div>")));
    }
    if let Some(snap) = &e.snapshot {
        let changes = e.changed.then(|| journal::step_diff(repo, &s, e.seq, false));
        body.push_str(&format!(
            "<h2>Working tree after this step <a href=\"/tree/{snap}\" style=\"text-transform:none;letter-spacing:0\">browse</a></h2>"
        ));
        match changes {
            Some(Ok(d)) if d.from.is_some() => body.push_str(&diff(&d.diff, Place::new(query))),
            Some(Err(e)) => {
                body.push_str(&format!("<div class=\"card\"><div class=\"note\">{}</div></div>", esc(&e.message)))
            }
            _ => body.push_str("<div class=\"card\"><div class=\"note\">No file changes in this step.</div></div>"),
        }
        body.push_str(&format!(
            "<div class=\"hint\" style=\"background:var(--surface-2);color:var(--muted)\"><span>Roll the working tree back to this step</span>\
             <code>spruce restore --step {} --session {}</code></div>",
            e.seq,
            esc(short_id(&s))
        ));
        if e.changed {
            body.push_str(&format!(
                "<div class=\"hint\" style=\"background:var(--surface-2);color:var(--muted)\"><span>Undo only this step, keep later changes</span>\
                 <code>spruce undo --step {} --session {}</code></div>",
                e.seq,
                esc(short_id(&s))
            ));
        }
        body.push_str(&super::review::fork_card(&s, e.seq));
    }
    let raw: Value = serde_json::to_value(e)?;
    body.push_str(&format!(
        "<section class=\"card\"><details class=\"raw\"><summary>Raw event</summary>{}</details></section></div>",
        json_block(&raw)
    ));
    layout(repo, "Journal", &format!("step {}", e.seq), body)
}

fn tree(repo: &Repo, rev: &str, path: &str) -> Page {
    // a snapshot kept outside the project's objects (`journal.mode`)
    let other = resolve(repo, rev).is_none().then(|| journal_store::git_with_snapshot(repo, rev)).flatten();
    let git = other.as_ref().map_or(&repo.git, |s| &s.git);
    let Some(sha) = resolve(repo, rev).or_else(|| other.is_some().then(|| rev.to_string())) else { return Ok(None) };
    let path = path.trim_matches('/');
    let spec = format!("{sha}:{path}");
    let Ok(kind) = git.run(&["cat-file", "-t", &spec]) else { return Ok(None) };
    let rev_label = if resolve(repo, "main").as_deref() == Some(sha.as_str()) && rev == "main" {
        repo.main.clone()
    } else {
        rev.to_string()
    };
    let rl = enc(rev);
    // breadcrumbs
    let mut crumbs = format!("<a href=\"/tree/{rl}\">{}</a>", esc(&rev_label));
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
        crumbs.push_str(&format!(
            " / <a href=\"/tree/{rl}/{}\">{}</a>",
            acc.split('/').map(enc).collect::<Vec<_>>().join("/"),
            esc(part)
        ));
    }
    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\">{crumbs}</div><h1>{}</h1></div>",
        esc(if path.is_empty() { &rev_label } else { path.rsplit('/').next().unwrap_or(path) })
    );
    let href = |name: &str| {
        let full = if path.is_empty() { name.to_string() } else { format!("{path}/{name}") };
        format!("/tree/{rl}/{}", full.split('/').map(enc).collect::<Vec<_>>().join("/"))
    };
    if kind == "tree" {
        let out = git.run(&["ls-tree", "-l", &spec])?;
        let mut entries: Vec<(bool, String, String)> = out
            .lines()
            .filter_map(|l| {
                let (meta, name) = l.split_once('\t')?;
                let f: Vec<&str> = meta.split_whitespace().collect();
                Some((f.get(1) == Some(&"tree"), name.to_string(), f.get(3).unwrap_or(&"").to_string()))
            })
            .collect();
        entries.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let rows: String = entries
            .iter()
            .map(|(dir, name, size)| {
                format!(
                    "<tr><td><span class=\"icon\">{}</span> <a href=\"{}\">{}</a></td><td class=\"num\">{}</td></tr>",
                    if *dir { "▸" } else { "·" },
                    href(name),
                    esc(name),
                    if *dir { String::new() } else { esc(size) }
                )
            })
            .collect();
        body.push_str(&format!("<section class=\"card\"><table class=\"list\">{rows}</table></section>"));
        if let Some((_, readme, _)) = entries.iter().find(|(d, n, _)| !d && n.to_lowercase().starts_with("readme")) {
            let spec = if path.is_empty() { format!("{sha}:{readme}") } else { format!("{sha}:{path}/{readme}") };
            if let Ok(t) = git.run(&["cat-file", "-p", &spec]) {
                body.push_str(&format!(
                    "<div style=\"height:24px\"></div>{}",
                    card(readme, None, format!("<div class=\"body\">{}</div>", text(&t)))
                ));
            }
        }
    } else {
        let out = git.output(&["cat-file", "-p", &spec], None)?;
        let bytes = out.stdout;
        let inner = if bytes.contains(&0) {
            format!("<div class=\"note\">Binary file, {} bytes.</div>", bytes.len())
        } else {
            let limit = 512 * 1024;
            let s = String::from_utf8_lossy(&bytes[..bytes.len().min(limit)]);
            let rows: String = s
                .lines()
                .enumerate()
                .map(|(i, l)| {
                    format!(
                        "<tr id=\"L{n}\"><td class=\"n\"><a href=\"/why/{}?rev={sha}&line={n}\" title=\"where did this line come from?\">{n}</a></td><td>{}</td></tr>",
                        enc(path),
                        esc(l),
                        n = i + 1
                    )
                })
                .collect();
            let more = if bytes.len() > limit { "<div class=\"note\">Truncated.</div>" } else { "" };
            format!("<div class=\"diff-scroll\"><table class=\"code\">{rows}</table></div>{more}")
        };
        body.push_str(&format!(
            "<div class=\"hint\">Click a line number to see the task, the agent step and the prompt it came from · \
             <a href=\"/why/{}?rev={sha}\">tasks behind this file</a></div><section class=\"card\">{inner}</section>",
            enc(path)
        ));
    }
    layout(repo, "Files", if path.is_empty() { "Files" } else { path }, body)
}

fn prompt_bubble(session: &str, p: &Event) -> String {
    format!(
        "<div class=\"msg user\" style=\"align-self:stretch;max-width:none\"><div class=\"who\"><a href=\"/journal/{}/{}\">#{}</a> {}</div>\
         <div class=\"bubble\">{}</div></div>",
        enc(session),
        p.seq,
        p.seq,
        ago(&p.time),
        text(p.data["prompt"].as_str().unwrap_or(&p.summary))
    )
}

/// `/why/<path>?line=<n>` (and the older `/why?path=<path>&line=<n>`).
fn why(repo: &Repo, path: Option<String>, query: &str) -> Page {
    let Some(path) = path.or_else(|| qparam(query, "path")).filter(|p| !p.is_empty()) else { return Ok(None) };
    let rev = qparam(query, "rev").filter(|r| !r.is_empty()).unwrap_or_else(|| "main".into());
    let Some(sha) = resolve(repo, &rev) else { return Ok(None) };
    let file_href = format!("/tree/{}/{}", enc(&sha), path.split('/').map(enc).collect::<Vec<_>>().join("/"));
    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"{file_href}\">{}</a></div><h1>Where did this come from?</h1></div>",
        esc(&path)
    );
    if let Some(n) = qparam(query, "line").and_then(|l| l.parse::<usize>().ok()) {
        let Ok(o) = spruce_vcs_core::why::line(repo, Some(&sha), &path, n) else { return Ok(None) };
        let mut inner = format!(
            "<table class=\"code\"><tr><td class=\"n\"><a href=\"{file_href}#L{n}\">{n}</a></td><td>{}</td></tr></table>",
            esc(&o.text)
        );
        inner.push_str("<div class=\"rows\">");
        if let Some(c) = &o.commit {
            inner.push_str(&format!(
                "<a class=\"row\" href=\"/commit/{c}\"><div class=\"title\">{}</div><div class=\"sub\"><code>{}</code>{}</div></a>",
                esc(o.title.as_deref().unwrap_or("(commit)")),
                short(c),
                o.branch.as_ref().map(|b| format!("<span>task {}</span>", esc(b))).unwrap_or_default()
            ));
            // how the task was found, in a row of its own: the commit row is a link already
            match (o.branch_from.as_deref(), &o.merge_commit) {
                (Some("merge"), Some(m)) => inner.push_str(&format!(
                    "<a class=\"row\" href=\"/commit/{m}\"><div class=\"sub\"><span>via merge <code>{}</code></span></div></a>",
                    short(m)
                )),
                (Some("metadata"), _) => inner.push_str(
                    "<div class=\"row\"><div class=\"sub\"><span>from branch metadata</span></div></div>",
                ),
                _ => {}
            }
        }
        match &o.step {
            // (nothing is left under the number of a pruned step)
            Some(s) if spruce_vcs_core::why::details_removed(&s.event) => inner.push_str(&format!(
                "<div class=\"row\"><div class=\"title\">step #{} · {}</div>\
                 <div class=\"sub\"><code>{}</code><span>{}</span></div></div></div>",
                s.event.seq,
                esc(&s.event.summary),
                esc(short_id(&s.session)),
                ago(&s.event.time)
            )),
            Some(s) => {
                inner.push_str(&format!(
                    "<a class=\"row\" href=\"/journal/{}/{}\"><div class=\"title\">step #{} · {}</div>\
                     <div class=\"sub\"><code>{}</code><span>{}</span><span>the first snapshot that has this line</span></div></a>",
                    enc(&s.session),
                    s.event.seq,
                    s.event.seq,
                    esc(&one_line(&spruce_vcs_core::why::step_label(&s.event), 90)),
                    esc(short_id(&s.session)),
                    ago(&s.event.time)
                ));
                inner.push_str("</div>");
                if let Some(p) = &s.prompt {
                    inner.push_str(&format!("<div class=\"chat\">{}</div>", prompt_bubble(&s.session, p)));
                }
            }
            None => inner.push_str("</div><div class=\"note\">No agent step in the journal wrote this line.</div>"),
        }
        body.push_str(&card(&format!("Line {n}"), None, inner));
        body.push_str("<div style=\"height:24px\"></div>");
    }
    let tasks = spruce_vcs_core::why::file(repo, Some(&sha), &path, 30)?;
    let rows: String = tasks
        .iter()
        .map(|t| {
            let prompts: String = t.prompts.iter().map(|(s, p)| prompt_bubble(s, p)).collect();
            format!(
                "<a class=\"row\" href=\"/commit/{}\"><div class=\"title\">{}</div><div class=\"sub\"><code>{}</code>{}<span>{}</span></div></a>{}",
                t.commit,
                esc(if t.title.is_empty() { "(checkpoints)" } else { &t.title }),
                short(&t.commit),
                t.branch.as_ref().map(|b| format!("<span>{}</span>", esc(b))).unwrap_or_default(),
                ago(&t.time),
                if prompts.is_empty() { String::new() } else { format!("<div class=\"chat\" style=\"padding:0 16px 12px\">{prompts}</div>") }
            )
        })
        .collect();
    body.push_str(&card("Tasks that changed this file", None, format!("<div class=\"rows\">{rows}</div>")));
    layout(repo, "Files", &format!("why {path}"), body)
}

/// Worktrees and the agents working in them right now (a session's state file lives in its worktree's git dir).
fn worktrees_card(repo: &Repo, sessions: &[(String, Event)]) -> String {
    use spruce_vcs_core::ops::worktree;
    let wts = worktree::all(repo);
    let now = chrono::Utc::now().timestamp_millis();
    let main_parent = wts.first().and_then(|w| w.path.parent().map(|p| p.to_path_buf()));
    let mut any_active = false;
    let rows: Vec<String> = wts
        .iter()
        .map(|w| {
            let gd = spruce_vcs_core::git::Git::new(&w.path).run(&["rev-parse", "--absolute-git-dir"]).unwrap_or_default();
            let mine: Vec<String> = std::fs::read_dir(std::path::Path::new(gd.trim()).join("spruce"))
                .map(|d| {
                    d.flatten()
                        .filter_map(|f| {
                            let n = f.file_name().to_string_lossy().into_owned();
                            n.strip_prefix("journal-")?.strip_suffix(".json").map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let last = sessions.iter().find(|(s, _)| mine.contains(s));
            let active = last.filter(|(_, e)| {
                e.kind != "session.end" && now - spruce_vcs_core::util::ts_ms(&e.time) < 15 * 60 * 1000
            });
            any_active |= active.is_some();
            let label = match &w.branch {
                Some(b) => format!(
                    "<span class=\"chip\" style=\"--c:{}\">{}</span>",
                    graph::color_for(b),
                    esc(b)
                ),
                None if w.main => format!("{} <span class=\"faint\">(main worktree)</span>", esc(&repo.main)),
                None => "<span class=\"faint\">detached</span>".into(),
            };
            let shown = main_parent
                .as_ref()
                .and_then(|p| w.path.strip_prefix(p).ok())
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| w.path.display().to_string());
            let changed = worktree::dirty(repo, &w.path);
            let agent = match active.or(last) {
                Some((s, e)) => format!(
                    "<a href=\"/journal/{}\" class=\"{}\">{} {} · {}</a>",
                    enc(s),
                    if active.is_some() { "live" } else { "faint" },
                    if active.is_some() { "● agent working:" } else { "last agent step:" },
                    esc(&one_line(&spruce_vcs_core::why::step_label(e), 48)),
                    ago(&e.time)
                ),
                None => String::new(),
            };
            format!(
                "<div class=\"row\"><div class=\"title\">{label}</div><div class=\"sub\"><code>{}</code>{}</div>{}</div>",
                esc(&shown),
                if changed > 0 { format!("<span>{changed} changed</span>") } else { String::new() },
                if agent.is_empty() { String::new() } else { format!("<div class=\"sub\">{agent}</div>") }
            )
        })
        .collect();
    if wts.len() < 2 && !any_active {
        return String::new();
    }
    card("Worktrees", None, format!("<div class=\"rows\">{}</div>", rows.join("")))
}
