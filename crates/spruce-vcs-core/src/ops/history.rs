//! `spruce log` and `spruce verify`.

use crate::error::{Error, GENERAL, Result};
use crate::landing::{Checked, Judged};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{first_line, short};
use serde::Serialize;
use serde_json::json;

pub fn log(repo: &Repo, n: Option<usize>) -> Result<Out> {
    repo.fetch_to_read()?;
    let ls = crate::landing::log_attributed(repo, Some(n.unwrap_or(20)))?;
    // the PR of each landing: its task's, or the task a PR was attached to for that commit
    let metas: Vec<_> = crate::meta::list(&repo.git).unwrap_or_default().into_iter().map(|(m, _)| m).collect();
    let pr_of = |l: &crate::landing::Landing| {
        metas
            .iter()
            .find(|m| m.merged_as.as_deref() == Some(l.commit.as_str()))
            .or_else(|| metas.iter().find(|m| Some(&m.name) == l.branch.as_ref()))
            .and_then(|m| m.pr.clone())
    };
    let mut human = String::new();
    let mut rows = vec![];
    for row in &ls {
        let l = &row.landing;
        let pr = pr_of(l);
        human.push_str(&format!(
            "{} {:<40} {}{}{}\n",
            short(&l.commit),
            first_line(&l.title),
            l.branch.as_deref().map(|b| format!("[{b}] ")).unwrap_or_default(),
            pr.as_ref().map(|p| format!("#{} ", p.number)).unwrap_or_default(),
            l.merged_by
        ));
        let mut v = serde_json::to_value(row)?;
        v["pr"] = json!(pr);
        rows.push(v);
    }
    if ls.is_empty() {
        human = format!("{} has no commits", repo.main);
    }
    Ok(Out::new(
        human,
        json!({ "main": repo.main, "commits": rows, "fetched_secs_ago": crate::fetched::secs_ago(repo, None) }),
    ))
}

/// A landing in the JSON of `spruce verify`.
#[derive(Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    checked: &'a Checked,
    #[serde(flatten)]
    judged: &'a Judged,
}

pub fn verify(repo: &Repo) -> Result<Out> {
    repo.fetch_soft()?;
    let found = crate::landing::verify_signed(repo)?;
    let (r, judged) = (&found.report, &found.judged);
    let mut human = String::new();
    for (c, j) in r.checked.iter().zip(judged) {
        let a = &j.by;
        let l = &c.landing;
        let who = match (&c.role, &c.on_behalf_of) {
            (Some(role), Some(s)) => format!("{} ({role} for {s})", l.merged_by),
            (Some(role), None) => format!("{} ({role})", l.merged_by),
            (None, _) => l.merged_by.clone(),
        };
        let who = match (&a.landed_via, &a.sponsor) {
            (Some(via), s) => format!("{who} [via {via}, sponsor {}]", s.as_deref().unwrap_or("none")),
            _ => who,
        };
        // (of a lander nobody lists there is nothing to say, unless GitHub signed)
        let s = &j.signature;
        let signed = match (s.participant.is_some(), s.signer.as_deref()) {
            (_, Some("github")) => format!(" [signature: {}, signed by GitHub]", s.status),
            (true, _) => format!(" [signature: {}]", s.status),
            (false, _) => String::new(),
        };
        let mark = match (c.violations.iter().all(|v| v.accepted), c.violations.is_empty()) {
            (true, true) => "ok ",
            (true, false) => "ok~ ",
            (false, _) => "!! ",
        };
        let pending = if c.record_pending { " (record not published yet)" } else { "" };
        human.push_str(&format!(
            "{mark}{} {:<40} landed by {who}{signed}{pending}\n",
            short(&l.commit),
            first_line(&l.title)
        ));
        // accepted ones after the rest, `~` instead of the kind's indentation
        for v in c.violations.iter().filter(|v| !v.accepted) {
            human.push_str(&format!("     {}: {}\n", v.kind, v.message));
        }
        for v in c.violations.iter().filter(|v| v.accepted) {
            human.push_str(&format!("   ~ {}: {}\n", v.kind, v.message));
        }
        if let Some(reason) = &c.accepted {
            let file = r.verify_file.as_deref().unwrap_or(crate::accept::PATH);
            human.push_str(&format!("   ~ accepted in {file}: {reason}\n"));
        }
        if let Some(p) = &j.policy_change {
            let counts = if p.trusted { "counts from here on" } else { "does not count" };
            human.push_str(&format!("     the change of {} {counts}\n", p.files.join(", ")));
        }
    }
    for m in &r.marks {
        let flag = if m.violations.is_empty() { "ok " } else { "!! " };
        human.push_str(&format!("{flag}mark {} at {}\n", m.name, short(&m.target)));
        for v in &m.violations {
            human.push_str(&format!("     {}: {}\n", v.kind, v.message));
        }
    }
    if r.before_spruce > 0 {
        human.push_str(&format!("({} older commit(s) from before spruce not checked)\n", r.before_spruce));
    }
    let local = repo.common_dir.join(crate::people::LOCAL);
    let count = |f: &dyn Fn(&Judged) -> bool| judged.iter().filter(|j| f(j)).count();
    if !r.people {
        human.push_str(&format!(
            "(no {} in force on main and no {}: landers are not checked)\n",
            crate::people::PATH,
            local.display()
        ));
    }
    let nobody = count(&|j| j.judged_by.is_none());
    if r.people && nobody > 0 {
        human.push_str(&format!(
            "({nobody} landing(s) while there was no {}: landers not checked)\n",
            crate::people::PATH
        ));
    }
    let by_local = count(&|j| j.judged_by.as_deref() == Some("local"));
    if by_local > 0 {
        let file = local.display();
        human.push_str(&format!(
            "({by_local} landing(s) judged by {file} as it is today: a local file has no history)\n"
        ));
    }
    let unsigned = count(&|j| j.signature.participant.is_some() && !j.signature.required);
    if unsigned > 0 {
        human.push_str(&format!(
            "({unsigned} landing(s) not_authenticated: the lander has no signing_key, so the identity is what the commit \
             says, not authenticated by a personal signature)\n"
        ));
    }
    for w in &r.warnings {
        if w.kind == "policy_not_trusted" {
            human.push_str(&format!("warning: {} ({})\n", w.message, w.kind));
            continue;
        }
        let file = r.verify_file.as_deref().unwrap_or(crate::accept::PATH);
        human.push_str(&format!("warning: {file}: {} ({})\n", w.message, w.kind));
    }
    let rows: Vec<_> = r.checked.iter().zip(judged).map(|(checked, judged)| Row { checked, judged }).collect();
    let data = json!({ "ok": r.violations == 0, "violations": r.violations, "people": r.people,
                       "before_spruce": r.before_spruce, "landings": rows, "marks": r.marks,
                       "accepted": r.accepted, "warnings": r.warnings,
                       "people_file": r.people_file, "verify_file": r.verify_file, "boundary": found.boundary });
    if r.violations > 0 {
        return Err(Error::new(GENERAL, "violations", format!("{} violation(s)\n{}", r.violations, human.trim_end()))
            .data(data));
    }
    let marks = if r.marks.is_empty() { String::new() } else { format!(", {} mark(s)", r.marks.len()) };
    let mut tail = vec![];
    if r.accepted > 0 {
        tail.push(format!("{} accepted", r.accepted));
    }
    if !r.warnings.is_empty() {
        tail.push(format!("{} warning(s)", r.warnings.len()));
    }
    let tail = if tail.is_empty() { String::new() } else { format!(" ({})", tail.join(", ")) };
    Ok(Out::new(human + &format!("{} landing(s){marks}, no violations{tail}", r.checked.len()), data))
}
