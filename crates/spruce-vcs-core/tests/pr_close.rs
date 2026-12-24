//! What a landing does with the task's pull request (`pr/close.rs`), through the library: a fake `gh` that remembers
//! (`fake_gh.py`), and a bare repository in the test's folder as the remote. No network.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;
#[path = "../../spruce-vcs/tests/common/hub.rs"]
#[allow(dead_code)]
mod hub;

use hub::{Hub, landed, reverted};
use serde_json::json;
use spruce_vcs_core::config::{Config, DEFAULT_CONFIG};
use spruce_vcs_core::meta::Status;
use spruce_vcs_core::ops::{branch, revert, setup};
use spruce_vcs_core::pr::{
    Completion, CompletionState as State, Discussion, Gh, PrCommit, PrRef, PrSynced, co_authors,
};
use spruce_vcs_core::{Identity, MergeOpts, Options, Repo, oplog};
use std::path::{Path, PathBuf};
use std::process::Command;

fn isolated() -> Vec<(String, String)> {
    let set = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ];
    let mut env: Vec<(String, String)> = set.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
    env.push(("PATH".into(), github::path_with_gh()));
    env
}

fn opts() -> Options {
    let me = Identity { name: "Maintainer".into(), email: "lead@example.com".into(), signing_key: None };
    Options { identity: Some(me), git_env: isolated(), ..Options::default() }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let who = [("NAME", "Contributor"), ("EMAIL", "c@example.com")];
    let mut c = Command::new("git");
    c.current_dir(dir).args(args).envs(isolated());
    for (k, v) in who {
        c.env(format!("GIT_AUTHOR_{k}"), v).env(format!("GIT_COMMITTER_{k}"), v);
    }
    let out = c.output().unwrap();
    assert!(out.status.success(), "git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const FORK: &str = "contrib/n";
const HERE: &str = "o/n";

struct Lab {
    _tmp: tempfile::TempDir,
    work: PathBuf,
    bare: PathBuf,
    hub: Hub,
}

impl Lab {
    fn new() -> Lab {
        let tmp = tempfile::tempdir().unwrap();
        let (work, bare) = (tmp.path().join("work"), tmp.path().join("remote.git"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("README.md"), "hi\n").unwrap();
        setup::init(work.clone(), None, Some(bare.clone()), DEFAULT_CONFIG, opts()).unwrap();
        github::make_private(&work);
        let hub = Hub::new(tmp.path());
        Lab { _tmp: tmp, work, bare, hub }
    }

    fn gh(&self) -> Gh {
        Gh { program: Hub::program(), env: vec![("FAKE_GH_DIR".into(), self.hub.dir.to_string_lossy().into())] }
    }

    /// As the next command would open it.
    fn repo(&self) -> Repo {
        Repo::open(&self.work, opts()).unwrap()
    }

    fn config(&self, text: &str) {
        let path = self.work.join(".git/spruce/config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// PR `n` from `branch` of `from` with a file `<n>.txt`, as the task `pr-<n>`, ready. Its head.
    fn adopt(&self, n: u64, from: &str, branch: &str) -> String {
        let sha = self.commit("origin/main", &format!("{n}.txt"), "hello\n");
        git(&self.work, &["push", "-q", "origin", &format!("{sha}:refs/pull/{n}/head")]);
        if from == HERE {
            git(&self.work, &["push", "-q", "origin", &format!("{sha}:refs/heads/{branch}")]);
        }
        self.hub.open_pr(n, from, branch, &sha);
        let repo = self.repo();
        repo.pr_adopt(&self.gh(), n, None, None).unwrap();
        repo.branch_ready(&format!("pr-{n}"), Some(&sha), None).unwrap();
        sha
    }

    /// A commit on top of `on` that no branch here has.
    fn commit(&self, on: &str, file: &str, text: &str) -> String {
        git(&self.work, &["switch", "-q", "--detach", on]);
        std::fs::write(self.work.join(file), text).unwrap();
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "-q", "-m", "change"]);
        let sha = git(&self.work, &["rev-parse", "HEAD"]);
        git(&self.work, &["switch", "-q", "--detach", "origin/main"]);
        sha
    }

    fn with_gh(&self) -> MergeOpts {
        MergeOpts { gh: Some(self.gh()), ..MergeOpts::default() }
    }

    /// Land task `name` as `spruce merge` does: its commit, and the warnings.
    fn land(&self, name: &str) -> (String, Vec<String>) {
        self.land_with(name, &self.with_gh())
    }

    fn land_with(&self, name: &str, o: &MergeOpts) -> (String, Vec<String>) {
        let repo = self.repo();
        let r = repo.branch_merge(name, o).unwrap();
        let squash = r.commit.unwrap();
        assert_eq!(self.main(), squash, "published");
        (squash, repo.take_journal_warnings())
    }

    /// A task of its own, without a pull request, ready to land.
    fn task(&self, name: &str) {
        let repo = self.repo();
        let sha = self.commit("origin/main", &format!("{name}.txt"), "x\n");
        git(&self.work, &["branch", name, &sha]);
        let a =
            spruce_vcs_core::Adopt { name: name.into(), description: name.into(), push: true, ..Default::default() };
        repo.branch_adopt(a).unwrap();
        repo.branch_ready(name, Some(&sha), None).unwrap();
    }

    /// `spruce pr sync TASK`: what it did for the landings, and the warnings.
    fn sync(&self, task: &str) -> (Vec<Completion>, Vec<String>) {
        let repo = self.repo();
        let s: PrSynced = repo.pr_sync(&self.gh(), task).unwrap();
        (s.pr_completion, repo.take_journal_warnings())
    }

    /// `spruce revert TASK`, finished: the name of the task that does it.
    fn prepare_revert(&self, task: &str) -> String {
        let repo = self.repo();
        let out = revert::revert(&repo, task.into(), None).unwrap();
        let name = out.data["branch"].as_str().unwrap().to_string();
        // whoever finishes it may describe it in other words
        branch::finish(&repo, Some("It broke the build".into())).unwrap();
        name
    }

    fn main(&self) -> String {
        git(&self.bare, &["rev-parse", "main"])
    }

    fn has_branch(&self, name: &str) -> bool {
        !git(&self.bare, &["for-each-ref", &format!("refs/heads/{name}")]).is_empty()
    }

    fn waiting(&self) -> usize {
        std::fs::read_dir(self.work.join(".git/spruce/pr-close")).map_or(0, |d| d.count())
    }
}

fn states(done: &[Completion]) -> Vec<State> {
    done.iter().map(|c| c.state).collect()
}

const DOWN: &str = "error connecting to api.github.com";

#[test]
fn a_landing_comments_once_and_closes() {
    for (from, source) in [(FORK, "greet"), (HERE, "greet")] {
        let lab = Lab::new();
        // others' comments fill more than one page, one of them quotes the mark that spruce will write
        let talk = |body: &str| json!({ "id": 1, "user": { "login": "rev" }, "body": body });
        lab.hub.set(|s| s["comments"]["o/n#7"] = json!([talk("a"), talk("b"), talk("c"), talk("d"), talk("e")]));
        let head = lab.adopt(7, from, source);
        let (squash, warnings) = lab.land("pr-7");
        assert_eq!(warnings, Vec::<String>::new(), "{from}");
        assert_eq!(lab.hub.comments(7)[5..], [landed(7, &squash)], "{from}");
        assert!(!lab.hub.is_open(7));
        assert_eq!(
            git(&lab.bare, &["rev-parse", "main^{tree}"]),
            git(&lab.work, &["rev-parse", &format!("{squash}^{{tree}}")])
        );
        // the source stays, the copy the task had is gone as after every landing
        assert_eq!((lab.has_branch("greet"), lab.has_branch("pr-7")), (from == HERE, false));
        if from == HERE {
            assert_eq!(git(&lab.bare, &["rev-parse", "greet"]), head);
        }
        let writes = lab.hub.writes();
        assert_eq!(writes.len(), 2, "{writes:?}");
        assert!(writes[0].starts_with("POST repos/o/n/issues/7/comments "), "{writes:?}");
        assert_eq!(writes[1], r#"PATCH repos/o/n/pulls/7 {"state": "closed"}"#);
        // again and again: nothing more, and the record has the comment without the mark
        for _ in 0..2 {
            let (done, warnings) = lab.sync("pr-7");
            assert_eq!((states(&done), warnings), (vec![State::Closed], vec![]));
            assert!(done[0].comment.as_deref().unwrap().contains("/o/n/pull/7#issuecomment-"));
        }
        lab.task("other");
        lab.land("other");
        assert_eq!(lab.hub.writes().len(), 2);
        let d = lab.repo().pr_discussion("pr-7").unwrap().unwrap();
        assert_eq!((d.state.as_str(), d.comments.len()), ("closed", 2), "(those of the fixture have one id)");
        assert!(d.comments.iter().any(|c| c.body.starts_with("Landed in `main`") && !c.body.contains("<!--")));
        assert!(!lab.has_branch("other"), "a task without a pull request goes as before");
    }
}

#[test]
fn a_pull_request_that_is_closed_or_merged_already_gets_nothing() {
    for state in [json!({ "state": "closed" }), json!({ "state": "closed", "merged": true })] {
        let lab = Lab::new();
        lab.adopt(7, FORK, "greet");
        lab.hub.set(|s| s["prs"]["o/n#7"].as_object_mut().unwrap().extend(state.as_object().unwrap().clone()));
        let (_, warnings) = lab.land("pr-7");
        assert_eq!((lab.hub.writes(), warnings, lab.waiting()), (vec![], vec![], 0), "{state}");
        assert_eq!(lab.sync("pr-7").0, vec![], "nothing waits");
    }
}

#[test]
fn what_is_not_what_was_landed_stays_as_it_is() {
    type Change = fn(&mut serde_json::Value);
    let cases: [(&str, Change); 5] = [
        ("its head is ffffffffff now", |pr| pr["head"]["sha"] = json!("f".repeat(40))),
        ("it is for next, the task landed in main", |pr| pr["base"]["ref"] = json!("next")),
        ("GitHub answered with o/other#7 for o/n#7", |pr| pr["base"]["repo"]["full_name"] = json!("o/other")),
        ("GitHub answered with o/n#8 for o/n#7", |pr| pr["number"] = json!(8)),
        ("it comes from evil/n:greet now, not from contrib/n:greet", |pr| {
            pr["head"]["repo"]["full_name"] = json!("evil/n")
        }),
    ];
    for (why, change) in cases {
        let lab = Lab::new();
        lab.adopt(7, FORK, "greet");
        // changed between the landing's last sync and its end: GitHub does not answer in between
        lab.hub.fault("* repos/o/n/pulls/7", "before", 9, DOWN);
        let (_, warnings) = lab.land("pr-7");
        assert!(warnings.len() == 1 && warnings[0].ends_with("try again: spruce pr sync pr-7"), "{warnings:?}");
        lab.hub.heal();
        lab.hub.set(|s| change(&mut s["prs"]["o/n#7"]));
        // the next landing says so once
        for (task, times) in [("one", 1), ("two", 0)] {
            lab.task(task);
            let (_, warnings) = lab.land(task);
            assert_eq!(warnings.iter().filter(|w| w.contains(why)).count(), times, "{why}: {warnings:?}");
        }
        // and who asks for it is told again
        let (done, warnings) = lab.sync("pr-7");
        assert_eq!(states(&done), [State::Left], "{why}");
        assert!(done[0].why.as_deref().unwrap().contains(why) && warnings.len() == 1, "{done:?}");
        assert_eq!(lab.hub.writes(), Vec::<String>::new(), "{why}");
        assert!(lab.hub.is_open(7));
    }
}

#[test]
fn a_landing_in_another_repository_closes_nothing() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    lab.hub.set(|s| s["default"] = json!("lead/n"));
    let (_, warnings) = lab.land("pr-7");
    assert!(warnings.iter().any(|w| w.contains("it landed in lead/n, the pull request is in o/n")), "{warnings:?}");
    assert_eq!(lab.hub.writes(), Vec::<String>::new());
}

/// A person lands the contributor's commit with one of their own on top: all of the PR is in main.
#[test]
fn work_on_top_of_the_pull_request_still_completes_it() {
    let lab = Lab::new();
    let head = lab.adopt(7, FORK, "greet");
    let more = lab.commit(&head, "more.txt", "more\n");
    git(&lab.work, &["push", "-q", "origin", &format!("{more}:refs/heads/pr-7")]);
    let repo = lab.repo();
    repo.fetch().unwrap();
    git(&lab.work, &["branch", "-f", "pr-7", &more]);
    repo.branch_ready("pr-7", Some(&more), None).unwrap();
    let (squash, _) = lab.land("pr-7");
    assert_eq!((lab.hub.comments(7), lab.hub.is_open(7)), (vec![landed(7, &squash)], false));
}

/// GitHub fails at each step, or does it and the answer is lost: main is out, a warning names the command, and what comes
/// next (another landing, or the command) leaves one comment.
#[test]
fn every_failure_is_made_up_for_with_one_comment() {
    let steps = [
        ("GRAPHQL viewer", "before", 0),
        ("GET repos/o/n/issues/7/comments*", "before", 0),
        ("POST repos/o/n/issues/7/comments", "before", 0),
        ("POST repos/o/n/issues/7/comments", "after", 1),
        ("PATCH repos/o/n/pulls/7", "before", 1),
        ("PATCH repos/o/n/pulls/7", "after", 1),
    ];
    std::thread::scope(|s| {
        for (at, (on, when, there)) in steps.into_iter().enumerate() {
            s.spawn(move || {
                let lab = Lab::new();
                lab.adopt(7, FORK, "greet");
                lab.hub.fault(on, when, 9, DOWN);
                let (squash, warnings) = lab.land("pr-7");
                assert_eq!(warnings.len(), 1, "{on}: {warnings:?}");
                let said = format!("pr-7 is on main as {}, its pull request o/n#7 is not completed", &squash[..10]);
                assert!(warnings[0].starts_with(&said), "{on}: {warnings:?}");
                assert!(warnings[0].ends_with("; try again: spruce pr sync pr-7"), "{on}: {warnings:?}");
                assert_eq!(lab.hub.comments(7).len(), there, "{on} {when}");
                // still down: it goes on waiting. What GitHub has done is found out, though its answers got lost
                lab.task("other");
                assert_eq!(lab.land("other").1.len(), usize::from(when == "before"), "{on} {when}");
                lab.hub.heal();
                if at % 2 == 0 {
                    lab.task("third");
                    assert_eq!(lab.land("third").1, Vec::<String>::new());
                } else {
                    let (done, warnings) = lab.sync("pr-7");
                    assert_eq!((states(&done), warnings), (vec![State::Closed], vec![]), "{on} {when}");
                }
                assert_eq!((lab.hub.comments(7), lab.hub.is_open(7)), (vec![landed(7, &squash)], false), "{on}");
                lab.sync("pr-7");
                assert_eq!(lab.hub.comments(7).len(), 1, "{on} {when}");
            });
        }
    });
}

/// Another person can write the line spruce looks for: it is neither taken for spruce's comment nor changed.
#[test]
fn the_mark_of_somebody_else_is_none() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    lab.hub.fault("GRAPHQL viewer", "before", 1, DOWN);
    let (squash, _) = lab.land("pr-7");
    let fake = landed(7, &squash).replace("Landed", "Not landed");
    let quote = landed(7, &squash).lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    let by = |login: &str, id: u64, body: &str| json!({ "id": id, "user": { "login": login }, "body": body });
    lab.hub.set(|s| s["comments"]["o/n#7"] = json!([by("contrib", 1, &fake), by("lead", 2, &quote)]));
    lab.sync("pr-7");
    assert_eq!(lab.hub.comments(7), [fake.clone(), quote.clone(), landed(7, &squash)]);
    let revert = lab.prepare_revert("pr-7");
    let (r, _) = lab.land(&revert);
    assert_eq!(lab.hub.comments(7), [fake, quote, reverted(7, &squash, &r)]);
}

#[test]
fn a_push_that_was_refused_closes_nothing_ever() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    let hook = lab.bare.join("hooks/pre-receive");
    std::fs::write(&hook, "#!/bin/sh\necho no >&2\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    // (the last sync cannot be recorded either: the landing does without)
    lab.repo().branch_merge("pr-7", &lab.with_gh()).unwrap_err();
    std::fs::remove_file(&hook).unwrap();
    lab.task("other");
    assert_eq!(lab.land("other").1, Vec::<String>::new());
    assert_eq!(lab.sync("pr-7").0, vec![]);
    assert_eq!((lab.hub.writes(), lab.hub.is_open(7)), (vec![], true));
    // the landing that does get there is another commit, and the only one that is told
    let (squash, _) = lab.land("pr-7");
    assert_eq!(lab.hub.comments(7), [landed(7, &squash)]);
}

/// Nothing goes to GitHub from what is no landing by spruce on the remote's main, then or later.
#[test]
fn who_lands_without_gh_keeps_the_pull_request() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    let repo = lab.repo();
    repo.branch_merge("pr-7", &MergeOpts { dry_run: true, ..lab.with_gh() }).unwrap();
    repo.pr_trailers("pr-7").unwrap();
    // recorded, as CM's train does, and landed through the library without gh
    let head = git(&lab.bare, &["rev-parse", "pr-7"]);
    git(&lab.work, &["push", "-q", "origin", &format!("{head}:main")]);
    repo.branch_merged("pr-7", &head, Some("CM <cm@localhost>".into())).unwrap();
    lab.adopt(8, HERE, "own");
    lab.land_with("pr-8", &MergeOpts::default());
    for task in ["pr-7", "pr-8"] {
        assert_eq!(lab.sync(task), (vec![], vec![]));
    }
    lab.task("other");
    lab.land("other");
    assert_eq!((lab.hub.writes(), lab.waiting()), (vec![], 0));
    assert!(lab.hub.is_open(7) && lab.hub.is_open(8) && lab.has_branch("own"));
    // what CM does then is all there is: its own comment and its own close
    repo.pr_reply(&lab.gh(), "pr-7", None, "Merged in 1.0, thanks @contrib.").unwrap();
    lab.gh().api_patch(&lab.work, "github.com", "repos/o/n/pulls/7", "state", "closed").unwrap();
    lab.sync("pr-7");
    assert_eq!((lab.hub.comments(7), lab.hub.writes().len()), (vec!["Merged in 1.0, thanks @contrib.".into()], 2));
}

#[test]
fn a_local_main_and_offline_ask_nobody() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    // a landing that asks nobody waits for the next one that does
    let (squash, warnings) = lab.land_with("pr-7", &MergeOpts { offline: true, ..lab.with_gh() });
    assert!(warnings.len() == 1 && warnings[0].contains("GitHub was not asked (--offline)"), "{warnings:?}");
    assert_eq!(lab.hub.writes(), Vec::<String>::new());
    assert_eq!(states(&lab.sync("pr-7").0), [State::Closed]);
    assert_eq!(lab.hub.comments(7), [landed(7, &squash)]);
    // main of this clone is its own
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    git(&lab.work, &["branch", "main", "origin/main"]);
    lab.config("main = \"local\"\n");
    for local_only in [true, false] {
        let repo = lab.repo();
        assert!(repo.is_local_main());
        let task = if local_only { "pr-7" } else { "pr-8" };
        if !local_only {
            lab.adopt(8, FORK, "other");
        }
        repo.branch_merge(task, &MergeOpts { local_only, ..lab.with_gh() }).unwrap();
        assert_eq!(lab.sync(task).0, vec![]);
    }
    assert_eq!((lab.hub.writes(), lab.waiting()), (vec![], 0));
}

// ---------- reverts ----------

#[test]
fn a_revert_before_the_completion_leaves_the_pull_request_open() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    lab.hub.fault("*", "before", 99, DOWN);
    lab.land("pr-7");
    let revert = lab.prepare_revert("pr-7");
    assert_eq!(lab.repo().branch("pr-7").unwrap().reverted, vec![], "prepared is not published");
    lab.hub.heal();
    let (r, warnings) = lab.land(&revert);
    assert_eq!(warnings, Vec::<String>::new());
    let m = lab.repo().branch("pr-7").unwrap();
    assert_eq!((m.status, m.reverted.len(), &m.reverted[0].reverted_by), (Status::Merged, 1, &r));
    lab.sync("pr-7");
    assert_eq!((lab.hub.writes(), lab.hub.is_open(7), lab.waiting()), (vec![], true, 0));
    // main's history is as the policy wants it
    assert_eq!(spruce_vcs_core::landing::verify(&lab.repo()).unwrap().violations, 0);
}

/// While the revert is only prepared the landing is still one, and is completed; its landing corrects the comment. The PR
/// stays closed.
#[test]
fn a_revert_after_the_closing_corrects_the_comment() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    lab.hub.fault("*", "before", 99, DOWN);
    let (squash, _) = lab.land("pr-7");
    let revert = lab.prepare_revert("pr-7");
    lab.hub.heal();
    assert_eq!(states(&lab.sync("pr-7").0), [State::Closed]);
    let person = json!({ "id": 5, "user": { "login": "lead" }, "body": "Thanks!" });
    lab.hub.set(|s| s["comments"]["o/n#7"].as_array_mut().unwrap().push(person));
    // turned off since: what was said is corrected all the same
    lab.config("[pr]\nclose_after_merge = false\n");
    lab.hub.fault("PATCH */issues/comments/*", "before", 1, DOWN);
    let (r, warnings) = lab.land(&revert);
    assert!(warnings.len() == 1 && warnings[0].contains("the comment does not say so yet"), "{warnings:?}");
    // another process, another landing
    lab.task("other");
    assert_eq!(lab.land("other").1, Vec::<String>::new());
    assert_eq!(lab.hub.comments(7), [reverted(7, &squash, &r), "Thanks!".into()]);
    let changes = lab.hub.writes().iter().filter(|w| w.starts_with("PATCH repos/o/n/issues/comments/")).count();
    assert_eq!((changes, lab.hub.is_open(7), lab.waiting()), (2, false, 0));
    lab.sync("pr-7");
    assert_eq!(lab.hub.comments(7).len(), 2);
}

/// The comment is there and nobody knows it: the answer got lost, or only the closing failed.
#[test]
fn a_revert_finds_a_comment_whose_answer_got_lost() {
    for (on, when) in [("POST */issues/7/comments", "after"), ("PATCH */pulls/7", "before")] {
        for lost_again in [false, true] {
            let lab = Lab::new();
            lab.adopt(7, FORK, "greet");
            lab.hub.fault(on, when, 1, DOWN);
            let (squash, _) = lab.land("pr-7");
            let revert = lab.prepare_revert("pr-7");
            if lost_again {
                lab.hub.fault("PATCH */issues/comments/*", "after", 1, DOWN);
            }
            let (r, _) = lab.land(&revert);
            lab.sync("pr-7");
            assert_eq!(lab.hub.comments(7), [reverted(7, &squash, &r)], "{on}");
            assert!(lab.hub.is_open(7), "{on}: not closed for a landing that is taken back");
            let changes = lab.hub.writes().iter().filter(|w| w.contains("/issues/comments/")).count();
            assert_eq!((changes, lab.waiting()), (1, 0), "{on}");
        }
    }
}

#[test]
fn an_edited_or_deleted_comment_is_not_touched() {
    for edited in [true, false] {
        let lab = Lab::new();
        lab.adopt(7, FORK, "greet");
        lab.land("pr-7");
        lab.hub.set(|s| match edited {
            true => s["comments"]["o/n#7"][0]["body"] = json!("My own words"),
            false => s["comments"]["o/n#7"] = json!([]),
        });
        let before = lab.hub.writes().len();
        let revert = lab.prepare_revert("pr-7");
        assert_eq!(lab.land(&revert).1, Vec::<String>::new());
        assert_eq!((lab.hub.writes().len(), lab.waiting()), (before, 0), "{edited}");
    }
}

/// gh is logged in as somebody else, who could change the comment: it is not theirs.
#[test]
fn only_its_author_corrects_a_comment() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    let (squash, _) = lab.land("pr-7");
    let revert = lab.prepare_revert("pr-7");
    lab.hub.set(|s| s["viewer"] = json!("other"));
    let (r, warnings) = lab.land(&revert);
    assert!(warnings.iter().any(|w| w.contains("@lead wrote it, and gh is logged in as @other")), "{warnings:?}");
    assert_eq!(lab.hub.comments(7), [landed(7, &squash)]);
    lab.hub.set(|s| s["viewer"] = json!("lead"));
    lab.sync("pr-7");
    assert_eq!(lab.hub.comments(7), [reverted(7, &squash, &r)]);
}

/// `spruce op undo` lands the reverse and opens the task again; what lands then is another commit with its own comment.
#[test]
fn an_undone_landing_and_the_next_one() {
    for down in [true, false] {
        let lab = Lab::new();
        lab.adopt(7, HERE, "greet");
        if down {
            lab.hub.fault("*", "before", 99, DOWN);
        }
        let (first, _) = lab.land("pr-7");
        lab.hub.heal();
        let repo = lab.repo();
        oplog::undo_with(&repo, None, false, Some(&lab.gh())).unwrap();
        assert_eq!(repo.take_journal_warnings(), Vec::<String>::new());
        let r = lab.main();
        let m = lab.repo().branch("pr-7").unwrap();
        assert_eq!((m.status, m.merged_as, m.reverted.len()), (Status::Open, None, 1), "said once");
        assert_eq!((&m.reverted[0].merged_as, &m.reverted[0].reverted_by), (&first, &r));
        let corrected = if down { vec![] } else { vec![reverted(7, &first, &r)] };
        assert_eq!((lab.hub.comments(7), lab.hub.is_open(7), lab.waiting()), (corrected.clone(), down, 0));
        // GitHub opens nothing again by spruce; a person does
        lab.hub.set(|s| s["prs"]["o/n#7"]["state"] = json!("open"));
        lab.sync("pr-7");
        assert!(lab.hub.is_open(7));
        let head = git(&lab.bare, &["rev-parse", "pr-7"]);
        lab.repo().branch_ready("pr-7", Some(&head), None).unwrap();
        let (second, _) = lab.land("pr-7");
        assert_ne!(first, second);
        assert_eq!(lab.hub.comments(7), [corrected, vec![landed(7, &second)]].concat());
        assert!(!lab.hub.is_open(7));
        assert_eq!(spruce_vcs_core::landing::verify(&lab.repo()).unwrap().violations, 0);
    }
}

/// The revert is landed and recorded by another program: spruce's own landing is taken back all the same, and it is spruce
/// that corrects its comment, when it next asks GitHub.
#[test]
fn a_revert_that_another_program_lands() {
    for down in [true, false] {
        let lab = Lab::new();
        lab.adopt(7, FORK, "greet");
        if down {
            lab.hub.fault("*", "before", 99, DOWN);
        }
        let (squash, _) = lab.land("pr-7");
        lab.hub.heal();
        let revert = lab.prepare_revert("pr-7");
        let r = git(&lab.work, &["rev-parse", &revert]);
        git(&lab.work, &["push", "-q", "origin", &format!("{r}:main")]);
        let writes = lab.hub.writes().len();
        lab.repo().branch_merged(&revert, &r, None).unwrap();
        assert_eq!(lab.hub.writes().len(), writes, "recording asks nobody");
        let m = lab.repo().branch("pr-7").unwrap();
        assert_eq!((m.status, &m.reverted[0].reverted_by, m.reverted.len()), (Status::Merged, &r, 1));
        lab.task("other");
        lab.land("other");
        let want = if down { vec![] } else { vec![reverted(7, &squash, &r)] };
        assert_eq!((lab.hub.comments(7), lab.hub.is_open(7)), (want, down));
    }
}

/// The landing of a revert can be undone as before, also after the record of the task it had reverted has moved.
#[test]
fn a_revert_can_be_undone() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    lab.land("pr-7");
    let revert = lab.prepare_revert("pr-7");
    lab.land(&revert);
    let n = oplog::list(&lab.repo(), None).unwrap()[0].seq;
    lab.sync("pr-7");
    oplog::undo_with(&lab.repo(), Some(n), false, Some(&lab.gh())).unwrap();
    let back = git(&lab.bare, &["ls-tree", "--name-only", "main"]);
    assert!(back.lines().any(|l| l == "7.txt"), "{back}");
    let comments = lab.hub.comments(7);
    lab.sync("pr-7");
    assert_eq!((lab.hub.comments(7), comments.len()), (comments, 1));
    assert_eq!(spruce_vcs_core::landing::verify(&lab.repo()).unwrap().violations, 0);
}

// ---------- settings ----------

#[test]
fn the_settings_and_their_defaults() {
    let default = Config::default().pr;
    assert_eq!((default.close_after_merge, default.delete_branch_after_merge), (true, false));
    for text in [DEFAULT_CONFIG, "", "[pr]\n"] {
        let c: Config = toml::from_str(text).unwrap();
        assert_eq!((c.pr.close_after_merge, c.pr.delete_branch_after_merge), (true, false), "{text}");
    }
    assert!(DEFAULT_CONFIG.contains("\n[pr]\nclose_after_merge = true "));
}

#[test]
fn turned_off_nothing_is_closed_also_not_what_waited() {
    let lab = Lab::new();
    lab.adopt(7, FORK, "greet");
    lab.adopt(8, FORK, "other");
    lab.hub.fault("GRAPHQL viewer", "before", 1, DOWN);
    let (squash, _) = lab.land("pr-7");
    lab.config("[pr]\nclose_after_merge = false\ndelete_branch_after_merge = true\n");
    assert_eq!(lab.land("pr-8").1, Vec::<String>::new());
    assert_eq!(states(&lab.sync("pr-7").0), [State::Off]);
    assert_eq!((lab.sync("pr-8").0, lab.hub.writes()), (vec![], vec![]));
    // on again: the one that waited goes on, the one that landed while it was off never does
    lab.config("");
    lab.task("third");
    lab.land("third");
    assert_eq!((lab.hub.comments(7), lab.hub.is_open(7)), (vec![landed(7, &squash)], false));
    assert_eq!((lab.hub.comments(8), lab.hub.is_open(8)), (vec![], true));
}

const DELETE: &str = "[pr]\ndelete_branch_after_merge = true\n";

#[test]
fn the_source_branch_is_deleted_only_when_it_is_what_landed() {
    // (from, what is at `greet` here before the landing, whether it stays)
    let lab = Lab::new();
    lab.config(DELETE);
    lab.adopt(7, HERE, "greet");
    lab.land("pr-7");
    assert!(!lab.hub.is_open(7) && !lab.has_branch("greet"), "after the closing");
    let done = lab.sync("pr-7").0;
    assert_eq!((states(&done), done[0].branch_deleted), (vec![State::Closed], true));
    // a fork's, with a branch of the same name and the same commit here
    let sha = lab.adopt(8, FORK, "fix");
    git(&lab.work, &["push", "-q", "origin", &format!("{sha}:refs/heads/fix")]);
    lab.land("pr-8");
    assert!(!lab.hub.is_open(8) && lab.has_branch("fix"));
    // one that has moved on, which GitHub does not say yet
    let sha = lab.adopt(9, HERE, "moved");
    let more = lab.commit(&sha, "more.txt", "more\n");
    git(&lab.work, &["push", "-q", "origin", &format!("{more}:refs/heads/moved")]);
    lab.land("pr-9");
    assert!(!lab.hub.is_open(9));
    assert_eq!(git(&lab.bare, &["rev-parse", "moved"]), more);
    // the branch of an open task
    let sha = lab.adopt(10, HERE, "open");
    git(&lab.work, &["branch", "open", &sha]);
    let a = spruce_vcs_core::Adopt { name: "open".into(), description: "x".into(), push: true, ..Default::default() };
    lab.repo().branch_adopt(a).unwrap();
    lab.land("pr-10");
    assert!(!lab.hub.is_open(10) && lab.has_branch("open"));
}

#[test]
fn a_branch_that_could_not_be_deleted_is_tried_again_without_a_word() {
    let lab = Lab::new();
    lab.config(DELETE);
    lab.adopt(7, HERE, "greet");
    // the server takes everything but the deletion
    let hook = lab.bare.join("hooks/update");
    std::fs::write(&hook, "#!/bin/sh\ncase \"$1\" in refs/heads/greet) echo no >&2; exit 1;; esac\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (squash, warnings) = lab.land("pr-7");
    assert!(warnings[0].contains("it is closed, its source branch greet could not be deleted"), "{warnings:?}");
    assert!(warnings[0].ends_with("try again: spruce pr sync pr-7") && lab.has_branch("greet"));
    // opened again by a person meanwhile: it is not closed twice, and an open PR keeps its branch
    lab.hub.set(|s| s["prs"]["o/n#7"]["state"] = json!("open"));
    std::fs::remove_file(&hook).unwrap();
    assert_eq!(states(&lab.sync("pr-7").0), [State::Left]);
    assert!(lab.hub.is_open(7) && lab.has_branch("greet"));
    lab.hub.set(|s| s["prs"]["o/n#7"]["state"] = json!("closed"));
    assert_eq!(lab.sync("pr-7").1, Vec::<String>::new());
    assert_eq!((lab.hub.comments(7), lab.hub.writes().len()), (vec![landed(7, &squash)], 2));
    assert!(!lab.has_branch("greet"));
}

// ---------- who wrote it ----------

#[test]
fn everyone_is_credited_once() {
    let commit = |name: &str, email: &str, login: Option<&str>, id: Option<u64>| PrCommit {
        name: name.into(),
        email: email.into(),
        login: login.map(String::from),
        user_id: id,
        ..PrCommit::default()
    };
    let of = |author: &str, id: Option<u64>, commits: Vec<PrCommit>| {
        let d = Discussion { author: author.into(), author_id: id, commits, ..Discussion::default() };
        co_authors(&d, "lead@example.com")
    };
    let helper = || commit("Helper", "h@example.com", Some("helper"), Some(12));
    // who opened it has no commit in it; with a hidden email, and of an account that is gone
    assert_eq!(
        of("contrib", Some(11), vec![helper()]),
        ["Helper <h@example.com>", "contrib <11+contrib@users.noreply.github.com>"]
    );
    assert_eq!(of("contrib", None, vec![]), ["contrib <contrib@users.noreply.github.com>"]);
    assert_eq!(of("ghost", None, vec![helper()]), ["Helper <h@example.com>"]);
    // one person with two addresses, or without any in one of the commits
    let hidden = commit("Helper", "", Some("Helper"), Some(12));
    let noreply = commit("Helper", "12+helper@users.noreply.github.com", None, None);
    assert_eq!(of("helper", Some(12), vec![hidden, helper(), noreply.clone()]), ["Helper <h@example.com>"]);
    assert_eq!(of("helper", Some(12), vec![noreply]), ["Helper <12+helper@users.noreply.github.com>"]);
    // the one who lands it is nobody's co-author, by whatever address and also as the one who opened it
    let own = commit("Maintainer", "LEAD@example.com", Some("lead"), Some(1));
    let web = commit("Maintainer", "1+lead@users.noreply.github.com", Some("lead"), Some(1));
    assert_eq!(of("lead", Some(1), vec![web, own, helper()]), ["Helper <h@example.com>"]);
}

/// The last sync fails: the landing credits by what the adoption had kept.
#[test]
fn a_failed_last_sync_loses_nobody() {
    let lab = Lab::new();
    let sha = lab.commit("origin/main", "x.txt", "x\n");
    git(&lab.work, &["push", "-q", "origin", &format!("{sha}:refs/pull/7/head")]);
    lab.hub.open_pr(7, FORK, "greet", &sha);
    lab.hub.set(|s| {
        s["commits"]["o/n#7"][0]["author"] = json!({ "login": "helper", "id": 12 });
        s["commits"]["o/n#7"][0]["commit"]["author"] = json!({ "name": "Helper", "email": "" });
    });
    lab.repo().pr_adopt(&lab.gh(), 7, None, None).unwrap();
    lab.repo().branch_ready("pr-7", Some(&sha), None).unwrap();
    let trailers = lab.repo().pr_trailers("pr-7").unwrap();
    lab.hub.fault("*", "before", 99, DOWN);
    let (squash, _) = lab.land("pr-7");
    let msg = git(&lab.work, &["log", "-1", "--format=%B", &squash]);
    let told: Vec<&str> = msg.lines().filter(|l| l.starts_with("PR: ") || l.starts_with("Co-authored-by: ")).collect();
    let want = [
        "PR: o/n#7",
        "Co-authored-by: Helper <12+helper@users.noreply.github.com>",
        "Co-authored-by: contrib <11+contrib@users.noreply.github.com>",
    ];
    assert_eq!(told, want);
    assert_eq!(trailers.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>(), want);
    assert!(msg.contains("Spruce-Merged-By: Maintainer <lead@example.com>"), "{msg}");
}

/// A PR of one's own, opened from the task: the login is no other person than the one who lands it.
#[test]
fn a_pull_request_of_the_task_itself_keeps_its_branch_and_names_no_double() {
    let lab = Lab::new();
    lab.task("feat");
    let head = git(&lab.work, &["rev-parse", "feat"]);
    lab.hub.open_pr(9, HERE, "feat", &head);
    lab.hub.set(|s| {
        s["created"] = json!(9);
        s["prs"]["o/n#9"]["user"] = json!({ "login": "lead-on-github", "id": 1 });
        s["commits"]["o/n#9"][0]["author"] = json!(null);
        s["commits"]["o/n#9"][0]["commit"]["author"] = json!({ "name": "Maintainer", "email": "lead@example.com" });
    });
    let pr: PrRef = lab.repo().pr_open(&lab.gh(), "feat", &Default::default()).unwrap();
    assert_eq!(pr.head_branch.as_deref(), Some("feat"));
    lab.repo().branch_ready("feat", Some(&head), None).unwrap();
    let (squash, warnings) = lab.land("feat");
    assert_eq!((lab.hub.comments(9), warnings), (vec![landed(9, &squash)], vec![]));
    assert!(
        !lab.hub.is_open(9) && lab.has_branch("feat"),
        "GitHub closes a PR whose branch goes: that is not said here"
    );
    assert!(git(&lab.work, &["for-each-ref", "refs/heads/feat"]).is_empty(), "the branch here goes as before");
    let msg = git(&lab.work, &["log", "-1", "--format=%B", &squash]);
    assert!(msg.contains("PR: o/n#9") && !msg.contains("Co-authored-by"), "{msg}");
}
