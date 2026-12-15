//! `spruce log` and `spruce verify`.

use crate::error::{Error, GENERAL, Result};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{first_line, short};
use serde_json::json;

pub fn log(repo: &Repo, n: Option<usize>) -> Result<Out> {
    repo.fetch_soft()?;
    let ls = repo.log(Some(n.unwrap_or(20)))?;
    let mut human = String::new();
    for l in &ls {
        human.push_str(&format!(
            "{} {:<40} {}{}\n",
            short(&l.commit),
            first_line(&l.title),
            l.branch.as_deref().map(|b| format!("[{b}] ")).unwrap_or_default(),
            l.merged_by
        ));
    }
    if ls.is_empty() {
        human = format!("{} has no commits", repo.main);
    }
    Ok(Out::new(human, json!({ "main": repo.main, "commits": ls })))
}

pub fn verify(repo: &Repo) -> Result<Out> {
    repo.fetch_soft()?;
    let r = repo.verify()?;
    let mut human = String::new();
    for c in &r.checked {
        let l = &c.landing;
        let who = match (&c.role, &c.on_behalf_of) {
            (Some(role), Some(s)) => format!("{} ({role} for {s})", l.merged_by),
            (Some(role), None) => format!("{} ({role})", l.merged_by),
            (None, _) => l.merged_by.clone(),
        };
        let mark = if c.violations.is_empty() { "ok " } else { "!! " };
        human.push_str(&format!("{mark}{} {:<40} landed by {who}\n", short(&l.commit), first_line(&l.title)));
        for v in &c.violations {
            human.push_str(&format!("     {}: {}\n", v.kind, v.message));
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
    if !r.people {
        human.push_str("(no .spruce/people.toml on main: landers are not checked)\n");
    }
    let data = json!({ "ok": r.violations == 0, "violations": r.violations, "people": r.people,
                       "before_spruce": r.before_spruce, "landings": r.checked, "marks": r.marks });
    if r.violations > 0 {
        return Err(Error::new(GENERAL, "violations", format!("{} violation(s)\n{}", r.violations, human.trim_end()))
            .data(data));
    }
    let marks = if r.marks.is_empty() { String::new() } else { format!(", {} mark(s)", r.marks.len()) };
    Ok(Out::new(human + &format!("{} landing(s){marks}, no violations", r.checked.len()), data))
}
