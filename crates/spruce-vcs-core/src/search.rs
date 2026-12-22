//! `spruce search`: full-text search over the agent journal — prompts, replies, tool calls.
//!
//! The searchable text of every session is cached in `<git common dir>/spruce/search-cache/<session>.json`,
//! keyed by the session's journal ref tip. A grown session is extended with its new events only; a rewritten
//! one is rebuilt. Tool outputs are not cached: `--deep` reads them straight from the journal. The store of a journal
//! repository keeps such a cache of its own; journals in ordinary files are read as they are.

use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Event};
use crate::journal_store::{self as store, Store};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::ts_ms;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

const CACHE_VERSION: u32 = 1;
const SNIPPET_BEFORE: usize = 60;
const SNIPPET_LEN: usize = 220;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Prompt,
    Message,
    Tool,
    /// PR discussions kept by `spruce pr sync`: body, comments, reviews, line comments.
    Pr,
    All,
}

impl Kind {
    pub fn parse(s: &str) -> Result<Kind> {
        Ok(match s {
            "prompt" | "prompts" => Kind::Prompt,
            "message" | "messages" | "reply" => Kind::Message,
            "tool" | "tools" => Kind::Tool,
            "pr" | "prs" => Kind::Pr,
            "all" | "" => Kind::All,
            _ => {
                return Err(Error::new(
                    USAGE,
                    "bad_type",
                    format!("unknown type '{s}' (expected prompt, message, tool, pr or all)"),
                ));
            }
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Prompt => "prompt",
            Kind::Message => "message",
            Kind::Tool => "tool",
            Kind::Pr => "pr",
            Kind::All => "all",
        }
    }

    /// Whether an event of type `kind` belongs to this filter.
    pub fn accepts(self, kind: &str, user_prompt: bool) -> bool {
        match self {
            Kind::Prompt => user_prompt,
            Kind::Message => matches!(kind, "message" | "thinking"),
            Kind::Tool => matches!(kind, "tool" | "tool.call"),
            Kind::Pr => kind == "pr",
            Kind::All => true,
        }
    }
}

/// The searchable part of one journal event.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Doc {
    pub seq: u64,
    pub time: String,
    pub kind: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub user_prompt: bool,
    /// (field, text with whitespace collapsed): prompt, text, summary, input, output.
    #[serde(default)]
    pub fields: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    tip: String,
    docs: Vec<Doc>,
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

fn flat(v: &Value) -> String {
    let mut parts = vec![];
    strings(v, &mut parts);
    squash(&parts.join(" · "))
}

fn doc_of(e: &Event, deep: bool) -> Doc {
    let d = &e.data;
    let mut fields: Vec<(String, String)> = vec![];
    let mut push = |name: &str, text: String| {
        if !text.is_empty() {
            fields.push((name.to_string(), text));
        }
    };
    let body = d["prompt"].as_str().map(|p| ("prompt", p)).or_else(|| d["text"].as_str().map(|t| ("text", t)));
    match body {
        Some((name, t)) => push(name, squash(t)),
        None => push("summary", squash(&e.summary)),
    }
    if !d["input"].is_null() {
        push("input", flat(&d["input"]));
    }
    if deep && !d["output"].is_null() {
        push("output", flat(&d["output"]));
    }
    Doc {
        seq: e.seq,
        time: e.time.clone(),
        kind: e.kind.clone(),
        branch: e.branch.clone(),
        user_prompt: journal::is_user_prompt(e),
        fields,
    }
}

/// Docs of the journal commits `rev-list --first-parent --reverse <range>` lists.
fn read_docs(repo: &Repo, range: &str, deep: bool) -> Result<Vec<Doc>> {
    let list = repo.git.run(&["rev-list", "--first-parent", "--reverse", range])?;
    let specs: Vec<String> = list.lines().filter(|l| !l.is_empty()).map(|c| format!("{c}:event.json")).collect();
    Ok(repo
        .git
        .read_many(&specs)?
        .into_iter()
        .flatten()
        .filter_map(|b| serde_json::from_slice::<Event>(&b).ok())
        .map(|e| doc_of(&e, deep))
        .collect())
}

fn cache_dir(repo: &Repo) -> Option<PathBuf> {
    let common = repo.git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let d = PathBuf::from(common).join("spruce").join("search-cache");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

/// A session's docs from the cache, extended (or rebuilt) up to `tip`. The cache is best effort:
/// when it cannot be read or written, the journal is read directly.
fn cached_docs(repo: &Repo, dir: Option<&PathBuf>, session: &str, tip: &str) -> Result<Vec<Doc>> {
    let path = dir.map(|d| d.join(format!("{session}.json")));
    let old: Option<CacheFile> = path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<CacheFile>(&b).ok())
        .filter(|c| c.version == CACHE_VERSION);
    let docs = match old {
        Some(c) if c.tip == tip => return Ok(c.docs),
        Some(mut c) if repo.git.is_ancestor(&c.tip, tip) => {
            c.docs.extend(read_docs(repo, &format!("{}..{tip}", c.tip), false)?);
            c.docs
        }
        _ => read_docs(repo, tip, false)?,
    };
    if let Some(p) = path {
        let file = CacheFile { version: CACHE_VERSION, tip: tip.to_string(), docs };
        let tmp = p.with_extension(format!("tmp{}", std::process::id()));
        if serde_json::to_vec(&file).ok().is_some_and(|b| std::fs::write(&tmp, b).is_ok()) {
            let _ = std::fs::rename(&tmp, &p);
        }
        return Ok(file.docs);
    }
    Ok(docs)
}

/// Drop the cached text of a pruned session.
pub(crate) fn forget(repo: &Repo, session: &str) {
    if let Some(d) = cache_dir(repo) {
        let _ = std::fs::remove_file(d.join(format!("{session}.json")));
    }
}

/// (session, its source, docs) of every journal session of every source (or those `session` names by prefix, with
/// `<source>:` in front only there).
fn load(repo: &Repo, session: Option<&str>, deep: bool) -> Result<Vec<(String, String, Vec<Doc>)>> {
    let (source, want) = store::split(session.unwrap_or_default());
    let stores = match source {
        Some(s) => vec![store::by_id(repo, s)?],
        None => store::all(repo),
    };
    let want = (!want.is_empty()).then_some(want);
    let mut found: Vec<(&Store, String, Vec<Doc>)> = vec![];
    for s in &stores {
        let docs = match s {
            Store::Project => load_refs(repo, want, deep)?,
            Store::Remote(r) if r.exists() => load_refs(&r.repo, want, deep)?,
            Store::Remote(_) => vec![],
            Store::Local(l) => {
                let mut all = vec![];
                for (name, _) in l.sessions()?.into_iter().filter(|(n, _)| want.is_none_or(|w| n.starts_with(w))) {
                    let docs = l.events(&name)?.iter().map(|(_, e)| doc_of(e, deep)).collect();
                    all.push((name, docs));
                }
                all
            }
        };
        found.extend(docs.into_iter().map(|(name, d)| (s, name, d)));
    }
    if let Some(w) = want.filter(|_| found.is_empty()) {
        return Err(
            Error::new(USAGE, "unknown_session", format!("no journal session '{w}'")).next("spruce journal sessions")
        );
    }
    let mut count = std::collections::BTreeMap::<String, usize>::new();
    for (_, name, _) in &found {
        *count.entry(name.clone()).or_default() += 1;
    }
    // one source was asked for: its names still have to say so where another source has the session
    let twice = |name: &str| count[name] > 1 || (source.is_some() && store::locate(repo, name).is_err());
    Ok(found
        .into_iter()
        .map(|(s, name, d)| (if twice(&name) { format!("{}:{name}", s.id()) } else { name }, s.id().to_string(), d))
        .collect())
}

/// [`load`] of the journals in the refs of `repo`.
fn load_refs(repo: &Repo, session: Option<&str>, deep: bool) -> Result<Vec<(String, Vec<Doc>)>> {
    let out = repo.git.run(&["for-each-ref", "--format=%(refname)\t%(objectname)", journal::PREFIX])?;
    let mut tips: Vec<(String, String)> = out
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(r, c)| (r.trim_start_matches(journal::PREFIX).to_string(), c.to_string()))
        .collect();
    let dir = if deep { None } else { cache_dir(repo) };
    match session {
        Some(s) => {
            tips.retain(|(name, _)| name.starts_with(s));
        }
        None => {
            // forget sessions whose refs are gone
            if let Some(d) = &dir
                && let Ok(rd) = std::fs::read_dir(d)
            {
                for f in rd.flatten() {
                    let name = f.file_name().to_string_lossy().into_owned();
                    let stale = match name.strip_suffix(".json") {
                        Some(s) => !tips.iter().any(|(t, _)| t == s),
                        None => true,
                    };
                    if stale {
                        let _ = std::fs::remove_file(f.path());
                    }
                }
            }
        }
    }
    tips.into_iter()
        .map(|(s, tip)| {
            let docs = if deep { read_docs(repo, &tip, true)? } else { cached_docs(repo, dir.as_ref(), &s, &tip)? };
            Ok((s, docs))
        })
        .collect()
}

/// The branch each doc belongs to. Branches start lazily, at the first change, so a turn that begins on
/// main (the prompt, early replies) belongs to the branch the turn went on to start.
fn effective_branches(docs: &[Doc], main: &str) -> Vec<Option<String>> {
    let mut res: Vec<Option<String>> = docs.iter().map(|d| d.branch.clone()).collect();
    let mut pending: Vec<usize> = vec![];
    for (i, d) in docs.iter().enumerate() {
        let work = d.branch.as_deref().filter(|b| *b != main);
        if d.user_prompt {
            pending.clear();
        }
        match work {
            Some(b) => {
                for j in pending.drain(..) {
                    res[j] = Some(b.to_string());
                }
            }
            None => pending.push(i),
        }
    }
    res
}

/// Words and `"quoted phrases"`, lowercased; all of them must match.
pub fn parse_query(q: &str) -> Vec<String> {
    let mut terms = vec![];
    for (i, part) in q.split('"').enumerate() {
        if i % 2 == 1 {
            let p = squash(part).to_lowercase();
            if !p.is_empty() {
                terms.push(p);
            }
        } else {
            terms.extend(part.split_whitespace().map(str::to_lowercase));
        }
    }
    terms.dedup();
    terms
}

/// Lowercased text and, for every byte of it (plus the end), the byte offset in `s` it came from.
fn lower_map(s: &str) -> (String, Vec<usize>) {
    let mut low = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len() + 1);
    for (i, c) in s.char_indices() {
        for l in c.to_lowercase() {
            let before = low.len();
            low.push(l);
            map.extend(std::iter::repeat_n(i, low.len() - before));
        }
    }
    map.push(s.len());
    (low, map)
}

/// Byte ranges in `text` where each term occurs; `None` for a term that does not occur.
fn find_terms(text: &str, terms: &[String]) -> Vec<Vec<(usize, usize)>> {
    let (low, map) = lower_map(text);
    terms.iter().map(|t| low.match_indices(t.as_str()).map(|(a, m)| (map[a], map[a + m.len()])).collect()).collect()
}

#[derive(Serialize, Debug)]
pub struct Hit {
    pub session: String,
    /// The journal source of the session ([`crate::journal_store`]); none for a PR.
    pub source: Option<String>,
    pub step: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub branch: Option<String>,
    pub time: String,
    #[serde(skip)]
    pub user_prompt: bool,
    pub field: String,
    pub snippet: String,
    /// Highlighted ranges in `snippet`, in characters (Unicode scalar values), end exclusive.
    pub matches: Vec<(usize, usize)>,
    /// A hit in a PR discussion (`type` = `pr`; `session` is empty, `step` the GitHub id, 0 for the PR's text):
    /// `owner/name#n`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    /// Who wrote it (PR hits).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Where it is on GitHub (PR hits).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

pub struct Found {
    pub terms: Vec<String>,
    pub total: usize,
    pub hits: Vec<Hit>,
}

pub struct Opts {
    pub kind: Kind,
    pub branch: Option<String>,
    pub session: Option<String>,
    pub deep: bool,
    pub limit: usize,
}

fn floor_char(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// A window of `text` around the first match, with the matches inside it as char offsets.
fn snippet(text: &str, mut ranges: Vec<(usize, usize)>) -> (String, Vec<(usize, usize)>) {
    ranges.sort();
    let first = ranges.first().map(|r| r.0).unwrap_or(0);
    let mut start = floor_char(text, first.saturating_sub(SNIPPET_BEFORE * 2));
    // count back SNIPPET_BEFORE chars, then forward to a word start
    let back: Vec<(usize, char)> = text[start..first].char_indices().collect();
    if back.len() > SNIPPET_BEFORE {
        start += back[back.len() - SNIPPET_BEFORE].0;
    }
    if start > 0
        && let Some(sp) = text[start..first].find(' ')
    {
        start += sp + 1;
    }
    let end = text[start..].char_indices().nth(SNIPPET_LEN).map(|(i, _)| start + i).unwrap_or(text.len());
    let (pre, post) = (if start > 0 { "…" } else { "" }, if end < text.len() { "…" } else { "" });
    let snip = format!("{pre}{}{post}", &text[start..end]);
    let off = pre.chars().count();
    let chars = |a: usize, b: usize| text[a..b].chars().count();
    let mut marks: Vec<(usize, usize)> = vec![];
    for (a, b) in ranges {
        let (a, b) = (a.max(start), b.min(end));
        if a >= b {
            continue;
        }
        let m = (off + chars(start, a), off + chars(start, b));
        match marks.last_mut() {
            Some(last) if m.0 <= last.1 => last.1 = last.1.max(m.1),
            _ => marks.push(m),
        }
    }
    (snip, marks)
}

/// (field, snippet, highlighted char ranges in the snippet) of the field that matches the most terms.
type Match = (String, String, Vec<(usize, usize)>);

fn match_doc(d: &Doc, terms: &[String]) -> Option<Match> {
    let per_field: Vec<Vec<Vec<(usize, usize)>>> = d.fields.iter().map(|(_, t)| find_terms(t, terms)).collect();
    let all = (0..terms.len()).all(|k| per_field.iter().any(|f| !f[k].is_empty()));
    if !all {
        return None;
    }
    let best = (0..d.fields.len())
        .max_by_key(|&i| (per_field[i].iter().filter(|r| !r.is_empty()).count(), std::cmp::Reverse(i)))?;
    let (field, text) = &d.fields[best];
    let (snip, marks) = snippet(text, per_field[best].iter().flatten().copied().collect());
    Some((field.clone(), snip, marks))
}

pub fn search(repo: &Repo, query: &str, o: &Opts) -> Result<Found> {
    let terms = parse_query(query);
    if terms.is_empty() {
        return Err(Error::new(USAGE, "empty_query", "nothing to search for").next("spruce search <words>"));
    }
    let mut hits = vec![];
    for (s, from, mut docs) in load(repo, o.session.as_deref(), o.deep)? {
        docs.sort_by_key(|d| (ts_ms(&d.time), d.seq));
        let branches = effective_branches(&docs, &repo.main);
        for (d, b) in docs.iter().zip(branches) {
            if !o.kind.accepts(&d.kind, d.user_prompt) || o.branch.as_ref().is_some_and(|want| b.as_ref() != Some(want))
            {
                continue;
            }
            if let Some((field, snippet, matches)) = match_doc(d, &terms) {
                hits.push(Hit {
                    session: s.clone(),
                    source: Some(from.clone()),
                    step: d.seq,
                    kind: d.kind.clone(),
                    branch: b,
                    time: d.time.clone(),
                    user_prompt: d.user_prompt,
                    field,
                    snippet,
                    matches,
                    pr: None,
                    author: None,
                    url: None,
                });
            }
        }
    }
    if matches!(o.kind, Kind::All | Kind::Pr) && o.session.is_none() {
        hits.extend(pr_hits(repo, &terms, o.branch.as_deref())?);
    }
    hits.sort_by_key(|h| std::cmp::Reverse((ts_ms(&h.time), h.step)));
    let total = hits.len();
    hits.truncate(o.limit);
    Ok(Found { terms, total, hits })
}

/// Hits in the PR discussions of every task (or of `branch`).
fn pr_hits(repo: &Repo, terms: &[String], branch: Option<&str>) -> Result<Vec<Hit>> {
    let tasks: Vec<(String, String)> = crate::meta::list(&repo.git)?
        .into_iter()
        .filter(|(m, _)| m.pr.is_some() && branch.is_none_or(|b| b == m.name))
        .map(|(m, c)| (m.name, c))
        .collect();
    let specs: Vec<String> = tasks.iter().map(|(_, c)| format!("{c}:{}", crate::pr::FILE)).collect();
    let mut hits = vec![];
    for ((name, _), blob) in tasks.iter().zip(repo.git.read_many(&specs)?) {
        let Some(d) = blob.and_then(|b| toml::from_str::<crate::pr::Discussion>(&String::from_utf8_lossy(&b)).ok())
        else {
            continue;
        };
        let key = format!("{}#{}", d.repo, d.number);
        let mut docs: Vec<(u64, &str, &str, &str, String, String)> =
            vec![(0, "body", &d.created, &d.author, d.url.clone(), format!("{} {}", d.title, d.body))];
        docs.extend(
            d.comments
                .iter()
                .map(|c| (c.id, "comment", c.time.as_str(), c.author.as_str(), c.url.clone(), c.body.clone())),
        );
        docs.extend(
            d.reviews
                .iter()
                .filter(|r| !r.body.trim().is_empty())
                .map(|r| (r.id, "review", r.time.as_str(), r.author.as_str(), r.url.clone(), r.body.clone())),
        );
        docs.extend(d.line_comments.iter().map(|c| {
            let at = format!("{}:{} {}", c.path, c.line.or(c.original_line).unwrap_or(0), c.body);
            (c.id, "line_comment", c.time.as_str(), c.author.as_str(), c.url.clone(), at)
        }));
        for (id, field, time, author, url, text) in docs {
            let doc = Doc {
                seq: id,
                time: time.to_string(),
                kind: "pr".into(),
                branch: Some(name.clone()),
                user_prompt: false,
                fields: vec![(field.to_string(), squash(&text))],
            };
            if let Some((field, snippet, matches)) = match_doc(&doc, terms) {
                hits.push(Hit {
                    session: String::new(),
                    source: None,
                    step: id,
                    kind: "pr".into(),
                    branch: Some(name.clone()),
                    time: doc.time,
                    user_prompt: false,
                    field,
                    snippet,
                    matches,
                    pr: Some(key.clone()),
                    author: Some(author.to_string()),
                    url: Some(url),
                });
            }
        }
    }
    Ok(hits)
}

/// `snippet` with its matches wrapped by `open`/`close`, each plain piece passed through `plain`.
pub fn mark(h: &Hit, plain: impl Fn(&str) -> String, open: &str, close: &str) -> String {
    let chars: Vec<char> = h.snippet.chars().collect();
    let piece = |a: usize, b: usize| plain(&chars[a..b].iter().collect::<String>());
    let mut out = String::new();
    let mut at = 0;
    for &(a, b) in &h.matches {
        out.push_str(&piece(at, a));
        out.push_str(open);
        out.push_str(&piece(a, b));
        out.push_str(close);
        at = b;
    }
    out.push_str(&piece(at, chars.len()));
    out
}

/// `color`: highlight matches with terminal escapes instead of «guillemets».
pub fn cmd(repo: &Repo, query: Vec<String>, o: Opts, color: bool) -> Result<Out> {
    let query = query.join(" ");
    let f = search(repo, &query, &o)?;
    let (open, close) = if color { ("\x1b[1;33m", "\x1b[0m") } else { ("«", "»") };
    let mut human = match f.total {
        0 => format!("no matches for {query}"),
        t if t > f.hits.len() => format!("{t} matches, newest {} shown (-n to see more)", f.hits.len()),
        t => format!("{t} match{}", if t == 1 { "" } else { "es" }),
    };
    for h in &f.hits {
        let when = h.time.get(..16).unwrap_or(&h.time).replace('T', " ");
        if let Some(pr) = &h.pr {
            human.push_str(&format!(
                "\n\n{pr}  {} @{}  {}  {when}\n    {}",
                h.field,
                h.author.as_deref().unwrap_or(""),
                h.branch.as_deref().unwrap_or("-"),
                mark(h, str::to_string, open, close)
            ));
            continue;
        }
        human.push_str(&format!(
            "\n\n{}  #{:<4} {:<8} {}  {when}\n    {}",
            store::short_id(&h.session),
            h.step,
            h.kind,
            h.branch.as_deref().unwrap_or("-"),
            mark(h, str::to_string, open, close)
        ));
    }
    let mut out = Out::new(
        human,
        json!({ "query": query, "terms": f.terms, "type": o.kind.as_str(), "deep": o.deep, "total": f.total,
                "results": f.hits }),
    );
    if let Some(h) = f.hits.first().filter(|h| h.pr.is_some()) {
        out = out.next(format!("spruce pr show {}", h.branch.as_deref().unwrap_or("")));
    } else if let Some(h) = f.hits.first() {
        out = out.next(format!("spruce journal show {} --session {}", h.step, h.session));
    }
    if f.total == 0 && !o.deep {
        out = out.next(format!("spruce search --deep {query}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_terms() {
        assert_eq!(parse_query("Redo  \"Auth  Flow\" now"), vec!["redo", "auth flow", "now"]);
        assert_eq!(parse_query("\"unclosed phrase"), vec!["unclosed phrase"]);
        assert_eq!(parse_query("Авторизацию"), vec!["авторизацию"]);
    }

    #[test]
    fn cyrillic_offsets() {
        let r = find_terms("Переделай АВТОРИЗАЦИЮ", &["авторизацию".into()]);
        assert_eq!(r[0], vec![("Переделай ".len(), "Переделай АВТОРИЗАЦИЮ".len())]);
    }

    #[test]
    fn snippet_marks() {
        let text = format!("{} needle tail", "word ".repeat(40));
        let ranges = find_terms(&text, &["needle".into()]).remove(0);
        let (s, m) = snippet(&text, ranges);
        assert!(s.starts_with('…'));
        let got: String = s.chars().skip(m[0].0).take(m[0].1 - m[0].0).collect();
        assert_eq!(got, "needle");
    }
}
