//! `pr adopt`, `pr open`, `pr reply` and `pr attach`.

use super::gh::{self, GhRepo};
use super::sync::{self, no_pr, pr_ref};
use super::{Gh, OpenPr, PrRef, PrTask};
use crate::api::Adopt;
use crate::error::{CONFLICT, Error, GENERAL, NETWORK, Result, USAGE};
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::redact::Redactor;
use crate::repo::{RefUpdate, Repo};
use crate::util::{first_line, now, rand_hex, short};

/// The line every PR body `pr open` makes ends with.
pub const MADE_WITH: &str = "made with spruce";

fn remote_or_default<'a>(repo: &'a Repo, remote: Option<&'a str>) -> &'a str {
    remote.unwrap_or(&repo.remote)
}

pub(crate) fn adopt(repo: &Repo, gh: &Gh, number: u64, remote: Option<&str>, name: Option<&str>) -> Result<PrTask> {
    let remote = remote_or_default(repo, remote);
    let r = gh::repo_of_remote(repo, gh, remote)?;
    let name = name.map(String::from).unwrap_or_else(|| format!("pr-{number}"));
    crate::ops::validate_name(repo, &name)?;
    if repo.git.rev(&meta_ref(&name)).is_some() || repo.local_head(&name).is_some() {
        return Err(Error::new(USAGE, "branch_exists", format!("branch '{name}' already exists"))
            .next(format!("spruce pr sync {name}")));
    }
    let v = gh.api(&repo.root, &r.host, &format!("repos/{}/pulls/{number}", r.repo))?;
    // the PR's head, by a full refspec: no pattern, and nothing else of the remote is pruned
    let spec = format!("+refs/pull/{number}/head:refs/heads/{name}");
    repo.git.run(&["fetch", "--quiet", "--no-prune", "--no-tags", "--no-write-fetch-head", remote, &spec])?;
    let head = repo.local_head(&name).ok_or_else(|| Error::not_found("commit", format!("PR #{number} has no head")))?;
    let red = Redactor::new(&repo.config.journal.redact_patterns)?;
    let title = data_s(&v, "title");
    let body = data_s(&v, "body");
    let description = if body.trim().is_empty() { title } else { format!("{title}\n\n{}", body.trim()) };
    let adopted = repo.branch_adopt(Adopt {
        name: name.clone(),
        description: red.redact(&description),
        external_id: Some(format!("{}#{number}", r.repo)),
        push: repo.has_remote(),
        ..Adopt::default()
    });
    if let Err(e) = adopted {
        let _ = repo.git.run(&["branch", "-D", &name]);
        return Err(e);
    }
    let pr = pr_ref(&v, &r.host, &r.repo);
    record(repo, &name, &pr, "pr adopt")?;
    sync::sync(repo, gh, &name)?;
    Ok(PrTask { branch: name, head, pr })
}

fn data_s(v: &serde_json::Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// Put `pr` in the task's metadata.
fn record(repo: &Repo, name: &str, pr: &PrRef, event: &str) -> Result<BranchMeta> {
    let pr = pr.clone();
    meta::mutate(repo, name, event, move |m| {
        m.pr = Some(pr.clone());
        Ok(())
    })
}

/// Title and body for the PR: given, else the description's first line and the rest; the body ends with one
/// `made with spruce` line.
pub(crate) fn title_body(desc: &str, o: &OpenPr) -> (String, String) {
    let title = o.title.clone().unwrap_or_else(|| first_line(desc).to_string());
    let rest = || desc.trim().lines().skip(1).collect::<Vec<_>>().join("\n").trim().to_string();
    let body = o.body.clone().unwrap_or_else(rest);
    let body = body.trim_end().trim_end_matches(MADE_WITH).trim_end();
    let body = if body.is_empty() { MADE_WITH.to_string() } else { format!("{body}\n\n{MADE_WITH}") };
    (title, body)
}

/// Can the gh login push to `r`?
fn can_push(repo: &Repo, gh: &Gh, r: &GhRepo) -> Result<bool> {
    let out = gh.run(&repo.root, &["repo", "view", &r.arg(), "--json", "viewerPermission"])?;
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    Ok(matches!(v["viewerPermission"].as_str(), Some("ADMIN" | "MAINTAIN" | "WRITE")))
}

fn push_denied(e: &Error) -> bool {
    let m = e.message.to_lowercase();
    e.code() == NETWORK || m.contains("denied") || m.contains("403") || m.contains("permission")
}

/// Only the code: `head` to `refs/heads/<branch>` of `remote`, no tags, no other refs.
fn push_code(repo: &Repo, remote: &str, head: &str, branch: &str) -> Result<()> {
    let spec = format!("{head}:refs/heads/{branch}");
    repo.git.run(&["push", "--quiet", "--no-follow-tags", "--recurse-submodules=no", remote, &spec]).map(|_| ())
}

/// The user's fork of `upstream` as remote `fork` (made once with `gh repo fork`); (remote, owner of the fork).
fn fork(repo: &Repo, gh: &Gh, upstream: &GhRepo) -> Result<(String, String)> {
    let user: serde_json::Value = gh.api(&repo.root, &upstream.host, "user")?;
    let login = user["login"].as_str().unwrap_or_default().to_string();
    if repo.git.ok(&["remote", "get-url", "fork"]) {
        let url = repo.git.run(&["remote", "get-url", "fork"])?;
        let owner = gh::parse_remote_url(&url).map(|r| r.repo.split('/').next().unwrap_or_default().to_string());
        return Ok(("fork".into(), owner.unwrap_or(login)));
    }
    gh.run(&repo.root, &["repo", "fork", &upstream.arg(), "--remote=false", "--clone=false"])?;
    let url = format!("https://{}/{login}/{}.git", upstream.host, upstream.name());
    repo.git.run(&["remote", "add", "fork", &url])?;
    Ok(("fork".into(), login))
}

pub(crate) fn open(repo: &Repo, gh: &Gh, branch: &str, o: &OpenPr) -> Result<PrRef> {
    repo.fetch_soft()?;
    let (m, _) = meta::read(&repo.git, branch)?.ok_or_else(|| meta::not_found(branch))?;
    if m.status != Status::Open {
        return Err(Error::new(USAGE, "not_open", format!("{branch} is {}", m.status.as_str())));
    }
    if let Some(pr) = &m.pr {
        return Err(Error::new(USAGE, "pr_exists", format!("{branch} already has PR {}", pr.url))
            .next(format!("spruce pr sync {branch}")));
    }
    if m.description.trim().is_empty() && o.title.is_none() {
        return Err(Error::new(USAGE, "no_description", format!("{branch} has no description to title the PR"))
            .next("spruce desc \"<what and why>\""));
    }
    let head = repo
        .local_head(branch)
        .or_else(|| repo.remote_head(branch))
        .ok_or_else(|| Error::new(USAGE, "unpublished", format!("{branch} has no commits")))?;
    let upstream = gh::repo_of_remote(repo, gh, &repo.remote)?;
    // the task remote when the login may push there, else a fork
    let mut target = None;
    if can_push(repo, gh, &upstream)? {
        let published = repo.remote_head(branch);
        if let Some(p) = &published
            && *p != head
            && !repo.git.is_ancestor(p, &head)
        {
            return Err(Error::new(CONFLICT, "diverged", format!("the remote {branch} has commits you don't have"))
                .next("spruce pull"));
        }
        let up = RefUpdate { src: Some(head.clone()), dst: format!("refs/heads/{branch}"), expect: published.clone() };
        match if published.as_deref() == Some(head.as_str()) { Ok(()) } else { repo.push(&[up]) } {
            Ok(()) => target = Some((repo.remote.clone(), None)),
            Err(e) if push_denied(&e) => {}
            Err(e) => return Err(e),
        }
    }
    let (remote, owner) = match target {
        Some(t) => t,
        None => {
            let (remote, owner) = fork(repo, gh, &upstream)?;
            push_code(repo, &remote, &head, branch)?;
            (remote, Some(owner))
        }
    };
    let (title, body) = title_body(&m.description, o);
    let base = o.base.clone().unwrap_or_else(|| repo.main.clone());
    let head_arg = match &owner {
        Some(owner) => format!("{owner}:{branch}"),
        None => branch.to_string(),
    };
    let repo_arg = upstream.arg();
    let mut args = vec!["pr", "create", "--repo", &repo_arg, "--head", &head_arg, "--base", &base];
    args.extend(["--title", &title, "--body", &body]);
    if o.draft {
        args.push("--draft");
    }
    let out = gh.run(&repo.root, &args)?;
    let url = out.lines().rev().map(str::trim).find(|l| l.starts_with("http")).unwrap_or_default().to_string();
    let (_, number) = gh::parse_pr_url(&url)
        .ok_or_else(|| Error::new(GENERAL, "gh_output", format!("gh pr create printed no PR URL: {}", out.trim())))?;
    let v = gh.api(&repo.root, &upstream.host, &format!("repos/{}/pulls/{number}", upstream.repo))?;
    let mut pr = pr_ref(&v, &upstream.host, &upstream.repo);
    pr.url = if pr.url.is_empty() { url } else { pr.url };
    pr.number = number;
    pr.head_branch = Some(branch.to_string());
    pr.remote = Some(remote);
    record(repo, branch, &pr, "pr open").map_err(|e| {
        let msg = format!("opened {} but could not record it: {}", pr.url, e.message);
        Error::new(e.code(), &e.slug, msg).data(serde_json::json!({ "pr": pr }))
    })?;
    Ok(pr)
}

pub(crate) fn reply(repo: &Repo, gh: &Gh, branch: &str, to: Option<u64>, body: &str) -> Result<String> {
    if body.trim().is_empty() {
        return Err(Error::new(USAGE, "empty_comment", "the reply is empty"));
    }
    let pr = repo.pr_of(branch)?.ok_or_else(|| no_pr(branch))?;
    let d = repo.pr_discussion(branch)?.unwrap_or_default();
    let (base, n) = (format!("repos/{}", pr.repo), pr.number);
    let created = match to {
        None => gh.api_post(&repo.root, &pr.host, &format!("{base}/issues/{n}/comments"), &[("body", body)])?,
        Some(id) => match (d.line_comments.iter().find(|c| c.id == id), d.comments.iter().find(|c| c.id == id)) {
            (Some(c), _) => {
                let root = c.thread(&d.line_comments);
                let path = format!("{base}/pulls/{n}/comments/{root}/replies");
                gh.api_post(&repo.root, &pr.host, &path, &[("body", body)])?
            }
            // conversation comments have no threads: quote the one answered
            (None, Some(c)) => {
                let quote: String = c.body.trim().lines().take(3).map(|l| format!("> {l}\n")).collect();
                let text = format!("{quote}\n@{} {}", c.author, body.trim());
                gh.api_post(&repo.root, &pr.host, &format!("{base}/issues/{n}/comments"), &[("body", &text)])?
            }
            (None, None) => {
                return Err(Error::new(USAGE, "unknown_comment", format!("no comment {id} in the PR of {branch}"))
                    .next(format!("spruce pr sync {branch}"))
                    .next(format!("spruce pr show {branch}")));
            }
        },
    };
    let url = created["html_url"].as_str().unwrap_or_default().to_string();
    sync::sync(repo, gh, branch)?;
    Ok(url)
}

/// `N`, `#N` or a PR URL: the repository (default: the task remote's) and the number.
fn parse_pr_arg(repo: &Repo, gh: &Gh, pr: &str) -> Result<(GhRepo, u64)> {
    if let Some(found) = gh::parse_pr_url(pr) {
        return Ok(found);
    }
    let n = pr
        .trim_start_matches('#')
        .parse::<u64>()
        .map_err(|_| Error::new(USAGE, "bad_pr", format!("not a PR number or URL: '{pr}'")))?;
    Ok((gh::repo_of_remote(repo, gh, &repo.remote)?, n))
}

pub(crate) fn attach(repo: &Repo, gh: &Gh, commit: &str, pr: &str) -> Result<PrTask> {
    repo.fetch_soft()?;
    let sha = repo
        .git
        .rev(&format!("{commit}^{{commit}}"))
        .ok_or_else(|| Error::not_found("commit", format!("no commit {commit}")))?;
    let (r, number) = parse_pr_arg(repo, gh, pr)?;
    let v = gh.api(&repo.root, &r.host, &format!("repos/{}/pulls/{number}", r.repo))?;
    let pref = pr_ref(&v, &r.host, &r.repo);
    let landed = meta::list(&repo.git)?.into_iter().map(|(m, _)| m).find(|m| m.merged_as.as_deref() == Some(&sha));
    let name = match landed {
        Some(m) => m.name,
        None => new_merged_task(repo, &sha, number)?,
    };
    record(repo, &name, &pref, "pr attach")?;
    sync::sync(repo, gh, &name)?;
    Ok(PrTask { branch: name, head: sha, pr: pref })
}

/// An empty task with status merged for a commit landed outside spruce: named `pr-<n>` (or with a suffix).
fn new_merged_task(repo: &Repo, sha: &str, number: u64) -> Result<String> {
    let main = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main yet"))?;
    if !repo.git.is_ancestor(sha, &main) {
        return Err(Error::new(USAGE, "not_on_main", format!("{} is not on {}", short(sha), repo.main)));
    }
    let mut name = format!("pr-{number}");
    if crate::ops::branch::taken(repo, &name) {
        name = format!("{name}-{}", rand_hex(4));
    }
    let message = repo.git.run(&["log", "-1", "--format=%B", sha])?;
    let committer = repo.git.run(&["log", "-1", "--format=%cn <%ce>", sha])?;
    let base = repo.git.rev(&format!("{sha}^")).unwrap_or_else(|| sha.to_string());
    let m = BranchMeta {
        format: meta::FORMAT,
        name: name.clone(),
        author: repo.user(),
        created: now(),
        base,
        status: Status::Merged,
        head: sha.to_string(),
        merged_as: Some(sha.to_string()),
        merged_by: Some(committer.trim().to_string()),
        description: message.trim().to_string(),
        ..Default::default()
    };
    let c = meta::write(&repo.git, &m, &[sha.to_string()], "pr attach")?;
    repo.push(&[RefUpdate { src: Some(c), dst: meta_ref(&name), expect: None }])?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_body_from_the_description() {
        let o = OpenPr::default();
        assert_eq!(title_body("Fix it\n\nBecause.", &o), ("Fix it".into(), format!("Because.\n\n{MADE_WITH}")));
        assert_eq!(title_body("Fix it", &o), ("Fix it".into(), MADE_WITH.into()));
        let o = OpenPr { title: Some("T".into()), body: Some(format!("B\n\n{MADE_WITH}\n")), ..OpenPr::default() };
        assert_eq!(title_body("ignored", &o), ("T".into(), format!("B\n\n{MADE_WITH}")));
    }
}
