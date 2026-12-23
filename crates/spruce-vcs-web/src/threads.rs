//! Review threads on the branch page: the numbers of the diff select lines, a form starts a thread on them, and threads
//! stand under their lines with forms to answer, resolve and open them again. Links and forms only, no script.

use super::auth;
use super::diff::Place;
use super::highlight::{self, State};
use super::html::{ago, enc, esc, pill, qparam, text};
use super::review::hidden_token;
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::meta::{BranchMeta, Status};
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::threads::{Anchor, OnGithub};
use spruce_vcs_core::util::{first_line, one_line, short};
use spruce_vcs_core::{NewThread, Point, ReviewThread, Side};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The lines the visitor selected.
struct Selection {
    path: String,
    side: Side,
    from: u64,
    to: u64,
}

impl Selection {
    fn read(query: &str) -> Option<Selection> {
        let num = |k: &str| qparam(query, k).and_then(|n| n.parse::<u64>().ok()).filter(|n| *n > 0);
        let from = num("from")?;
        Some(Selection {
            path: qparam(query, "path")?,
            side: Side::parse(&qparam(query, "side")?)?,
            from,
            to: num("to").unwrap_or(from).max(from),
        })
    }
}

fn select(path: &str, side: Side, from: u64, to: u64) -> [(&'static str, Option<String>); 4] {
    [
        ("path", Some(path.to_string())),
        ("side", Some(side.as_str().to_string())),
        ("from", Some(from.to_string())),
        ("to", Some(to.to_string())),
    ]
}

const NO_SELECTION: [(&str, Option<String>); 4] = [("path", None), ("side", None), ("from", None), ("to", None)];

fn lines(from: u64, to: u64) -> String {
    if from == to { format!("line {from}") } else { format!("lines {from}-{to}") }
}

fn side_of(side: Side) -> &'static str {
    if side == Side::Old { "before the change" } else { "as changed" }
}

/// The threads of a branch and what the visitor does with them, for the diff to show.
pub struct Comments<'a> {
    m: &'a BranchMeta,
    threads: &'a [ReviewThread],
    /// The new side of the diff on the page: a thread is made on what the visitor saw.
    head: String,
    selection: Option<Selection>,
    /// `?thread=`: the one to show.
    wanted: Option<String>,
    /// Text of a thread that was refused.
    draft: String,
    split: bool,
    act: bool,
    /// The threads that stand under their lines.
    shown: RefCell<HashSet<String>>,
    form_shown: RefCell<bool>,
}

impl<'a> Comments<'a> {
    pub fn new(m: &'a BranchMeta, threads: &'a [ReviewThread], head: &str, query: &str) -> Comments<'a> {
        let act = auth::current().act;
        Comments {
            m,
            threads,
            head: head.to_string(),
            selection: Selection::read(query).filter(|_| act),
            wanted: qparam(query, "thread"),
            draft: super::review::draft(query),
            split: qparam(query, "view").as_deref() == Some("split"),
            act,
            shown: RefCell::default(),
            form_shown: RefCell::default(),
        }
    }

    /// The line the page is about, to open the part of the diff it is in.
    pub fn focus(&self) -> Option<(&str, Side, u64)> {
        if let Some(s) = &self.selection {
            return Some((&s.path, s.side, s.to));
        }
        let t = self.threads.iter().find(|t| Some(&t.id) == self.wanted.as_ref())?;
        t.current.as_ref().map(|c| (c.path.as_str(), c.side, c.end_line))
    }

    pub fn selected(&self, path: &str, side: Side, line: u64) -> bool {
        self.selection.as_ref().is_some_and(|s| s.path == path && s.side == side && (s.from..=s.to).contains(&line))
    }

    /// Whether anything on this file is why the visitor is here: it is not folded then.
    pub fn on_file(&self, old: &str, new: &str) -> bool {
        let path = |side| if side == Side::Old { old } else { new };
        self.selection.as_ref().is_some_and(|s| s.path == path(s.side))
            || self
                .threads
                .iter()
                .filter(|t| t.state == "open" || Some(&t.id) == self.wanted.as_ref())
                .filter_map(|t| t.current.as_ref())
                .any(|c| c.path == path(c.side))
    }

    /// The number of a line. With a line selected, the others of its file and side make it a range.
    pub fn number(&self, place: &Place, part: usize, path: &str, side: Side, line: u64) -> String {
        if !self.act {
            return line.to_string();
        }
        let (from, to) = match &self.selection {
            Some(s) if s.path == path && s.side == side => match line < s.from {
                true => (line, s.to),
                false => (s.from, line),
            },
            _ => (line, line),
        };
        let mut set = select(path, side, from, to).to_vec();
        set.extend([(place.param, Some((part + 1).to_string())), ("thread", None)]);
        format!("<a href=\"{}\">{line}</a>", place.link(&set, "compose"))
    }

    /// What stands under a line: the threads that end there, and the form after the selected ones.
    pub fn under(&self, place: &Place, path: &str, side: Side, line: u64) -> String {
        let here = |t: &&ReviewThread| {
            t.current.as_ref().is_some_and(|c| c.side == side && c.end_line == line && c.path == path)
        };
        let mut out = String::new();
        for t in self.threads.iter().filter(here) {
            if self.shown.borrow_mut().insert(t.id.clone()) {
                out.push_str(&self.thread_html(t, true));
            }
        }
        if let Some(s) = &self.selection
            && (s.path.as_str(), s.side, s.to) == (path, side, line)
            && !self.form_shown.replace(true)
        {
            out.push_str(&self.form(place, s));
        }
        out
    }

    fn action(&self) -> String {
        let view = if self.split { "<input type=\"hidden\" name=\"view\" value=\"split\">" } else { "" };
        format!("method=\"post\" action=\"/branch/{}/thread\">{}{view}", enc(&self.m.name), hidden_token())
    }

    /// The form that starts a thread on the selected lines.
    fn form(&self, place: &Place, s: &Selection) -> String {
        let fix = match self.m.status {
            Status::Open => {
                "<label><input type=\"checkbox\" name=\"request_fix\" value=\"1\"> Request a fix: the branch cannot \
                 land until the thread is resolved</label>"
            }
            _ => "",
        };
        format!(
            "<form class=\"rform compose\" id=\"compose\" {}\
             <input type=\"hidden\" name=\"path\" value=\"{path}\"><input type=\"hidden\" name=\"side\" value=\"{}\">\
             <input type=\"hidden\" name=\"commit\" value=\"{}\">\
             <div class=\"who\"><b>Comment on <code>{path}</code>, {}</b>\
             <label>from line <input type=\"number\" name=\"from\" min=\"1\" required value=\"{}\"></label>\
             <label>to line <input type=\"number\" name=\"to\" min=\"1\" required value=\"{}\"></label>\
             <span>another line number of this side makes it a range</span></div>\
             <textarea name=\"text\" rows=\"4\" required autofocus aria-label=\"Comment on these lines\" \
             placeholder=\"What about these lines?\">{}</textarea>{fix}\
             <div class=\"buttons\"><a href=\"{}\">Cancel</a>\
             <button class=\"primary\" name=\"action\" value=\"create\">Start thread</button></div></form>",
            self.action(),
            s.side.as_str(),
            esc(&self.head),
            side_of(s.side),
            s.from,
            s.to,
            // a line break right after the tag is not part of the text
            if self.draft.starts_with('\n') { format!("\n{}", esc(&self.draft)) } else { esc(&self.draft) },
            place.link(&NO_SELECTION, place.id),
            path = esc(&s.path),
        )
    }

    /// The form for lines that are selected and not in the part of the diff on the page.
    pub fn form_elsewhere(&self, place: &Place) -> String {
        match &self.selection {
            Some(s) if !*self.form_shown.borrow() => {
                format!("<section class=\"card\">{}</section>", self.form(place, s))
            }
            _ => String::new(),
        }
    }

    fn github(&self, on: Option<&OnGithub>) -> String {
        let Some(on) = on else { return String::new() };
        let link = on.url.as_deref().filter(|u| u.starts_with("https://"));
        let link = link.map(|u| format!("<a href=\"{}\">on GitHub</a>", esc(u))).unwrap_or_default();
        let unsent = on.unsent.as_ref();
        link + &unsent
            .map(|why| format!("<span class=\"unsent\">not on GitHub: {}</span>", esc(why)))
            .unwrap_or_default()
    }

    /// A thread with all its messages. `inline`: its lines are right above it.
    fn thread_html(&self, t: &ReviewThread, inline: bool) -> String {
        let message = |author: &str, time: &str, said: &str, on: Option<&OnGithub>| {
            format!(
                "<div class=\"rc\"><div class=\"who\"><b>{}</b><span>{}</span>{}</div><div class=\"rbody\">{}</div></div>",
                esc(author),
                ago(time),
                self.github(on),
                text(said)
            )
        };
        let first = t.github.as_ref().map(|g| OnGithub {
            comment_id: g.comment_id,
            url: g.url.clone(),
            unsent: g.unsent.clone().or_else(|| g.resolution_unsent.clone()),
        });
        let mut inner = message(&t.author, &t.time, &t.text, first.as_ref());
        for r in &t.replies {
            inner.push_str(&message(&r.author, &r.time, &r.text, r.github.as_ref()));
        }
        if let Some(r) = &t.resolved {
            inner.push_str(&format!("<div class=\"note\">Resolved by {} {}</div>", esc(&r.author), ago(&r.time)));
        }
        if self.act {
            inner.push_str(&self.answer_form(t));
        }
        let mut pills = String::new();
        if t.request_fix {
            pills.push_str(&pill(if t.blocking { "warn" } else { "plain" }, "fix requested"));
        }
        if t.outdated {
            pills.push_str(&pill("plain", "outdated"));
        }
        if t.resolved.is_some() {
            pills.push_str(&pill("ready", "resolved"));
        }
        let snippet = if inline { String::new() } else { snippet(t) };
        let wanted = self.wanted.as_ref() == Some(&t.id);
        let head = format!("<span class=\"path\">{}</span>{pills}<code>{}</code>", esc(&t.place()), esc(&t.id));
        let (open, close) = match &t.resolved {
            Some(_) => (
                format!(
                    "<details{}><summary class=\"who\">{head}<span>{}</span></summary>",
                    if wanted { " open" } else { "" },
                    esc(&one_line(first_line(&t.text), 80))
                ),
                "</details>",
            ),
            None => (format!("<div class=\"who\">{head}</div>"), ""),
        };
        format!(
            "<article class=\"lt{}{}\" id=\"{id}\" data-state=\"{}\" data-blocking=\"{}\" data-outdated=\"{}\" \
             aria-label=\"Thread {id} on {}\">{open}{snippet}{inner}{close}</article>",
            if t.blocking { " fix" } else { "" },
            if wanted { " wanted" } else { "" },
            t.state,
            t.blocking,
            t.outdated,
            esc(&t.place()),
            id = esc(&t.id),
        )
    }

    fn answer_form(&self, t: &ReviewThread) -> String {
        let (what, label) = match (t.resolved.is_some(), self.m.status) {
            (false, _) => ("resolve", "Resolve"),
            (true, _) => ("reopen", "Open again"),
        };
        format!(
            "<form class=\"rform\" {}<input type=\"hidden\" name=\"thread\" value=\"{id}\">\
             <textarea name=\"text\" rows=\"2\" aria-label=\"Reply in thread {id}\" placeholder=\"Reply…\"></textarea>\
             <div class=\"buttons\"><button name=\"action\" value=\"reply\">Reply</button>\
             <button name=\"action\" value=\"{what}\">{label}</button></div></form>",
            self.action(),
            id = esc(&t.id),
        )
    }

    /// Every thread of the branch: a link to those that stand in the diff on the page, the others whole.
    pub fn card(&self) -> String {
        if self.threads.is_empty() {
            return String::new();
        }
        let place = Place::new(if self.split { "view=split" } else { "" });
        let row = |t: &ReviewThread| {
            let link = place.link(&[("thread", Some(t.id.clone()))], &t.id);
            if !self.shown.borrow().contains(&t.id) {
                let there = match &t.current {
                    Some(_) => format!("<div class=\"note\"><a href=\"{link}\">Show it in the diff</a></div>"),
                    None => String::new(),
                };
                return self.thread_html(t, false) + &there;
            }
            let state = match (t.blocking, t.state) {
                (true, _) => pill("warn", "fix requested"),
                (_, "resolved") => pill("ready", "resolved"),
                _ => pill("plain", "open"),
            };
            format!(
                "<a class=\"row\" href=\"#{}\"><div class=\"title\">{}</div><div class=\"sub\"><span>{}</span>\
                 <span>{}</span><span>{} replies</span></div><div class=\"side\">{state}</div></a>",
                esc(&t.id),
                esc(&one_line(first_line(&t.text), 120)),
                esc(&t.place()),
                esc(&t.author),
                t.replies.len(),
            )
        };
        let open = self.threads.iter().filter(|t| t.state == "open").count();
        // the open ones first
        let (a, b): (Vec<_>, Vec<_>) = self.threads.iter().partition(|t| t.state == "open");
        format!(
            "<section class=\"card\" id=\"threads\"><h2>Threads on lines · {open} open of {}</h2>{}</section>",
            self.threads.len(),
            a.into_iter().chain(b).map(row).collect::<String>()
        )
    }

    /// How to start a thread, above the diff.
    pub fn hint(&self) -> &'static str {
        match self.act {
            true => {
                "<div class=\"note\">A line number selects the line to comment on; a second one makes it a range.</div>"
            }
            false => "",
        }
    }
}

/// The lines a thread was made on, as they were then.
fn snippet(t: &ReviewThread) -> String {
    let a: &Anchor = &t.original;
    let commit = match (a.commit.as_str(), a.base.as_str()) {
        ("", _) => String::new(),
        // this clone does not have it
        (c, "") => format!(" at <code>{}</code>", esc(short(c))),
        (c, _) => format!(" at <a href=\"/commit/{}\"><code>{}</code></a>", enc(c), esc(short(c))),
    };
    let what = format!("{} of {} ({})", lines(a.start_line, a.end_line), a.path, side_of(a.side));
    let caption = match t.outdated {
        true => format!("These lines are gone or have changed. As reviewed: {}{commit}", esc(&what)),
        false => format!("As reviewed: {}{commit}", esc(&what)),
    };
    let lang = highlight::lang(&a.path);
    let mut state = State::default();
    let first = a.start_line.saturating_sub(a.before.len() as u64);
    let code = a.snippet.split('\n').map(|l| (l, true));
    let all =
        a.before.iter().map(|l| (l.as_str(), false)).chain(code).chain(a.after.iter().map(|l| (l.as_str(), false)));
    let rows: String = all
        .enumerate()
        .map(|(i, (l, on))| {
            let l = l.strip_suffix('\r').unwrap_or(l);
            format!(
                "<tr{}><td class=\"n\">{}</td><td class=\"c\">{}</td></tr>",
                if on { " class=\"on\"" } else { "" },
                first + i as u64,
                highlight::line(lang, l, &mut state)
            )
        })
        .collect();
    format!(
        "<figure class=\"snip\"><figcaption>{caption}</figcaption><div class=\"diff-scroll\" tabindex=\"0\" \
         role=\"region\" aria-label=\"{}\"><table class=\"code\">{rows}</table></div></figure>",
        esc(&what)
    )
}

/// What a POST to `/branch/<name>/thread` did: what to say, and the page to go to (its query and fragment).
pub struct Done {
    pub result: Result<String>,
    pub query: String,
    pub fragment: String,
    pub draft: String,
}

pub fn post(repo: &Repo, name: &str, f: &HashMap<String, String>) -> Done {
    let field = |k: &str| f.get(k).map(|s| s.trim()).unwrap_or_default();
    let said = f.get("text").map(|t| t.replace("\r\n", "\n")).unwrap_or_default();
    let words = Some(said.trim()).filter(|t| !t.is_empty());
    let mut query = if field("view") == "split" { vec!["view=split".to_string()] } else { vec![] };
    let (id, action) = (field("thread"), field("action"));
    let done = match action {
        "create" => create(repo, name, &field, &said),
        "reply" => repo.review_reply(name, id, &said).map(|t| (t, "Reply added.".to_string())),
        "resolve" => repo.review_resolve(name, id, words).map(|t| (t, "Thread resolved.".to_string())),
        "reopen" => repo.review_reopen(name, id, words).map(|t| {
            let more = if t.blocking { " The branch cannot land until it is resolved." } else { "" };
            (t, format!("Thread opened again.{more}"))
        }),
        _ => Err(Error::new(USAGE, "bad_action", "bad action")),
    };
    match done {
        Ok((t, text)) => {
            query.push(format!("thread={}", enc(&t.id)));
            Done { result: Ok(text), query: query.join("&"), fragment: t.id, draft: String::new() }
        }
        Err(e) => {
            let fragment = if action == "create" {
                query.extend(["path", "side", "from", "to"].map(|k| format!("{k}={}", enc(field(k)))));
                "compose".to_string()
            } else {
                query.push(format!("thread={}", enc(id)));
                enc(id)
            };
            let draft = if action == "create" { said } else { String::new() };
            Done { result: Err(e), query: query.join("&"), fragment, draft }
        }
    }
}

fn create<'f>(repo: &Repo, name: &str, field: &dyn Fn(&str) -> &'f str, said: &str) -> Result<(ReviewThread, String)> {
    let bad = |what: &str| Error::new(USAGE, "invalid_range", format!("{what} is not a line number"));
    let line = |k: &str| field(k).parse::<u64>().map_err(|_| bad(&format!("\"{}\"", field(k))));
    let side = Side::parse(field("side")).ok_or_else(|| Error::new(USAGE, "bad_side", "the side is old or new"))?;
    let from = line("from")?;
    let to = if field("to").is_empty() { from } else { line("to")? };
    let point = |line| Point { path: field("path").to_string(), side, line };
    let request_fix = field("request_fix") == "1";
    let at = Some(field("commit").to_string()).filter(|c| !c.is_empty());
    let new = NewThread { from: point(from), to: Some(point(to)), text: said.to_string(), request_fix, at };
    let t = repo.review_comment(name, &new)?;
    let text = match request_fix {
        true => "Fix requested; the branch cannot land until the thread is resolved.",
        false => "Thread started.",
    };
    Ok((t, text.to_string()))
}
