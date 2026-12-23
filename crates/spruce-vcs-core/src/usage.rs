//! Tokens and estimated cost per session and task branch, read from agent transcripts.
//!
//! The journal keeps `usage` events: `data.rows` are the tokens one model spent for one branch (and price
//! tier), `data.stream` says where they were read from ("main" = the session transcript, otherwise the path
//! of a subagent transcript). Events of the main stream hold increments; an event with `reset: true`
//! replaces everything its stream recorded before (resync, subagent transcripts are always read whole).
//!
//! What an agent does not report is unknown, not zero: a row names the counters its requests lack (`missing`), and a
//! session whose agent talked but reported nothing is [`Unmeasured`]. Sums say whether they are all there is
//! ([`Status`]).

use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Event, Rec};
use crate::journal_store as store;
use crate::journal_summary as summary;
use crate::output::Out;
use crate::repo::Repo;
use crate::util::ts_ms;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const MAIN_STREAM: &str = "main";

/// The counters a request may lack, as [`Row::missing`] names them (`cache_write` covers both kinds of cache writes).
pub const COUNTERS: [&str; 4] = ["input", "output", "cache_write", "cache_read"];

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Tokens {
    #[serde(skip_serializing_if = "is_zero")]
    pub input: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub output: u64,
    /// 5-minute cache writes
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write_1h: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_read: u64,
    /// API requests (distinct assistant messages)
    #[serde(skip_serializing_if = "is_zero")]
    pub requests: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_write_1h + self.cache_read
    }

    /// Everything the model read: what long-context pricing tiers are based on.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_write + self.cache_write_1h + self.cache_read
    }

    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
        self.cache_read += o.cache_read;
        self.requests += o.requests;
    }

    /// `message.usage` of a transcript line.
    pub fn from_usage(u: &Value) -> Tokens {
        let n = |v: &Value| v.as_u64().unwrap_or(0);
        let split = &u["cache_creation"];
        let w1h = n(&split["ephemeral_1h_input_tokens"]);
        let written = n(&u["cache_creation_input_tokens"]).max(n(&split["ephemeral_5m_input_tokens"]) + w1h);
        Tokens {
            input: n(&u["input_tokens"]),
            output: n(&u["output_tokens"]),
            cache_write: written - w1h.min(written),
            cache_write_1h: w1h.min(written),
            cache_read: n(&u["cache_read_input_tokens"]),
            requests: 0,
        }
    }

    /// The counters `message.usage` of a transcript line should have and does not. (Claude Code leaves out those of the
    /// cache when a request did not use it.)
    pub fn missing_in(u: &Value) -> Vec<String> {
        ["input", "output"].into_iter().filter(|k| !u[format!("{k}_tokens")].is_u64()).map(String::from).collect()
    }

    /// What `self` has beyond `seen`, field by field; `seen` becomes the maximum of both.
    pub fn take_new(&self, seen: &mut Tokens) -> Tokens {
        let d = |a: u64, b: &mut u64| {
            let r = a.saturating_sub(*b);
            *b = (*b).max(a);
            r
        };
        Tokens {
            input: d(self.input, &mut seen.input),
            output: d(self.output, &mut seen.output),
            cache_write: d(self.cache_write, &mut seen.cache_write),
            cache_write_1h: d(self.cache_write_1h, &mut seen.cache_write_1h),
            cache_read: d(self.cache_read, &mut seen.cache_read),
            requests: 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub model: String,
    /// Price tier other than the standard one: "fast", "long" (long-context prices), "fast+long"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(flatten)]
    pub tokens: Tokens,
    /// Counters ([`COUNTERS`]) these requests were reported without: their zeros mean "unknown".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl Row {
    fn same(&self, o: &Row) -> bool {
        self.model == o.model && self.tier == o.tier && self.branch == o.branch && self.missing == o.missing
    }
}

pub fn merge_row(rows: &mut Vec<Row>, r: Row) {
    match rows.iter_mut().find(|x| x.same(&r)) {
        Some(x) => x.tokens.add(&r.tokens),
        None => rows.push(r),
    }
}

pub fn canon(rows: &[Row]) -> Vec<Row> {
    let mut out = vec![];
    for r in rows {
        merge_row(&mut out, r.clone());
    }
    out.retain(|r| r.tokens != Tokens::default());
    out.sort_by(|a, b| (&a.model, &a.tier, &a.branch, &a.missing).cmp(&(&b.model, &b.tier, &b.branch, &b.missing)));
    out
}

/// What `all` has beyond `counted`; `None` when it does not contain it (something was counted otherwise).
pub fn rows_beyond(all: &[Row], counted: &[Row]) -> Option<Vec<Row>> {
    let (mut rest, counted) = (canon(all), canon(counted));
    for c in &counted {
        let t = &mut rest.iter_mut().find(|r| r.same(c))?.tokens;
        t.input = t.input.checked_sub(c.tokens.input)?;
        t.output = t.output.checked_sub(c.tokens.output)?;
        t.cache_write = t.cache_write.checked_sub(c.tokens.cache_write)?;
        t.cache_write_1h = t.cache_write_1h.checked_sub(c.tokens.cache_write_1h)?;
        t.cache_read = t.cache_read.checked_sub(c.tokens.cache_read)?;
        t.requests = t.requests.checked_sub(c.tokens.requests)?;
    }
    Some(canon(&rest))
}

// ---------- pricing ----------

/// USD per million tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
}

pub const fn p(input: f64, output: f64, cache_write: f64, cache_write_1h: f64, cache_read: f64) -> Price {
    Price { input, output, cache_write, cache_write_1h, cache_read }
}

impl Price {
    pub fn cost(&self, t: &Tokens) -> f64 {
        (t.input as f64 * self.input
            + t.output as f64 * self.output
            + t.cache_write as f64 * self.cache_write
            + t.cache_write_1h as f64 * self.cache_write_1h
            + t.cache_read as f64 * self.cache_read)
            / 1e6
    }
}

/// Prices of one model: standard, above a prompt-length threshold, fast mode, and both at once.
#[derive(Clone, Copy, Debug)]
pub struct ModelPrice {
    pub base: Price,
    pub long: Option<(u64, Price)>,
    pub fast: Option<Price>,
    pub fast_long: Option<Price>,
}

/// `[pricing."<model>"]` in the config: USD per million tokens. Fields left out keep the built-in price; for
/// a model without one, cache prices follow the standard multipliers of `input` (1.25x, 2x, 0.1x).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PriceOverride {
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub cache_write: Option<f64>,
    pub cache_write_1h: Option<f64>,
    pub cache_read: Option<f64>,
}

impl PriceOverride {
    pub fn over(&self, b: Option<Price>) -> Option<Price> {
        let input = self.input.or(b.map(|b| b.input))?;
        Some(Price {
            input,
            output: self.output.or(b.map(|b| b.output))?,
            cache_write: self.cache_write.or(b.map(|b| b.cache_write)).unwrap_or(input * 1.25),
            cache_write_1h: self.cache_write_1h.or(b.map(|b| b.cache_write_1h)).unwrap_or(input * 2.0),
            cache_read: self.cache_read.or(b.map(|b| b.cache_read)).unwrap_or(input * 0.1),
        })
    }
}

/// Known prices of models: a built-in table (given by the caller; spruce-vcs-core knows no vendor) overlaid with
/// `[pricing."<model>"]` from the config.
pub struct Pricing {
    builtin: Vec<(Vec<String>, ModelPrice)>,
    overrides: Vec<(String, PriceOverride)>,
    normalize: fn(&str) -> String,
    /// (model ids, from when (ms), price): announced changes of the built-in prices, the earliest first.
    changes: Vec<(Vec<String>, i64, ModelPrice)>,
}

/// Model ids as they are: lower-cased and trimmed.
pub fn plain_id(model: &str) -> String {
    model.trim().to_ascii_lowercase()
}

impl Pricing {
    /// `builtin`: (model ids, price); `normalize` maps a model id as agents report it to the table's ids.
    pub fn new(
        builtin: Vec<(Vec<String>, ModelPrice)>,
        normalize: fn(&str) -> String,
        cfg: &BTreeMap<String, PriceOverride>,
    ) -> Pricing {
        let overrides = cfg.iter().map(|(k, v)| (normalize(k), v.clone())).collect();
        Pricing { builtin, overrides, normalize, changes: vec![] }
    }

    /// The same with built-in prices that change at a given time (epoch ms), the earliest change first.
    pub fn changing(mut self, changes: Vec<(Vec<String>, i64, ModelPrice)>) -> Pricing {
        self.changes = changes;
        self
    }

    /// Only the config's `[pricing]` table.
    pub fn from_config(repo: &Repo) -> Pricing {
        Pricing::new(vec![], plain_id, &repo.config.pricing)
    }

    /// The prices of a model now.
    pub fn model(&self, model: &str) -> Option<ModelPrice> {
        self.model_at(model, chrono::Utc::now().timestamp_millis())
    }

    /// The prices of a model at a time (epoch ms).
    pub fn model_at(&self, model: &str, at: i64) -> Option<ModelPrice> {
        let id = (self.normalize)(model);
        let listed = self.builtin.iter().find(|(ids, _)| ids.contains(&id)).map(|(_, p)| *p);
        let changed = self.changes.iter().rfind(|(ids, from, _)| *from <= at && ids.contains(&id)).map(|(.., p)| *p);
        let builtin = changed.or(listed);
        match self.overrides.iter().find(|(k, _)| *k == id) {
            None => builtin,
            Some((_, o)) => {
                let base = o.over(builtin.map(|b| b.base))?;
                Some(ModelPrice {
                    base,
                    long: builtin.and_then(|b| b.long),
                    // the only price there is, is the one given
                    fast: Some(builtin.and_then(|b| b.fast).unwrap_or(base)),
                    fast_long: builtin.and_then(|b| b.fast_long),
                })
            }
        }
    }

    pub fn price(&self, model: &str, tier: Option<&str>) -> Option<Price> {
        self.price_at(model, tier, chrono::Utc::now().timestamp_millis())
    }

    /// `None`: no price is known, for the model or for this tier of it.
    pub fn price_at(&self, model: &str, tier: Option<&str>, at: i64) -> Option<Price> {
        let mp = self.model_at(model, at)?;
        match tier {
            Some("fast") => mp.fast,
            Some("long") => Some(mp.long.map(|(_, p)| p).unwrap_or(mp.base)),
            Some("fast+long") => mp.fast_long,
            _ => Some(mp.base),
        }
    }

    pub fn cost(&self, r: &Row) -> Option<f64> {
        self.price(&r.model, r.tier.as_deref()).map(|p| p.cost(&r.tokens))
    }

    /// Price tier of one request: fast mode, a prompt above the model's long-context threshold, or both.
    pub fn tier(&self, model: &str, usage: &Value, t: &Tokens) -> Option<String> {
        let long = self.model(model).and_then(|m| m.long).is_some_and(|(threshold, _)| t.prompt() > threshold);
        let tier = match (usage["speed"].as_str() == Some("fast"), long) {
            (true, true) => "fast+long",
            (true, false) => "fast",
            (false, true) => "long",
            (false, false) => return None,
        };
        Some(tier.into())
    }
}

/// Rows of one stream as the journal has them now (after the last reset).
pub fn stream_rows(evs: &[(String, Event)], stream: &str) -> Option<Vec<Row>> {
    let mut rows: Option<Vec<Row>> = None;
    for (_, e) in evs.iter().filter(|(_, e)| e.kind == "usage" && stream_of(e) == stream) {
        let list = rows.get_or_insert_with(Vec::new);
        if e.data["reset"] == true {
            list.clear();
        }
        list.extend(serde_json::from_value::<Vec<Row>>(e.data["rows"].clone()).unwrap_or_default());
    }
    rows
}

pub fn stream_of(e: &Event) -> &str {
    e.data["stream"].as_str().unwrap_or(MAIN_STREAM)
}

#[allow(clippy::too_many_arguments)]
pub fn record_rows(
    repo: &Repo,
    agent: &str,
    session: &str,
    stream: &str,
    reset: bool,
    rows: Vec<Row>,
    time: Option<String>,
    branch: Option<String>,
) -> Result<usize> {
    let mut total = Tokens::default();
    rows.iter().for_each(|r| total.add(&r.tokens));
    let mut data = Map::new();
    data.insert("stream".into(), json!(stream));
    if reset {
        data.insert("reset".into(), json!(true));
    }
    let summary = format!(
        "{} tokens in {} request(s){}",
        fmt_tokens(total.total()),
        total.requests,
        if stream == MAIN_STREAM { "" } else { " (subagent)" }
    );
    let branch = branch.or_else(|| rows.iter().rev().find_map(|r| r.branch.clone()));
    data.insert("rows".into(), serde_json::to_value(rows)?);
    let mut r = Rec::new("usage", &summary, Value::Object(data));
    r.time = time;
    r.branch = branch;
    crate::journal::record_step(repo, crate::journal_spool::StepId::New, session, agent, r)?.kept()?;
    Ok(1)
}

// ---------- reading the journal ----------

#[derive(Clone, Debug)]
pub struct Entry {
    pub session: String,
    pub time: String,
    pub row: Row,
}

/// Usage rows of one session's events (any order), resets applied.
pub fn session_entries(session: &str, evs: &[(String, Event)]) -> Vec<Entry> {
    let mut usage: Vec<&Event> = evs.iter().map(|(_, e)| e).filter(|e| e.kind == "usage").collect();
    usage.sort_by_key(|e| e.seq);
    let mut streams: Vec<(&str, Vec<Entry>)> = vec![];
    for e in usage {
        let s = stream_of(e);
        let i = match streams.iter().position(|(x, _)| *x == s) {
            Some(i) => i,
            None => {
                streams.push((s, vec![]));
                streams.len() - 1
            }
        };
        if e.data["reset"] == true {
            streams[i].1.clear();
        }
        for row in serde_json::from_value::<Vec<Row>>(e.data["rows"].clone()).unwrap_or_default() {
            streams[i].1.push(Entry { session: session.to_string(), time: e.time.clone(), row });
        }
    }
    streams.into_iter().flat_map(|(_, v)| v).collect()
}

/// A session whose agent worked without its tokens ever being reported.
#[derive(Clone, Debug)]
pub struct Unmeasured {
    pub session: String,
    /// The branches it worked on.
    pub branches: Vec<String>,
}

/// What is known of the usage of some sessions, and which of them nothing is known of.
#[derive(Default)]
pub struct Counted {
    pub entries: Vec<Entry>,
    pub unmeasured: Vec<Unmeasured>,
}

/// The session, when a model answered in it (since `since_ms`) and no event has its token counts.
pub fn unmeasured(session: &str, evs: &[(String, Event)], since_ms: Option<i64>) -> Option<Unmeasured> {
    let mut found: Option<Unmeasured> = None;
    for (_, e) in evs {
        match e.kind.as_str() {
            "usage" => return None,
            "message" | "stop" if since_ms.is_none_or(|c| ts_ms(&e.time) >= c) => {
                let u = found.get_or_insert_with(|| Unmeasured { session: session.to_string(), branches: vec![] });
                if let Some(b) = &e.branch
                    && !u.branches.contains(b)
                {
                    u.branches.push(b.clone());
                }
            }
            _ => {}
        }
    }
    found
}

/// Usage of the given sessions (all when `None`); sessions idle since before `since_ms` are skipped.
pub fn entries(repo: &Repo, only: Option<&[String]>, since_ms: Option<i64>) -> Result<Vec<Entry>> {
    Ok(counted(repo, only, since_ms)?.entries)
}

/// [`entries`], and the sessions that have none though an agent worked in them. Sessions whose journals were pruned
/// count by what was kept of them.
pub fn counted(repo: &Repo, only: Option<&[String]>, since_ms: Option<i64>) -> Result<Counted> {
    let mut out = Counted::default();
    let keep = |s: &str, tip: &journal::Event| {
        // a day of slack: events imported late carry the transcript's time
        only.is_none_or(|o| o.iter().any(|x| x == s)) && since_ms.is_none_or(|c| ts_ms(&tip.time) >= c - 86_400_000)
    };
    let mut pruned = summary::all(repo);
    for (s, evs) in journal::all_events_where(repo, keep)? {
        let gone = (!pruned.is_empty())
            .then(|| (store::source_of(repo, &s), store::split(&s).1))
            .and_then(|(source, bare)| pruned.iter().position(|p| p.source == source && p.session == bare));
        match gone.map(|i| pruned.swap_remove(i).beside(Some(&evs))) {
            Some(b) => {
                let live: &[(String, Event)] = if b.instead { &[] } else { &evs };
                out.entries.extend(b.pruned.entries(&s, live));
                out.unmeasured.extend(b.pruned.unmeasured(&s, live, since_ms));
            }
            None => {
                out.entries.extend(session_entries(&s, &evs));
                out.unmeasured.extend(unmeasured(&s, &evs, since_ms));
            }
        }
    }
    for p in pruned {
        let name = p.name(repo);
        if only.is_none_or(|o| o.contains(&name)) {
            out.entries.extend(p.entries(&name, &[]));
            out.unmeasured.extend(p.unmeasured(&name, &[], since_ms));
        }
    }
    if let Some(c) = since_ms {
        out.entries.retain(|e| ts_ms(&e.time) >= c);
    }
    Ok(out)
}

/// [`counted`] for the task `branch`: of `sessions` (those with a journal that worked on it) and of those whose journals
/// were pruned.
pub fn counted_on(repo: &Repo, sessions: &[String], branch: &str) -> Result<Counted> {
    let mut only = sessions.to_vec();
    let pruned = summary::all(repo).into_iter().filter(|p| p.on(branch)).map(|p| p.name(repo));
    only.extend(pruned.filter(|n| !sessions.contains(n)));
    Ok(counted(repo, Some(&only), None)?.on_branch(branch))
}

/// The journal of this session was pruned after tokens of `stream` were counted in it: who counts that stream from the
/// start again has to say so (`reset`), or they count twice.
pub fn was_pruned(repo: &Repo, session: &str, stream: &str) -> bool {
    let all = summary::all(repo);
    if all.is_empty() {
        return false;
    }
    let (source, bare) = match store::split(session) {
        (Some(s), bare) => (s.to_string(), bare),
        // a session that is recorded goes to the active source
        (None, bare) => (store::active_id(repo).unwrap_or_default(), bare),
    };
    all.iter().any(|p| p.source == source && p.session == bare && p.counted(stream))
}

impl Counted {
    /// Only what was done for this branch.
    pub fn on_branch(mut self, branch: &str) -> Counted {
        self.entries.retain(|e| e.row.branch.as_deref() == Some(branch));
        self.unmeasured.retain(|u| u.branches.iter().any(|b| b == branch));
        self.unmeasured.iter_mut().for_each(|u| u.branches = vec![branch.to_string()]);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.unmeasured.is_empty()
    }
}

/// How much of a sum is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// All of it: a zero is a measured zero.
    Complete,
    /// A part: the sum is at least this.
    Partial,
    /// Nothing: the sum is zero because nothing was reported (or, of a cost, because no price is known).
    Unknown,
}

#[derive(Clone, Debug, Default)]
pub struct Group {
    pub key: String,
    pub tokens: Tokens,
    pub cost: f64,
    /// Tokens of models without a price.
    pub unpriced: u64,
    /// Counters some requests were reported without ([`COUNTERS`]).
    pub missing: Vec<String>,
    /// Sessions of which no tokens are known.
    pub unmeasured: u64,
    /// Which of [`COUNTERS`] some request did report.
    reported: [bool; 4],
    /// Some tokens have a price.
    priced: bool,
    /// Something that costs is not in `cost`.
    cost_gap: bool,
}

impl Group {
    fn add(&mut self, row: &Row, price: Option<&Price>) {
        self.tokens.add(&row.tokens);
        for (i, c) in COUNTERS.iter().enumerate() {
            if !row.missing.iter().any(|m| m == c) {
                self.reported[i] = true;
            } else if !self.missing.iter().any(|m| m == c) {
                self.missing.push(c.to_string());
            }
        }
        let Some(p) = price else {
            self.unpriced += row.tokens.total();
            self.cost_gap = true;
            return;
        };
        self.cost += p.cost(&row.tokens);
        // cache writes that are not told apart are in the input: that matters only when they cost something else
        self.cost_gap |= row.missing.iter().any(|m| m != "cache_write" || p.cache_write != p.input);
        self.priced |= row.tokens.total() > 0 || row.missing.is_empty();
    }

    fn lacks(&self, counter: &str) -> bool {
        self.missing.iter().any(|m| m == counter)
    }

    /// Of one of [`COUNTERS`].
    pub fn counter_status(&self, counter: &str) -> Status {
        let reported = COUNTERS.iter().position(|c| *c == counter).is_some_and(|i| self.reported[i]);
        let gap = self.unmeasured > 0 || self.lacks(counter);
        match (reported, gap) {
            (_, false) => Status::Complete,
            (true, true) => Status::Partial,
            (false, true) => Status::Unknown,
        }
    }

    /// Of all tokens together. Cache writes an agent does not tell apart are counted as input: they miss from the
    /// split, not from the sum.
    pub fn tokens_status(&self) -> Status {
        let each = ["input", "output", "cache_read"].map(|c| self.counter_status(c));
        if each.iter().all(|s| *s == Status::Complete) {
            Status::Complete
        } else if each.iter().all(|s| *s == Status::Unknown) {
            Status::Unknown
        } else {
            Status::Partial
        }
    }

    pub fn cost_status(&self) -> Status {
        match (self.priced, self.cost_gap || self.unmeasured > 0) {
            (_, false) => Status::Complete,
            (true, true) => Status::Partial,
            (false, true) => Status::Unknown,
        }
    }

    /// For people: `12k`, `12k+` (at least that) or `?`.
    pub fn show(&self, counters: &[&str]) -> String {
        let t = &self.tokens;
        let n = |c: &str| match c {
            "input" => t.input,
            "output" => t.output,
            "cache_write" => t.cache_write + t.cache_write_1h,
            _ => t.cache_read,
        };
        let each: Vec<Status> = counters.iter().map(|c| self.counter_status(c)).collect();
        shown(&fmt_tokens(counters.iter().map(|c| n(c)).sum()), &each)
    }

    /// All tokens for people, as in [`Group::show`].
    pub fn show_total(&self) -> String {
        shown(&fmt_tokens(self.tokens.total()), &[self.tokens_status()])
    }

    /// The cost for people: `~$1.23`, `~$1.23+` (at least that), `unpriced` or `?` (no tokens known).
    pub fn show_cost(&self) -> String {
        match self.cost_status() {
            Status::Unknown if self.unpriced > 0 => "unpriced".into(),
            s => shown(&fmt_cost(self.cost), &[s]),
        }
    }

    pub fn json(&self, key_name: &str) -> Value {
        let t = &self.tokens;
        let n = |counter: &str, n: u64| match self.counter_status(counter) {
            Status::Unknown => Value::Null,
            _ => json!(n),
        };
        let mut v = json!({
            "input": n("input", t.input),
            "output": n("output", t.output),
            "cache_write": n("cache_write", t.cache_write),
            "cache_write_1h": n("cache_write", t.cache_write_1h),
            "cache_read": n("cache_read", t.cache_read),
            "requests": t.requests,
            "total_tokens": t.total(),
            "tokens_status": self.tokens_status(),
            "cost_usd": round(self.cost),
            "cost_status": self.cost_status(),
        });
        v[key_name] = json!(self.key);
        if self.unpriced > 0 {
            v["unpriced_tokens"] = json!(self.unpriced);
        }
        if !self.missing.is_empty() {
            v["missing_counters"] = json!(self.missing);
        }
        if self.unmeasured > 0 {
            v["unmeasured_sessions"] = json!(self.unmeasured);
        }
        v
    }
}

fn shown(n: &str, parts: &[Status]) -> String {
    if parts.iter().all(|s| *s == Status::Complete) {
        n.into()
    } else if parts.iter().all(|s| *s == Status::Unknown) {
        "?".into()
    } else {
        format!("{n}+")
    }
}

fn round(c: f64) -> f64 {
    (c * 10_000.0).round() / 10_000.0
}

#[derive(Default)]
pub struct Report {
    pub total: Group,
    pub by_model: Vec<Group>,
    pub by_branch: Vec<Group>,
    pub by_session: Vec<Group>,
    pub unpriced_models: Vec<String>,
}

pub const NO_BRANCH: &str = "(no branch)";

pub fn model_label(r: &Row) -> String {
    match &r.tier {
        Some(t) => format!("{} ({t})", r.model),
        None => r.model.clone(),
    }
}

pub fn report(pricing: &Pricing, entries: &[Entry]) -> Report {
    summed(pricing, entries, &[])
}

/// [`report`] of what is known and of the sessions nothing is known of.
pub fn report_of(pricing: &Pricing, counted: &Counted) -> Report {
    summed(pricing, &counted.entries, &counted.unmeasured)
}

fn summed(pricing: &Pricing, entries: &[Entry], unmeasured: &[Unmeasured]) -> Report {
    let mut rep = Report::default();
    let mut groups: [BTreeMap<String, Group>; 3] = Default::default();
    fn group(m: &mut BTreeMap<String, Group>, k: String) -> &mut Group {
        m.entry(k.clone()).or_insert_with(|| Group { key: k, ..Default::default() })
    }
    for e in entries {
        let price = pricing.price_at(&e.row.model, e.row.tier.as_deref(), ts_ms(&e.time));
        if price.is_none() && !rep.unpriced_models.contains(&e.row.model) {
            rep.unpriced_models.push(e.row.model.clone());
        }
        let keys = [model_label(&e.row), e.row.branch.clone().unwrap_or_else(|| NO_BRANCH.into()), e.session.clone()];
        for (m, k) in groups.iter_mut().zip(keys) {
            group(m, k).add(&e.row, price.as_ref());
        }
        rep.total.add(&e.row, price.as_ref());
    }
    for u in unmeasured {
        let none = [NO_BRANCH.to_string()];
        for b in if u.branches.is_empty() { &none[..] } else { &u.branches[..] } {
            group(&mut groups[1], b.clone()).unmeasured += 1;
        }
        group(&mut groups[2], u.session.clone()).unmeasured += 1;
        rep.total.unmeasured += 1;
    }
    let sorted = |m: BTreeMap<String, Group>| {
        let mut v: Vec<Group> = m.into_values().collect();
        v.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.tokens.total().cmp(&a.tokens.total())));
        v
    };
    let [a, b, c] = groups;
    rep.by_model = sorted(a);
    rep.by_branch = sorted(b);
    rep.by_session = sorted(c);
    rep
}

// ---------- formatting ----------

pub fn fmt_tokens(n: u64) -> String {
    let f = |x: f64, unit: &str| {
        let s = if x < 9.95 { format!("{x:.1}") } else { format!("{x:.0}") };
        format!("{}{unit}", s.trim_end_matches(".0"))
    };
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => f(n as f64 / 1e3, "k"),
        1_000_000..1_000_000_000 => f(n as f64 / 1e6, "M"),
        _ => f(n as f64 / 1e9, "B"),
    }
}

/// Estimated cost: "~$1.23", "<$0.01".
pub fn fmt_cost(c: f64) -> String {
    if c == 0.0 {
        "$0".into()
    } else if c < 0.01 {
        "<$0.01".into()
    } else {
        format!("~${c:.2}")
    }
}

/// `7d`, `12h`, `30m`, `2w`, or a date / RFC 3339 time → epoch milliseconds.
pub fn parse_since(s: &str) -> Result<i64> {
    let bad = || Error::new(USAGE, "bad_since", format!("--since: expected 7d, 12h, 2w or a date, got '{s}'"));
    let s = s.trim();
    if let Some(unit) = s.chars().last().filter(|c| "mhdw".contains(*c))
        && let Ok(n) = s[..s.len() - 1].parse::<i64>()
    {
        let mins = match unit {
            'm' => n,
            'h' => n * 60,
            'd' => n * 1440,
            _ => n * 10_080,
        };
        return Ok(chrono::Utc::now().timestamp_millis() - mins * 60_000);
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(d.and_hms_opt(0, 0, 0).ok_or_else(bad)?.and_utc().timestamp_millis());
    }
    chrono::DateTime::parse_from_rfc3339(s).map(|t| t.timestamp_millis()).map_err(|_| bad())
}

fn breakdown(g: &Group) -> String {
    let mut parts = vec![format!("input {}", g.show(&["input"])), format!("output {}", g.show(&["output"]))];
    for (c, label) in [("cache_write", "cache write"), ("cache_read", "cache read")] {
        let n = g.show(&[c]);
        if n != "0" {
            parts.push(format!("{label} {n}"));
        }
    }
    parts.join(" · ")
}

fn table(title: &str, groups: &[Group], limit: usize, short_keys: bool) -> String {
    let mut s = format!("\n{:<34} {:>8} {:>8} {:>10} {:>10}\n", title, "input", "output", "cache", "est. cost");
    for g in groups.iter().take(limit) {
        let key = if short_keys { crate::journal_store::short_id(&g.key) } else { &g.key };
        s.push_str(&format!(
            "  {:<32} {:>8} {:>8} {:>10} {:>10}\n",
            crate::util::one_line(key, 32),
            g.show(&["input"]),
            g.show(&["output"]),
            g.show(&["cache_write", "cache_read"]),
            g.show_cost()
        ));
    }
    if groups.len() > limit {
        s.push_str(&format!("  … {} more\n", groups.len() - limit));
    }
    s
}

/// What is not in the sums, for people (`None`: nothing).
pub fn gaps(rep: &Report) -> Option<String> {
    let mut parts = vec![];
    if rep.total.unmeasured > 0 {
        parts.push(format!("{} session(s) without any token counts", rep.total.unmeasured));
    }
    if !rep.total.missing.is_empty() {
        let names = rep.total.missing.join(", ").replace('_', " ");
        parts.push(format!("some requests were reported without: {names}"));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// `spruce usage`: tokens and estimated cost, by model, branch and session.
pub fn cmd(
    repo: &Repo,
    pricing: &Pricing,
    branch: Option<String>,
    session: Option<String>,
    since: Option<String>,
) -> Result<Out> {
    let since_ms = since.as_deref().map(parse_since).transpose()?;
    let only = match &session {
        // `<source>:`: every session there
        Some(g) if g.ends_with(':') && crate::journal_store::split(g).0.is_some() => {
            let id = crate::journal_store::by_id(repo, g.trim_end_matches(':'))?.id().to_string();
            let all = crate::journal_store::listed(repo)?;
            let mut names: Vec<String> = all.into_iter().filter(|l| l.store.id() == id).map(|l| l.name).collect();
            let pruned = summary::all(repo).into_iter().filter(|p| p.source == id).map(|p| p.name(repo));
            let pruned: Vec<String> = pruned.filter(|n| !names.contains(n)).collect();
            names.extend(pruned);
            Some(names)
        }
        Some(g) => Some(vec![journal::resolve_session(repo, Some(g.clone())).or_else(|e| {
            let pruned = summary::resolve(repo, g).filter(|_| e.slug == "unknown_session");
            pruned.map(|(name, _)| name).ok_or(e)
        })?]),
        None => None,
    };
    let mut all = counted(repo, only.as_deref(), since_ms)?;
    if let Some(b) = &branch {
        all = all.on_branch(b);
    }
    let rep = report_of(pricing, &all);

    let one = match only.as_deref() {
        Some([s]) => Some(s),
        _ => None,
    };
    let mut scope = vec![];
    if let Some(s) = &since {
        scope.push(format!("since {s}"));
    }
    if let Some(b) = &branch {
        scope.push(format!("branch {b}"));
    }
    if let Some(s) = one {
        scope.push(format!("session {s}"));
    }
    let mut human = format!(
        "usage{}\ntokens  {}  ({}) · {} requests\ncost    {} (estimate from list prices; override with [pricing.\"<model>\"] in .spruce/config.toml)\n",
        if scope.is_empty() { String::new() } else { format!(" · {}", scope.join(" · ")) },
        rep.total.show_total(),
        breakdown(&rep.total),
        rep.total.tokens.requests,
        rep.total.show_cost()
    );
    if let Some(g) = gaps(&rep) {
        human.push_str(&format!("not all is known (`+`: at least that much, `?`: not reported): {g}\n"));
    }
    if !rep.unpriced_models.is_empty() {
        human.push_str(&format!("no price for: {} (tokens counted, cost left out)\n", rep.unpriced_models.join(", ")));
    }
    if all.is_empty() {
        human =
            "no usage recorded yet (it is read from agent transcripts; `spruce journal resync --all` backfills)".into();
    } else {
        human.push_str(&table("by model", &rep.by_model, 20, false));
        if branch.is_none() {
            human.push_str(&table("by branch", &rep.by_branch, 15, false));
        }
        if only.as_ref().is_none_or(|o| o.len() > 1) {
            human.push_str(&table("by session", &rep.by_session, 10, true));
        }
    }
    let data = json!({
        "filter": { "branch": branch, "session": one, "since": since },
        "cost_is_estimate": true,
        "total": rep.total.json("scope"),
        "by_model": rep.by_model.iter().map(|g| g.json("model")).collect::<Vec<_>>(),
        "by_branch": rep.by_branch.iter().map(|g| g.json("branch")).collect::<Vec<_>>(),
        "by_session": rep.by_session.iter().map(|g| g.json("session")).collect::<Vec<_>>(),
        "unpriced_models": rep.unpriced_models,
        "unmeasured_sessions": all.unmeasured.iter().map(|u| &u.session).collect::<Vec<_>>(),
    });
    let mut out = Out::new(human, data);
    if all.entries.is_empty() {
        out = out.next("spruce journal resync --all");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_fields_and_formatting() {
        let t = Tokens::from_usage(&json!({ "input_tokens": 3, "output_tokens": 4, "cache_read_input_tokens": 5,
            "cache_creation_input_tokens": 10, "cache_creation": { "ephemeral_1h_input_tokens": 6 } }));
        assert_eq!((t.input, t.output, t.cache_write, t.cache_write_1h, t.cache_read), (3, 4, 4, 6, 5));
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1_000), "1k");
        assert_eq!(fmt_tokens(12_345), "12k");
        assert_eq!(fmt_tokens(2_450_000), "2.5M");
        assert_eq!(fmt_cost(0.004), "<$0.01");
        assert_eq!(fmt_cost(1.234), "~$1.23");
        assert!(parse_since("7d").is_ok() && parse_since("2026-12-01").is_ok() && parse_since("soon").is_err());
    }
}
