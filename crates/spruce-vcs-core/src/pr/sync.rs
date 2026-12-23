//! `pr sync`: GitHub's view of a PR, merged into the task's `pr.toml` (only what is new, keyed by GitHub ids),
//! attachments downloaded into blobs, and verdicts turned into spruce review comments. Then the threads on lines that
//! GitHub lacks go there (`threads.rs`).

use super::data::{self, Attachment, Discussion, PrCheck};
use super::{FILE, FILE_PREFIX, Gh, PrRef, PrSynced};
use crate::error::{Error, Result, USAGE};
use crate::meta::{self, BranchMeta};
use crate::redact::Redactor;
use crate::repo::Repo;
use crate::review::{self, Comment, Review, Verdict};
use crate::util::now;
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::sync::OnceLock;

/// The most one attachment may take: bigger ones keep only their URL.
pub const FILE_CAP: u64 = 10 << 20;
/// The most all attachments of one task may take.
pub const TASK_CAP: u64 = 50 << 20;

/// What GitHub said about a PR, fetched before the metadata changes.
pub(crate) struct Fetched {
    pub pr: Value,
    comments: Vec<Value>,
    reviews: Vec<Value>,
    pub line_comments: Vec<Value>,
    /// `None`: GitHub did not say.
    pub threads: Option<Vec<super::threads::Remote>>,
    events: Vec<Value>,
    commits: Vec<Value>,
    checks: Vec<PrCheck>,
    review_decision: Option<String>,
}

const DECISION: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewDecision}}}";

pub(crate) fn no_pr(branch: &str) -> Error {
    Error::new(USAGE, "no_pr", format!("{branch} has no pull request"))
        .next(format!("spruce pr open {branch}"))
        .next("spruce pr adopt <number>")
}

pub(crate) fn fetch(repo: &Repo, gh: &Gh, pr: &PrRef) -> Result<Fetched> {
    let (dir, host) = (&repo.root, pr.host.as_str());
    let base = format!("repos/{}", pr.repo);
    let n = pr.number;
    let pages = |p: String| gh.api_pages(dir, host, &p, None);
    let v = gh.api(dir, host, &format!("{base}/pulls/{n}"))?;
    let sha = data::s(&v["head"], "sha");
    // CI may be hidden from the login (fine-grained tokens): best effort
    let mut checks = vec![];
    if !sha.is_empty() {
        let runs =
            gh.api_pages(dir, host, &format!("{base}/commits/{sha}/check-runs?per_page=100"), Some("check_runs"));
        checks.extend(runs.unwrap_or_default().iter().filter_map(|r| data::check_run_of(r, &sha)));
        if let Ok(st) = gh.api(dir, host, &format!("{base}/commits/{sha}/status")) {
            let list = st["statuses"].as_array().cloned().unwrap_or_default();
            checks.extend(list.iter().filter_map(|r| data::status_of(r, &sha)));
        }
    }
    // only GraphQL tells the review decision: best effort
    let (owner, name) = pr.repo.split_once('/').unwrap_or_default();
    let number = n.to_string();
    let review_decision = gh
        .graphql(dir, host, DECISION, &[("owner", owner), ("name", name)], &[("number", number.as_str())])
        .ok()
        .and_then(|d| d["repository"]["pullRequest"]["reviewDecision"].as_str().map(String::from));
    Ok(Fetched {
        review_decision,
        threads: super::threads::fetch(repo, gh, pr),
        comments: pages(format!("{base}/issues/{n}/comments?per_page=100"))?,
        reviews: pages(format!("{base}/pulls/{n}/reviews?per_page=100"))?,
        line_comments: pages(format!("{base}/pulls/{n}/comments?per_page=100"))?,
        events: pages(format!("{base}/issues/{n}/timeline?per_page=100")).unwrap_or_default(),
        commits: pages(format!("{base}/pulls/{n}/commits?per_page=100"))?,
        checks,
        pr: v,
    })
}

/// A `PrRef` from GitHub's PR object.
pub(crate) fn pr_ref(v: &Value, host: &str, repo: &str) -> PrRef {
    let head_repo = v["head"]["repo"]["full_name"].as_str().map(String::from);
    PrRef {
        host: host.to_string(),
        repo: repo.to_string(),
        number: v["number"].as_u64().unwrap_or_default(),
        url: data::s(v, "html_url"),
        author: v["user"]["login"].as_str().unwrap_or("ghost").to_string(),
        head_branch: v["head"]["ref"].as_str().map(String::from),
        head_repo,
        remote: None,
    }
}

fn attachment_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"https://(?:[A-Za-z0-9.\-]+/user-attachments/|[A-Za-z0-9.\-]+\.githubusercontent\.com/)[^\s)"'<>\]]+"#,
        )
        .expect("valid regex")
    })
}

/// (url as found, where) of every attachment linked from the fetched texts.
fn linked(f: &Fetched) -> Vec<(String, String)> {
    let mut texts: Vec<(String, &str)> = vec![("body".into(), f.pr["body"].as_str().unwrap_or_default())];
    for (kind, list) in [("comment", &f.comments), ("review", &f.reviews), ("line_comment", &f.line_comments)] {
        for v in list {
            if let (Some(id), Some(b)) = (v["id"].as_u64(), v["body"].as_str()) {
                texts.push((format!("{kind}:{id}"), b));
            }
        }
    }
    let mut out: Vec<(String, String)> = vec![];
    for (from, t) in texts {
        for m in attachment_re().find_iter(t) {
            let url = m.as_str().to_string();
            if !out.iter().any(|(u, _)| key(u) == key(&url)) {
                out.push((url, from.clone()));
            }
        }
    }
    out
}

/// How an attachment is known: its URL without the query (signed URLs carry a short-lived token there).
fn key(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

/// The file's extension: from the URL when it has a short one, else from its first bytes.
fn ext(url: &str, data: &[u8]) -> String {
    let name = key(url).rsplit('/').next().unwrap_or_default();
    if let Some((_, e)) = name.rsplit_once('.')
        && (1..=8).contains(&e.len())
        && e.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return e.to_ascii_lowercase();
    }
    let magic: [(&[u8], &str); 6] = [
        (b"\x89PNG", "png"),
        (b"\xFF\xD8\xFF", "jpg"),
        (b"GIF8", "gif"),
        (b"%PDF", "pdf"),
        (b"RIFF", "webp"),
        (b"PK\x03\x04", "zip"),
    ];
    magic.iter().find(|(m, _)| data.starts_with(m)).map(|(_, e)| e.to_string()).unwrap_or_else(|| "bin".into())
}

/// Downloads of the attachments `old` does not have yet (or failed to fetch for a reason worth a retry):
/// (attachment, bytes when fetched).
fn download(
    repo: &Repo,
    gh: &Gh,
    f: &Fetched,
    old: Option<&Discussion>,
    red: &Redactor,
) -> Vec<(Attachment, Option<Vec<u8>>)> {
    let known = |u: &str| {
        old.and_then(|d| d.files.iter().find(|a| a.url == red.redact(key(u))))
            .is_some_and(|a| a.fetched || matches!(a.reason.as_deref(), Some("too_big" | "over_task_cap")))
    };
    let mut total: u64 = old.map(|d| d.files.iter().filter(|a| a.fetched).filter_map(|a| a.size).sum()).unwrap_or(0);
    let mut out = vec![];
    for (url, from) in linked(f) {
        if known(&url) {
            continue;
        }
        let mut a = Attachment { url: red.redact(key(&url)), from, ..Attachment::default() };
        match gh.download(&repo.root, &url, FILE_CAP) {
            Ok(bytes) if total + bytes.len() as u64 > TASK_CAP => a.reason = Some("over_task_cap".into()),
            Ok(bytes) => {
                total += bytes.len() as u64;
                let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
                a.path = Some(format!("{FILE_PREFIX}{sum}.{}", ext(&url, &bytes)));
                a.sha256 = Some(sum);
                a.size = Some(bytes.len() as u64);
                a.fetched = true;
                out.push((a, Some(bytes)));
                continue;
            }
            Err(why) => a.reason = Some(red.redact(&why)),
        }
        out.push((a, None));
    }
    out
}

fn upsert<T: Clone + PartialEq>(list: &mut Vec<T>, item: T, same: impl Fn(&T) -> bool) -> bool {
    match list.iter_mut().find(|x| same(x)) {
        Some(x) if *x == item => false,
        Some(x) => {
            *x = item;
            false
        }
        None => {
            list.push(item);
            true
        }
    }
}

/// Merge what GitHub said into `d`; counts what is new in `n`. Returns the reviews new to `d`.
fn merge(d: &mut Discussion, f: &Fetched, pr: &PrRef, red: &Redactor, n: &mut PrSynced) -> Vec<data::PrReview> {
    let v = &f.pr;
    d.format = data::FORMAT;
    (d.host, d.repo, d.number, d.url, d.author) =
        (pr.host.clone(), pr.repo.clone(), pr.number, pr.url.clone(), pr.author.clone());
    // (kept when GitHub does not say it: the account may be gone)
    d.author_id = v["user"]["id"].as_u64().or(d.author_id);
    d.title = red.redact(&data::s(v, "title"));
    d.body = red.redact(&data::s(v, "body"));
    d.state = data::state_of(v);
    d.base = data::s(&v["base"], "ref");
    d.head_branch = data::s(&v["head"], "ref");
    d.head_sha = data::s(&v["head"], "sha");
    d.head_repo = v["head"]["repo"]["full_name"].as_str().map(String::from);
    d.created = data::s(v, "created_at");
    d.synced = now();
    for mut c in f.comments.iter().filter_map(data::comment_of) {
        c.body = red.redact(&super::threads::unmarked(&c.body));
        n.comments += upsert(&mut d.comments, c.clone(), |x| x.id == c.id) as usize;
    }
    let mut new_reviews = vec![];
    for mut r in f.reviews.iter().filter_map(data::review_of) {
        r.body = red.redact(&r.body);
        if upsert(&mut d.reviews, r.clone(), |x| x.id == r.id) {
            n.reviews += 1;
            new_reviews.push(r);
        }
    }
    for mut c in f.line_comments.iter().filter_map(data::line_comment_of) {
        c.body = red.redact(&super::threads::unmarked(&c.body));
        n.line_comments += upsert(&mut d.line_comments, c.clone(), |x| x.id == c.id) as usize;
    }
    for e in f.events.iter().filter_map(data::event_of) {
        n.events += upsert(&mut d.events, e.clone(), |x| x.id == e.id) as usize;
    }
    for c in &f.checks {
        n.checks += upsert(&mut d.checks, c.clone(), |x| x.id == c.id) as usize;
    }
    for c in f.commits.iter().filter_map(data::commit_of) {
        n.commits += upsert(&mut d.commits, c.clone(), |x| x.sha == c.sha) as usize;
    }
    d.review_decision = f.review_decision.clone();
    n.state = d.state;
    n.review_decision = d.review_decision.clone();
    n.head = d.head_sha.clone();
    new_reviews
}

/// Spruce review comments for GitHub reviews that approve or request changes, oldest first.
fn verdicts(reviews: &[data::PrReview]) -> Vec<Comment> {
    let mut list: Vec<&data::PrReview> = reviews.iter().collect();
    list.sort_by(|a, b| a.time.cmp(&b.time));
    list.into_iter()
        .filter_map(|r| {
            let verdict = match r.state.as_str() {
                "changes_requested" => Verdict::RequestChanges,
                "approved" => Verdict::Approve,
                _ => return None,
            };
            let text = match r.body.trim() {
                "" if verdict == Verdict::RequestChanges => format!("changes requested on GitHub: {}", r.url),
                t => t.to_string(),
            };
            Some(Comment {
                time: r.time.clone(),
                author: format!("{}{}", review::SYNCED, r.author),
                verdict,
                head: r.commit.clone(),
                text,
            })
        })
        .collect()
}

pub(super) fn read_blob(repo: &Repo, files: &[(String, String)], name: &str) -> Option<String> {
    let (_, id) = files.iter().find(|(n, _)| n == name)?;
    let b = repo.git.read_many(std::slice::from_ref(id)).ok()?.pop()??;
    Some(String::from_utf8_lossy(&b).into_owned())
}

/// What a sync puts in the task's record: what GitHub says now, and the attachments the record lacks.
pub(crate) struct News {
    said: Fetched,
    downloads: Vec<(Attachment, Option<Vec<u8>>)>,
    /// The record with the news in it, before anything of them is masked; only in safe mode.
    raw: Discussion,
}

impl News {
    pub(crate) fn discussion(&self) -> &Discussion {
        &self.raw
    }
}

/// Ask GitHub for the news of `pr`; `known`: what the task has of it. Nothing is written, and safe mode refuses here
/// what may not be kept.
pub(crate) fn news(repo: &Repo, gh: &Gh, pr: &PrRef, known: Option<&Discussion>) -> Result<News> {
    let f = fetch(repo, gh, pr)?;
    let red = Redactor::new(&repo.config.journal.redact_patterns)?;
    let downloads = download(repo, gh, &f, known, &red);
    let mut raw = Discussion::default();
    if let Some(g) = &repo.guard {
        // what GitHub sent, before anything in it is masked, where the record will have it: after what it has
        raw = known.cloned().unwrap_or_default();
        merge(&mut raw, &f, pr, &Redactor::off(), &mut PrSynced::default());
        for (url, from) in linked(&f) {
            let url = key(&url).to_string();
            match raw.files.iter_mut().find(|a| a.url == red.redact(&url)) {
                Some(a) => a.url = url,
                None => raw.files.push(Attachment { url, from, ..Attachment::default() }),
            }
        }
        let mut batch = g.batch();
        batch.record(FILE, toml::to_string(&raw)?.as_bytes());
        for (a, bytes) in &downloads {
            if let (Some(p), Some(b)) = (&a.path, bytes) {
                batch.record(p, b);
            }
        }
        batch.done("pull request sync")?;
    }
    Ok(News { said: f, downloads, raw })
}

/// The sync itself (see [`Repo::pr_sync`]).
pub(crate) fn sync(repo: &Repo, gh: &Gh, branch: &str) -> Result<PrSynced> {
    let (m, commit) = meta::read(&repo.git, branch)?.ok_or_else(|| meta::not_found(branch))?;
    let pr = m.pr.ok_or_else(|| no_pr(branch))?;
    let news = news(repo, gh, &pr, super::discussion_at(repo, &commit).as_ref())?;
    exchange(repo, gh, branch, &pr, news)
}

/// Keep the news, then send the threads GitHub lacks.
pub(crate) fn exchange(repo: &Repo, gh: &Gh, branch: &str, pr: &PrRef, news: News) -> Result<PrSynced> {
    let mut n = keep(repo, branch, pr, news)?;
    super::threads::publish(repo, gh, branch, &mut n)?;
    n.changes_requested = review::changes_requested(repo, &repo.branch(branch)?);
    Ok(n)
}

/// Put the news of `pr` in the record of the task `branch`.
fn keep(repo: &Repo, branch: &str, pr: &PrRef, news: News) -> Result<PrSynced> {
    let News { said: f, downloads, .. } = news;
    let red = Redactor::new(&repo.config.journal.redact_patterns)?;
    let mut blobs = vec![];
    for (a, bytes) in &downloads {
        if let (Some(p), Some(b)) = (&a.path, bytes) {
            blobs.push((p.clone(), repo.write_blob(b)?));
        }
    }
    let result = RefCell::new(PrSynced::default());
    meta::change_files(
        repo,
        branch,
        || Ok(()),
        |_| "pr sync".into(),
        |m: &mut BranchMeta, _, carried| {
            let mut n = PrSynced { branch: branch.to_string(), ..PrSynced::default() };
            let mut d: Discussion =
                read_blob(repo, carried, FILE).and_then(|t| toml::from_str(&t).ok()).unwrap_or_default();
            let mut pr = m.pr.clone().unwrap_or_else(|| pr.clone());
            pr.head_repo = f.pr["head"]["repo"]["full_name"].as_str().map(String::from).or(pr.head_repo);
            let new_reviews = merge(&mut d, &f, &pr, &red, &mut n);
            for (a, _) in &downloads {
                if a.fetched {
                    n.files += 1;
                } else {
                    n.files_skipped += 1;
                }
                upsert(&mut d.files, a.clone(), |x| x.url == a.url);
            }
            let mut r: Review =
                read_blob(repo, carried, review::FILE).and_then(|t| toml::from_str(&t).ok()).unwrap_or_default();
            let mut reviewed = super::threads::import(repo, m, &mut d, &mut r, &f, &red, &mut n);
            let new = verdicts(&new_reviews);
            if !new.is_empty() {
                let known = r.comments.len();
                r.comments.extend(new.iter().cloned());
                // a new change request on the head as it is now takes back "ready", as `spruce review` does
                let head = repo.remote_head(&m.name).unwrap_or_else(|| m.head.clone());
                if r.open_request(m, &head).is_some_and(|i| i >= known) {
                    m.ready_head = None;
                }
                n.verdicts = new.len();
                reviewed = true;
            }
            let text = toml::to_string(&d)?;
            repo.check_record(FILE, text.as_bytes(), "")?;
            let mut files = vec![(FILE.to_string(), repo.write_blob(text.as_bytes())?)];
            files.extend(blobs.iter().filter(|(p, _)| !carried.iter().any(|(c, _)| c == p)).cloned());
            if reviewed {
                let text = toml::to_string(&r)?;
                repo.check_record(review::FILE, text.as_bytes(), "")?;
                files.push((review::FILE.to_string(), repo.write_blob(text.as_bytes())?));
            }
            n.pr = pr.clone();
            m.pr = Some(pr);
            *result.borrow_mut() = n;
            Ok(files)
        },
    )?;
    Ok(result.into_inner())
}
