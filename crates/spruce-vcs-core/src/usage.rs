//! Tokens and estimated cost per session and task branch, read from agent transcripts.
//!
//! The journal keeps `usage` events: `data.rows` are the tokens one model spent for one branch (and price
//! tier), `data.stream` says where they were read from ("main" = the session transcript, otherwise the path
//! of a subagent transcript). Events of the main stream hold increments; an event with `reset: true`
//! replaces everything its stream recorded before (resync, subagent transcripts are always read whole).

use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Event, Rec};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::ts_ms;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const MAIN_STREAM: &str = "main";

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
    /// Price tier other than the standard one: "fast", "long" (long-context prices)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(flatten)]
    pub tokens: Tokens,
}

impl Row {
    fn same(&self, o: &Row) -> bool {
        self.model == o.model && self.tier == o.tier && self.branch == o.branch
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
    out.sort_by(|a, b| (&a.model, &a.tier, &a.branch).cmp(&(&b.model, &b.tier, &b.branch)));
    out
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

/// Prices of one model: standard, above a prompt-length threshold, and fast mode.
#[derive(Clone, Copy, Debug)]
pub struct ModelPrice {
    pub base: Price,
    pub long: Option<(u64, Price)>,
    pub fast: Option<Price>,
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
        Pricing { builtin, overrides: cfg.iter().map(|(k, v)| (normalize(k), v.clone())).collect(), normalize }
    }

    /// Only the config's `[pricing]` table.
    pub fn from_config(repo: &Repo) -> Pricing {
        Pricing::new(vec![], plain_id, &repo.config.pricing)
    }

    pub fn model(&self, model: &str) -> Option<ModelPrice> {
        let id = (self.normalize)(model);
        let builtin = self.builtin.iter().find(|(ids, _)| ids.contains(&id)).map(|(_, p)| *p);
        match self.overrides.iter().find(|(k, _)| *k == id) {
            None => builtin,
            Some((_, o)) => Some(ModelPrice {
                base: o.over(builtin.map(|b| b.base))?,
                long: builtin.and_then(|b| b.long),
                fast: builtin.and_then(|b| b.fast),
            }),
        }
    }

    pub fn price(&self, model: &str, tier: Option<&str>) -> Option<Price> {
        let mp = self.model(model)?;
        Some(match tier {
            Some("fast") => mp.fast.unwrap_or(mp.base),
            Some("long") => mp.long.map(|(_, p)| p).unwrap_or(mp.base),
            _ => mp.base,
        })
    }

    pub fn cost(&self, r: &Row) -> Option<f64> {
        self.price(&r.model, r.tier.as_deref()).map(|p| p.cost(&r.tokens))
    }

    /// Price tier of one request: fast mode, or a prompt above the model's long-context threshold.
    pub fn tier(&self, model: &str, usage: &Value, t: &Tokens) -> Option<String> {
        if usage["speed"].as_str() == Some("fast") {
            return Some("fast".into());
        }
        let (threshold, _) = self.model(model)?.long?;
        (t.prompt() > threshold).then(|| "long".into())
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

/// Usage of the given sessions (all when `None`); sessions idle since before `since_ms` are skipped.
pub fn entries(repo: &Repo, only: Option<&[String]>, since_ms: Option<i64>) -> Result<Vec<Entry>> {
    let mut out = vec![];
    let keep = |s: &str, tip: &journal::Event| {
        // a day of slack: events imported late carry the transcript's time
        only.is_none_or(|o| o.iter().any(|x| x == s)) && since_ms.is_none_or(|c| ts_ms(&tip.time) >= c - 86_400_000)
    };
    for (s, evs) in journal::all_events_where(repo, keep)? {
        out.extend(session_entries(&s, &evs));
    }
    if let Some(c) = since_ms {
        out.retain(|e| ts_ms(&e.time) >= c);
    }
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct Group {
    pub key: String,
    pub tokens: Tokens,
    pub cost: f64,
    /// Tokens of models without a price.
    pub unpriced: u64,
}

impl Group {
    pub fn json(&self, key_name: &str) -> Value {
        let mut v = serde_json::to_value(self.tokens).unwrap_or(json!({}));
        v[key_name] = json!(self.key);
        v["total_tokens"] = json!(self.tokens.total());
        v["cost_usd"] = json!(round(self.cost));
        if self.unpriced > 0 {
            v["unpriced_tokens"] = json!(self.unpriced);
        }
        v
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
    let mut rep = Report::default();
    let mut groups: [BTreeMap<String, Group>; 3] = Default::default();
    for e in entries {
        let cost = pricing.cost(&e.row);
        if cost.is_none() && !rep.unpriced_models.contains(&e.row.model) {
            rep.unpriced_models.push(e.row.model.clone());
        }
        let keys = [model_label(&e.row), e.row.branch.clone().unwrap_or_else(|| NO_BRANCH.into()), e.session.clone()];
        let targets = groups
            .iter_mut()
            .zip(keys)
            .map(|(g, k)| g.entry(k.clone()).or_insert_with(|| Group { key: k, ..Default::default() }));
        for g in targets.chain(std::iter::once(&mut rep.total)) {
            g.tokens.add(&e.row.tokens);
            match cost {
                Some(c) => g.cost += c,
                None => g.unpriced += e.row.tokens.total(),
            }
        }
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

fn breakdown(t: &Tokens) -> String {
    let mut parts = vec![format!("input {}", fmt_tokens(t.input)), format!("output {}", fmt_tokens(t.output))];
    if t.cache_write + t.cache_write_1h > 0 {
        parts.push(format!("cache write {}", fmt_tokens(t.cache_write + t.cache_write_1h)));
    }
    if t.cache_read > 0 {
        parts.push(format!("cache read {}", fmt_tokens(t.cache_read)));
    }
    parts.join(" · ")
}

fn table(title: &str, groups: &[Group], limit: usize, short_keys: bool) -> String {
    let mut s = format!("\n{:<34} {:>8} {:>8} {:>10} {:>10}\n", title, "input", "output", "cache", "est. cost");
    for g in groups.iter().take(limit) {
        let key = if short_keys { crate::journal_store::short_id(&g.key) } else { &g.key };
        let cost = if g.unpriced > 0 && g.cost == 0.0 { "unpriced".into() } else { fmt_cost(g.cost) };
        s.push_str(&format!(
            "  {:<32} {:>8} {:>8} {:>10} {:>10}\n",
            crate::util::one_line(key, 32),
            fmt_tokens(g.tokens.input),
            fmt_tokens(g.tokens.output),
            fmt_tokens(g.tokens.cache_write + g.tokens.cache_write_1h + g.tokens.cache_read),
            cost
        ));
    }
    if groups.len() > limit {
        s.push_str(&format!("  … {} more\n", groups.len() - limit));
    }
    s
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
            Some(all.into_iter().filter(|l| l.store.id() == id).map(|l| l.name).collect())
        }
        Some(g) => Some(vec![journal::resolve_session(repo, Some(g.clone()))?]),
        None => None,
    };
    let mut es = entries(repo, only.as_deref(), since_ms)?;
    if let Some(b) = &branch {
        es.retain(|e| e.row.branch.as_deref() == Some(b.as_str()));
    }

    let rep = report(pricing, &es);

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
    let t = &rep.total.tokens;
    let mut human = format!(
        "usage{}\ntokens  {}  ({}) · {} requests\ncost    {} (estimate from list prices; override with [pricing.\"<model>\"] in .spruce/config.toml)\n",
        if scope.is_empty() { String::new() } else { format!(" · {}", scope.join(" · ")) },
        fmt_tokens(t.total()),
        breakdown(t),
        t.requests,
        fmt_cost(rep.total.cost)
    );
    if !rep.unpriced_models.is_empty() {
        human.push_str(&format!("no price for: {} (tokens counted, cost left out)\n", rep.unpriced_models.join(", ")));
    }
    if es.is_empty() {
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
    });
    let mut out = Out::new(human, data);
    if es.is_empty() {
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
