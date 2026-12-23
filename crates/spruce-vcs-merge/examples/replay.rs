//! Replay the merges of a repository's history through the structural merge: for every merge commit whose two
//! parents conflict in a source file of a known language (plain `git merge-tree`), merge that file and count how
//! often the conflict is resolved, whether the result parses, and whether it equals what was committed.
//!
//! `cargo run --release -p spruce-vcs-merge --example replay -- <repo> [max-merges]`
//!
//! `... -- <repo> spruce` replays a spruce repository's own merges instead: every squash merge on HEAD (its parent
//! and the task's head, from the `Spruce-Head` trailer) and every merge inside the tasks (`spruce pull`).
//!
//! `--lang NAME` (may repeat) looks only at files of these languages; a `.h` file is of the one, C or C++, that the merge
//! reads it as. `--at REV` starts at that commit instead of HEAD. `--dump DIR` writes every conflicted file as a case:
//! `DIR/<merge>-<n>/{base,ours,theirs,committed,result}.<ext>` with a `case.json` that says where it is from.
//! At the end a table per language compares the line merge and the merge by declarations on exactly the same files.
//!
//! `... -- --recorded tests/fixtures/langs1/manifest.json` (or that of `langs2`) scores recorded cases instead, with no
//! repository.

#[path = "../tests/support/replay_report.rs"]
mod replay_report;

use replay_report::{Case, Totals, score, selected, table};
use spruce_vcs_merge::{How, Lang, Mode, line_merge, marked_lines as marked, merge};
use std::process::Command;

fn git(repo: &str, args: &[&str]) -> Option<(i32, Vec<u8>)> {
    let o = Command::new("git").arg("-C").arg(repo).args(args).output().ok()?;
    Some((o.status.code().unwrap_or(-1), o.stdout))
}

fn show(repo: &str, rev: &str, path: &str) -> Option<Vec<u8>> {
    match git(repo, &["show", &format!("{rev}:{path}")]) {
        Some((0, b)) => Some(b),
        _ => None,
    }
}

/// "merge ours theirs" lines: the squash merges on HEAD and the merges inside the tasks (`spruce pull`), found from
/// the task heads the squash merges name (`refs/spruce/branches/*` hold the tasks' metadata, not their code).
fn spruce_merges(repo: &str) -> String {
    let mut out = String::new();
    let mut heads = vec![];
    let fmt = "--format=%H %P %(trailers:key=Spruce-Head,valueonly,separator=)";
    if let Some((0, log)) = git(repo, &["log", "--first-parent", fmt, "HEAD"]) {
        for l in String::from_utf8_lossy(&log).lines() {
            if let [m, parent, head] = l.split_whitespace().collect::<Vec<_>>()[..] {
                out.push_str(&format!("{m} {parent} {head}\n"));
                heads.push(head.to_string());
            }
        }
    }
    let mut args = vec!["rev-list", "--merges", "--parents"];
    args.extend(heads.iter().map(String::as_str));
    args.extend(["--not", "HEAD"]);
    if !heads.is_empty()
        && let Some((0, revs)) = git(repo, &args)
    {
        out.push_str(&String::from_utf8_lossy(&revs));
    }
    out
}

fn squash(b: &[u8]) -> String {
    String::from_utf8_lossy(b).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The cases of a manifest, scored: the same table as a replay's.
fn recorded(manifest: &str) {
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).expect("the manifest")).unwrap();
    let root = std::path::Path::new(manifest).parent().unwrap();
    let mut totals: std::collections::BTreeMap<&str, Totals> = Default::default();
    for c in json["cases"].as_array().expect("cases") {
        let (dir, path) = (root.join(c["dir"].as_str().unwrap()), c["path"].as_str().unwrap());
        let ext = path.rsplit('.').next().unwrap();
        let read = |n: &str| std::fs::read(dir.join(format!("{n}.{ext}"))).unwrap();
        let (b, o, t, m) = (read("base"), read("ours"), read("theirs"), read("committed"));
        let s = score(&Case { path, base: &b, ours: &o, theirs: &t, committed: Some(&m) }).expect("a line conflict");
        let same = if s.same { "same" } else { "different" };
        println!("{} {}: {}", c["dir"].as_str().unwrap(), s.how.as_str(), s.note.as_deref().unwrap_or(same));
        totals.entry(s.lang).or_default().add(&s);
    }
    print!("{}", table(&totals));
}

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    let mut option = |name: &str| {
        let i = args.iter().position(|a| a == name)?;
        args.remove(i);
        (i < args.len()).then(|| args.remove(i))
    };
    if let Some(m) = option("--recorded") {
        return recorded(&m);
    }
    let dump = option("--dump");
    let at = option("--at").unwrap_or_else(|| "HEAD".into());
    let only: Vec<String> = std::iter::from_fn(|| option("--lang")).collect();
    let mut totals: std::collections::BTreeMap<&str, Totals> = Default::default();
    let repo = &args[1];
    let merges = if args.get(2).is_some_and(|a| a == "spruce") {
        spruce_merges(repo)
    } else {
        let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3000);
        let (_, out) = git(repo, &["rev-list", "--merges", "--parents", "-n", &max.to_string(), &at]).unwrap();
        String::from_utf8_lossy(&out).to_string()
    };
    let (mut n_merges, mut files, mut resolved, mut parses, mut same, mut same_ws) = (0, 0, 0, 0, 0, 0);
    // files left with conflicts only in some declarations; lines inside markers: the line merge vs the partial one
    let (mut partial, mut marked_plain, mut marked_partial) = (0, 0, 0);
    // over all conflicted source files: lines inside markers left by the line merge and by this merge
    let (mut all_plain, mut all_ours) = (0, 0);
    let mut per_lang: std::collections::BTreeMap<&str, (u32, u32)> = Default::default();
    // conflicted files of no known language, by extension
    let mut others: std::collections::BTreeMap<String, u32> = Default::default();
    for line in merges.lines() {
        let p: Vec<&str> = line.split_whitespace().collect();
        if p.len() != 3 {
            continue; // octopus
        }
        let (m, a, b) = (p[0], p[1], p[2]);
        n_merges += 1;
        // a merge driver set up in the repository (spruce's own) would hide the conflicts: git's line merge here
        let args = ["-c", "merge.spruce-code.driver=git merge-file %A %O %B", "merge-tree", "--write-tree"];
        let Some((code, out)) = git(repo, &[&args[..], &["--name-only", "--no-messages", a, b]].concat()) else {
            continue;
        };
        if code != 1 {
            continue;
        }
        let Some((0, base)) = git(repo, &["merge-base", a, b]) else { continue };
        let base = String::from_utf8_lossy(&base).trim().to_string();
        let text = String::from_utf8_lossy(&out).to_string();
        let mut paths: Vec<&str> = text.lines().skip(1).filter(|l| !l.is_empty()).collect();
        paths.dedup();
        for path in paths {
            // (a `.h` file can be two languages: which one, its text says)
            let candidates = Lang::candidates(path);
            if !only.is_empty() && !candidates.iter().any(|l| only.iter().any(|x| x == l.name())) {
                continue;
            }
            if candidates.is_empty() {
                println!("other {} {path}", &m[..10]);
                let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().into_owned());
                *others
                    .entry(ext.unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string()))
                    .or_default() += 1;
                continue;
            }
            let (Some(o), Some(t)) = (show(repo, a, path), show(repo, b, path)) else { continue };
            let bb = show(repo, &base, path).unwrap_or_default();
            let Some(lang) = selected(&only, path, [&bb, &o, &t]) else { continue };
            files += 1;
            let committed = show(repo, m, path);
            let case = Case { path, base: &bb, ours: &o, theirs: &t, committed: committed.as_deref() };
            if let Some(s) = score(&case) {
                totals.entry(s.lang).or_default().add(&s);
                if let Some(d) = &dump {
                    let dir = std::path::Path::new(d).join(format!("{}-{files}", &m[..10]));
                    let ext = path.rsplit('.').next().unwrap_or("txt");
                    std::fs::create_dir_all(&dir).unwrap();
                    let write = |n: &str, b: &[u8]| std::fs::write(dir.join(format!("{n}.{ext}")), b).unwrap();
                    write("base", &bb);
                    write("ours", &o);
                    write("theirs", &t);
                    write("result", &s.text);
                    if let Some(c) = &committed {
                        write("committed", c);
                    }
                    let about = serde_json::json!({
                        "repo": repo, "base": base, "ours": a, "theirs": b, "merge": m, "path": path,
                        "lang": s.lang, "how": s.how.as_str(), "note": s.note, "same": s.same,
                        "parse_failure": s.parse_failure,
                    });
                    std::fs::write(dir.join("case.json"), about.to_string()).unwrap();
                }
            }
            let e = per_lang.entry(lang.name()).or_default();
            e.0 += 1;
            let r = merge(path, &bb, &o, &t, Mode::Builtin);
            let plain = line_merge(&bb, &o, &t).map(|(m, _)| marked(&m)).unwrap_or(0);
            all_plain += plain;
            // a conflict leaves the file to the line merge, with its markers
            all_ours += match r.how {
                How::Partial => marked(&r.text),
                How::Conflict => plain,
                _ => 0,
            };
            if r.how == How::Partial {
                partial += 1;
                marked_partial += marked(&r.text);
                marked_plain += plain;
            }
            if r.how != How::Structural {
                println!("{} {} {path}: {}", r.how.as_str(), &m[..10], r.note.as_deref().unwrap_or(""));
                continue;
            }
            resolved += 1;
            e.1 += 1;
            // it parses (structural() checks no new errors; count the clean ones)
            let mut parser = tree_sitter::Parser::new();
            parser.set_language(&lang.grammar().unwrap()).unwrap();
            if parser.parse(&r.text, None).is_some_and(|t| !t.root_node().has_error()) {
                parses += 1;
            }
            if let Some(c) = show(repo, m, path) {
                if c == r.text {
                    same += 1;
                } else if squash(&c) == squash(&r.text) {
                    same_ws += 1;
                } else if let Ok(dir) = std::env::var("REPLAY_DUMP") {
                    let n = format!("{dir}/{}-{}", &m[..10], path.replace('/', "_"));
                    let _ = std::fs::write(format!("{n}.ours"), &r.text);
                    let _ = std::fs::write(format!("{n}.committed"), &c);
                }
            }
            println!("resolved {} {path}", &m[..10]);
        }
    }
    println!(
        "SUMMARY {repo}: merges {n_merges}, conflicted source files {files}, resolved {resolved}, \
         resolved+parse-clean {parses}, equal to the committed result {same} (+{same_ws} up to whitespace); by language {per_lang:?}; \
         partial {partial} (lines inside markers: {marked_plain} with the line merge, {marked_partial} partial); \
         all files: {all_plain} lines inside markers with the line merge, {all_ours} left; other files {others:?}"
    );
    print!("{}", table(&totals));
}
