//! `spruce pr` through the library, against a fake `gh` that serves canned GitHub answers (no network) and local
//! bare repositories as remotes.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::meta::Status;
use spruce_vcs_core::ops::{branch, setup, work};
use spruce_vcs_core::pr::{Gh, OpenPr, PrState};
use spruce_vcs_core::review::{self, Verdict};
use spruce_vcs_core::{Identity, MergeError, MergeOpts, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;

fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("PATH".into(), github::path_with_gh()),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
    ]
}

fn opts() -> Options {
    Options {
        identity: Some(Identity { name: "Maintainer".into(), email: "lead@example.com".into(), signing_key: None }),
        git_env: isolated(),
        ..Options::default()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Contributor")
        .env("GIT_AUTHOR_EMAIL", "c@example.com")
        .env("GIT_COMMITTER_NAME", "Contributor")
        .env("GIT_COMMITTER_EMAIL", "c@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A fake `gh`: answers by the first route whose glob matches its arguments; logs every call.
struct FakeGh {
    dir: PathBuf,
}

const SCRIPT: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
args="$*"
printf '%s' "$args" | tr '\n' '~' >> "$d/calls.log"; echo >> "$d/calls.log"
for f in "$d"/routes/*; do
  case "$f" in *.fail) continue;; esac
  [ -f "$f" ] || continue
  pat=$(head -n 1 "$f")
  case "$args" in
    $pat)
      if [ -f "$f.fail" ]; then cat "$f.fail" >&2; exit 1; fi
      # what GitHub says once something was posted
      case "$args" in *POST*) [ -f "$d/posted" ] && tail -n +2 "$d/posted" > "$d/routes/$(head -n 1 "$d/posted")";; esac
      tail -n +2 "$f"; exit 0;;
  esac
done
echo "fake gh: no route for: $args" >&2
exit 1
"#;

impl FakeGh {
    fn new(root: &Path) -> FakeGh {
        let dir = root.join("fake-gh");
        std::fs::create_dir_all(dir.join("routes")).unwrap();
        let script = dir.join("gh");
        std::fs::write(&script, SCRIPT).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGh { dir }
    }

    fn route(&self, name: &str, pattern: &str, body: &[u8]) {
        let mut data = format!("{pattern}\n").into_bytes();
        data.extend_from_slice(body);
        std::fs::write(self.dir.join("routes").join(name), data).unwrap();
        let _ = std::fs::remove_file(self.dir.join("routes").join(format!("{name}.fail")));
    }

    fn json(&self, name: &str, pattern: &str, v: Value) {
        self.route(name, pattern, v.to_string().as_bytes());
    }

    fn fail(&self, name: &str, pattern: &str, stderr: &str) {
        self.route(name, pattern, b"");
        std::fs::write(self.dir.join("routes").join(format!("{name}.fail")), stderr).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls.log")).unwrap_or_default().lines().map(String::from).collect()
    }

    fn gh(&self) -> Gh {
        Gh { program: self.dir.join("gh"), env: vec![("FAKE_GH_DIR".into(), self.dir.to_string_lossy().into())] }
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake image bytes";

fn user(login: &str, id: u64) -> Value {
    let kind = if login.ends_with("[bot]") { "Bot" } else { "User" };
    json!({ "login": login, "id": id, "type": kind })
}

/// The canned GitHub side of PR o/n#7 with head `sha`.
fn serve_pr7(f: &FakeGh, sha: &str) {
    f.json(
        "10-repo",
        "repo view --json nameWithOwner,url",
        json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" }),
    );
    f.json(
        "11-pr",
        "api repos/o/n/pulls/7",
        json!({ "number": 7, "title": "Add greeting", "state": "open", "draft": false, "merged": false,
                "html_url": "https://github.com/o/n/pull/7", "user": user("contrib", 11),
                "body": "Says hello.\n\n![shot](https://github.com/user-attachments/assets/img1)\n\
                         [log](https://github.com/user-attachments/files/9/log.txt)",
                "created_at": "2026-12-01T10:00:00Z",
                "head": { "ref": "greet", "sha": sha, "repo": { "full_name": "contrib/n" } },
                "base": { "ref": "main" } }),
    );
    f.json(
        "12-comments",
        "api --paginate repos/o/n/issues/7/comments?per_page=100",
        json!([{ "id": 101, "user": user("lead", 1), "created_at": "2026-12-01T11:00:00Z",
                 "updated_at": "2026-12-01T11:00:00Z", "html_url": "https://github.com/o/n/pull/7#c101",
                 "body": "Thanks! my token is ghp_abcdefghijklmnopqrstuvwxyz0123456789 oops" }]),
    );
    f.json(
        "13-reviews",
        "api --paginate repos/o/n/pulls/7/reviews?per_page=100",
        json!([{ "id": 201, "user": user("rev", 2), "state": "CHANGES_REQUESTED", "body": "Say hi instead",
                 "submitted_at": "2026-12-01T12:00:00Z", "commit_id": sha,
                 "html_url": "https://github.com/o/n/pull/7#r201" }]),
    );
    f.json(
        "14-lines",
        "api --paginate repos/o/n/pulls/7/comments?per_page=100",
        json!([
            { "id": 301, "user": user("rev", 2), "body": "hello -> hi", "path": "greet.txt", "line": 1,
              "original_line": 1, "side": "RIGHT", "commit_id": sha, "original_commit_id": sha,
              "pull_request_review_id": 201, "created_at": "2026-12-01T12:00:00Z", "updated_at": "2026-12-01T12:00:00Z",
              "html_url": "https://github.com/o/n/pull/7#d301" },
            { "id": 302, "user": user("contrib", 11), "body": "ok", "path": "greet.txt", "line": 1,
              "original_line": 1, "side": "RIGHT", "commit_id": sha, "original_commit_id": sha, "in_reply_to_id": 301,
              "created_at": "2026-12-01T12:30:00Z", "updated_at": "2026-12-01T12:30:00Z",
              "html_url": "https://github.com/o/n/pull/7#d302" }
        ]),
    );
    f.json(
        "15-timeline",
        "api --paginate repos/o/n/issues/7/timeline?per_page=100",
        json!([{ "id": 401, "event": "labeled", "actor": user("lead", 1), "label": { "name": "feature" },
                 "created_at": "2026-12-01T10:30:00Z" },
               { "event": "committed", "sha": sha }]),
    );
    f.json(
        "16-commits",
        "api --paginate repos/o/n/pulls/7/commits?per_page=100",
        json!([
            { "sha": sha, "commit": { "author": { "name": "Contributor", "email": "c@example.com" }, "message": "greet" },
              "author": user("contrib", 11) },
            { "sha": "f".repeat(40), "commit": { "author": { "name": "Helper", "email": "" }, "message": "help" },
              "author": user("helper", 12) },
            { "sha": "e".repeat(40), "commit": { "author": { "name": "Maintainer", "email": "lead@example.com" },
              "message": "fixup" }, "author": user("lead", 1) }
        ]),
    );
    f.json(
        "17-checks",
        &format!("api --paginate repos/o/n/commits/{sha}/check-runs?per_page=100"),
        json!({ "total_count": 1, "check_runs": [{ "id": 501, "name": "test", "status": "completed",
                "conclusion": "success", "html_url": "https://ci/501", "completed_at": "2026-12-01T10:10:00Z" }] }),
    );
    f.json(
        "18-status",
        &format!("api repos/o/n/commits/{sha}/status"),
        json!({ "statuses": [{ "id": 601, "context": "lint", "state": "failure", "description": "2 warnings",
                "target_url": "https://ci/601", "updated_at": "2026-12-01T10:11:00Z" }] }),
    );
    f.json(
        "19-decision",
        "api graphql -f query=* -f owner=o -f name=n -F number=7",
        json!({ "data": { "repository": { "pullRequest": { "reviewDecision": "CHANGES_REQUESTED" } } } }),
    );
    f.route("20-img", "*user-attachments/assets/img1", PNG);
    f.fail("21-file", "*user-attachments/files/9/log.txt", "HTTP 404: Not Found");
}

/// A spruce repository with a bare remote, and PR 7's head (`greet.txt`) at `refs/pull/7/head` there.
fn world(tmp: &Path) -> (Repo, PathBuf, String) {
    let bare = tmp.join("remote.git");
    let work = tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("README.md"), "hi\n").unwrap();
    setup::init(work.clone(), None, Some(bare.clone()), DEFAULT_CONFIG, opts()).unwrap();
    github::make_private(&work);
    // the contributor's commit, only in the remote's PR ref
    git(&work, &["switch", "-q", "-c", "contrib", "origin/main"]);
    std::fs::write(work.join("greet.txt"), "hello\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "greet"]);
    let sha = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    git(&work, &["switch", "-q", "--detach", "origin/main"]);
    git(&work, &["branch", "-q", "-D", "contrib"]);
    (Repo::open(&work, opts()).unwrap(), bare, sha)
}

#[test]
fn adopt_syncs_the_whole_discussion() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, bare, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    let t = repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    assert_eq!((t.branch.as_str(), t.head.as_str()), ("pr-7", sha.as_str()));
    assert_eq!(t.pr.key(), "o/n#7");
    assert_eq!(t.pr.author, "contrib");
    assert_eq!(t.pr.head_repo.as_deref(), Some("contrib/n"));
    // published like any task: the branch and its record on the remote
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/pr-7"]), sha);
    assert!(!git(&bare, &["for-each-ref", "refs/spruce/branches/pr-7"]).is_empty());
    let m = repo.branch("pr-7").unwrap();
    assert_eq!(m.pr.as_ref().unwrap().number, 7);
    assert!(m.description.starts_with("Add greeting\n\nSays hello."), "{}", m.description);

    let d = repo.pr_discussion("pr-7").unwrap().expect("synced");
    assert_eq!(d.state, PrState::Open);
    assert_eq!(d.comments.len(), 1);
    assert!(
        d.comments[0].body.contains("[REDACTED]") && !d.comments[0].body.contains("ghp_"),
        "{}",
        d.comments[0].body
    );
    assert_eq!(d.reviews[0].state, "changes_requested");
    assert_eq!((d.comments[0].author_type.as_str(), d.reviews[0].author_type.as_str()), ("User", "User"));
    assert_eq!(d.review_decision.as_deref(), Some("CHANGES_REQUESTED"));
    assert_eq!(d.line_comments.len(), 2);
    assert_eq!(d.line_comments[1].reply_to, Some(301));
    assert_eq!(d.events.len(), 1, "only the events worth keeping: {:?}", d.events);
    assert_eq!(d.events[0].detail, "feature");
    assert_eq!(d.checks.len(), 2);
    assert_eq!(d.commits.len(), 3);
    // attachments: the image kept as a blob, the file that would not download kept as a link
    let img = d.files.iter().find(|a| a.url.ends_with("img1")).unwrap();
    assert!(img.fetched);
    let path = img.path.clone().unwrap();
    assert!(path.starts_with("pr-file-") && path.ends_with(".png"), "{path}");
    let meta_commit = git(repo.root.as_path(), &["rev-parse", "refs/spruce/branches/pr-7"]);
    let blob = Command::new("git")
        .current_dir(&repo.root)
        .args(["cat-file", "blob", &format!("{meta_commit}:{path}")])
        .output()
        .unwrap();
    assert_eq!(blob.stdout, PNG);
    let file = d.files.iter().find(|a| a.url.ends_with("log.txt")).unwrap();
    assert!(!file.fetched);
    assert!(file.reason.as_deref().unwrap().contains("404"), "{file:?}");

    // GitHub's change request is a spruce change request
    let r = spruce_vcs_core::review::read(&repo.git, "pr-7");
    assert_eq!(r.comments.len(), 1);
    assert_eq!(r.comments[0].verdict, Verdict::RequestChanges);
    assert_eq!(r.comments[0].author, "github:@rev");
    assert!(spruce_vcs_core::review::changes_requested(&repo, &m));

    // trailers: the PR, and every commit author but the one who lands it (hidden email: GitHub's noreply)
    let t = repo.pr_trailers("pr-7").unwrap();
    let t: Vec<String> = t.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    assert_eq!(
        t,
        vec![
            "PR: o/n#7".to_string(),
            "Co-authored-by: Contributor <c@example.com>".into(),
            "Co-authored-by: Helper <12+helper@users.noreply.github.com>".into(),
        ]
    );

    // a second sync brings only what is new, and downloads nothing it has
    let before = f.calls().iter().filter(|c| c.contains("img1")).count();
    let s = repo.pr_sync(&f.gh(), "pr-7").unwrap();
    assert_eq!(
        (s.comments, s.reviews, s.line_comments, s.events, s.commits, s.files, s.verdicts),
        (0, 0, 0, 0, 0, 0, 0)
    );
    assert_eq!(f.calls().iter().filter(|c| c.contains("img1")).count(), before);
    f.json(
        "13-reviews",
        "api --paginate repos/o/n/pulls/7/reviews?per_page=100",
        json!([{ "id": 201, "user": user("rev", 2), "state": "CHANGES_REQUESTED", "body": "Say hi instead",
                 "submitted_at": "2026-12-01T12:00:00Z", "commit_id": sha, "html_url": "u" },
               { "id": 202, "user": user("rev", 2), "state": "APPROVED", "body": "",
                 "submitted_at": "2026-12-02T12:00:00Z", "commit_id": sha, "html_url": "u2" }]),
    );
    let s = repo.pr_sync(&f.gh(), "pr-7").unwrap();
    assert_eq!((s.reviews, s.verdicts), (1, 1));
    assert_eq!((s.review_decision.as_deref(), s.head.as_str()), (Some("CHANGES_REQUESTED"), sha.as_str()));
    let m = repo.branch("pr-7").unwrap();
    assert!(!spruce_vcs_core::review::changes_requested(&repo, &m), "the approval ends the change request");
    assert_eq!(repo.pr_discussion("pr-7").unwrap().unwrap().reviews.len(), 2);
}

#[test]
fn reply_goes_to_the_thread_root() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    f.json(
        "30-reply",
        "api -X POST repos/o/n/pulls/7/comments/301/replies -f body=*",
        json!({ "html_url": "https://x/r1" }),
    );
    f.json("31-comment", "api -X POST repos/o/n/issues/7/comments -f body=*", json!({ "html_url": "https://x/c1" }));
    assert_eq!(repo.pr_reply(&f.gh(), "pr-7", Some(302), "done").unwrap(), "https://x/r1");
    assert_eq!(repo.pr_reply(&f.gh(), "pr-7", None, "merged soon").unwrap(), "https://x/c1");
    // a conversation comment has no thread: the reply quotes it
    repo.pr_reply(&f.gh(), "pr-7", Some(101), "you are welcome").unwrap();
    let quoted = f.calls().into_iter().rfind(|c| c.contains("issues/7/comments -f")).unwrap();
    assert!(quoted.contains("body=> Thanks!") && quoted.contains("~~@lead you are welcome"), "{quoted}");
    let e = repo.pr_reply(&f.gh(), "pr-7", Some(999), "x").unwrap_err();
    assert_eq!(e.slug, "unknown_comment");
}

/// Safe mode: the exception that the refusal of a reply names is the one its record needs too, wherever the reply goes.
#[test]
fn one_exception_for_a_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    let comments = |list: &[(u64, &str)]| {
        let of = |(id, body): &(u64, &str)| json!({ "id": id, "user": user("lead", 1), "created_at": "2026-12-01T11:00:00Z", "body": body });
        let list: Vec<Value> = list.iter().map(of).collect();
        f.json("12-comments", "api --paginate repos/o/n/issues/7/comments?per_page=100", json!(list));
    };
    comments(&[(100, "Gone later"), (101, "Thanks!")]);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    // one comment is deleted there (the record keeps it), and one is new since the last sync
    let there = [(101, "Thanks!"), (102, "New")];
    comments(&there);
    f.json(
        "30-reply",
        "api -X POST repos/o/n/pulls/7/comments/301/replies -f body=*",
        json!({ "html_url": "https://x/r1" }),
    );
    f.json("31-comment", "api -X POST repos/o/n/issues/7/comments -f body=*", json!({ "html_url": "https://x/c1" }));
    // (a word only the policy knows: what is recorded is not masked)
    let rule = "safe = true\n[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n";
    let config = tmp.path().join("work/.git/spruce/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, rule).unwrap();
    let open = || Repo::open(&tmp.path().join("work"), opts()).unwrap();
    let say = "about zebra-7";
    let quoted = "> Thanks!\n\n@lead about zebra-7";
    let posted = || f.calls().iter().filter(|c| c.contains("POST")).count();
    for (to, name, sent) in [
        (None, "pr.toml#comment[3].body", say),
        (Some(101), "pr.toml#comment[3].body", quoted),
        (Some(302), "pr.toml#line_comment[2].body", say),
    ] {
        let before = posted();
        let e = open().pr_reply(&f.gh(), "pr-7", to, say).unwrap_err();
        assert_eq!((e.slug.as_str(), posted()), ("safe_blocked", before), "{}", e.message);
        let list = e.data["safe"]["findings"].as_array().unwrap();
        let names: Vec<_> = list.iter().map(|x| x["record"].as_str().unwrap()).collect();
        assert_eq!(names, [name]);
        let sum: String = Sha256::digest(sent).iter().map(|b| format!("{b:02x}")).collect();
        let exception = format!(
            "[[safe_exceptions]]\nrecord = \"{name}\"\nrule = \"custom/codename\"\nsha256 = \"{sum}\"\nreason = \"x\"\n"
        );
        std::fs::write(&config, format!("{rule}{exception}")).unwrap();
        let meta = git(&tmp.path().join("work"), &["rev-parse", "refs/spruce/branches/pr-7"]);
        // GitHub has it from then on
        if to == Some(302) {
            let v = json!([{ "id": 301, "user": user("rev", 2), "body": "hello -> hi", "path": "greet.txt",
                             "created_at": "2026-12-01T12:00:00Z" },
                           { "id": 302, "user": user("contrib", 11), "body": "ok", "path": "greet.txt",
                             "in_reply_to_id": 301, "created_at": "2026-12-01T12:30:00Z" },
                           { "id": 303, "user": user("lead", 1), "body": sent, "path": "greet.txt",
                             "in_reply_to_id": 301, "created_at": "2026-12-01T13:00:00Z" }]);
            after_post(&f, "14-lines", "api --paginate repos/o/n/pulls/7/comments?per_page=100", &v);
        } else {
            let mut list: Vec<Value> = vec![];
            for (id, body) in there.iter().copied().chain([(103, sent)]) {
                list.push(
                    json!({ "id": id, "user": user("lead", 1), "created_at": "2026-12-01T11:00:00Z", "body": body }),
                );
            }
            after_post(&f, "12-comments", "api --paginate repos/o/n/issues/7/comments?per_page=100", &json!(list));
        }
        open().pr_reply(&f.gh(), "pr-7", to, say).unwrap_or_else(|e| panic!("{name}: {}", e.message));
        assert_eq!(posted(), before + 1, "{name}");
        let d = open().pr_discussion("pr-7").unwrap().unwrap();
        let bodies = d.comments.iter().map(|c| &c.body).chain(d.line_comments.iter().map(|c| &c.body));
        assert_eq!(bodies.filter(|b| *b == sent).count(), 1, "{name}: recorded");
        // the next one starts from the same record
        git(&tmp.path().join("work"), &["push", "-q", "-f", "origin", &format!("{meta}:refs/spruce/branches/pr-7")]);
        git(&tmp.path().join("work"), &["update-ref", "refs/spruce/branches/pr-7", &meta]);
        std::fs::write(&config, rule).unwrap();
        std::fs::remove_file(f.dir.join("posted")).unwrap();
        comments(&there);
    }
}

/// From the next POST on, the route `name` answers `v`.
fn after_post(f: &FakeGh, name: &str, pattern: &str, v: &Value) {
    std::fs::write(f.dir.join("posted"), format!("{name}\n{pattern}\n{v}")).unwrap();
}

/// What the merge policy asks of PR 7 after GitHub's change request: an approval, and ready again.
fn accept(repo: &Repo, sha: &str) {
    review::add(repo, "pr-7", Verdict::Approve, "").unwrap();
    repo.branch_ready("pr-7", Some(sha), None).unwrap();
}

#[test]
fn merge_syncs_last_and_adds_the_trailers() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    f.json(
        "12-comments",
        "api --paginate repos/o/n/issues/7/comments?per_page=100",
        json!([{ "id": 102, "user": user("lead", 1), "created_at": "2026-12-03T11:00:00Z", "body": "last words" }]),
    );
    accept(&repo, &sha);
    let r = repo.branch_merge("pr-7", &MergeOpts { gh: Some(f.gh()), ..MergeOpts::default() }).unwrap();
    let msg = git(&repo.root, &["log", "-1", "--format=%B", r.commit.as_deref().unwrap()]);
    assert!(msg.contains("\nPR: o/n#7\n"), "{msg}");
    assert!(msg.contains("Co-authored-by: Contributor <c@example.com>"), "{msg}");
    assert!(msg.contains("Co-authored-by: Helper <12+helper@users.noreply.github.com>"), "{msg}");
    assert!(!msg.contains("Co-authored-by: Maintainer"), "the lander is no co-author: {msg}");
    let d = repo.pr_discussion("pr-7").unwrap().unwrap();
    assert!(d.comments.iter().any(|c| c.body == "last words"), "synced before landing");
    assert_eq!(repo.branch("pr-7").unwrap().status, Status::Merged);
}

#[test]
fn merge_lands_when_github_is_unreachable() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    f.fail("11-pr", "api repos/o/n/pulls/7", "error connecting to api.github.com: could not resolve host");
    accept(&repo, &sha);
    let r = repo.branch_merge("pr-7", &MergeOpts { gh: Some(f.gh()), ..MergeOpts::default() }).unwrap();
    let msg = git(&repo.root, &["log", "-1", "--format=%B", r.commit.as_deref().unwrap()]);
    assert!(msg.contains("PR: o/n#7"), "trailers from the last sync: {msg}");
}

/// A task with one commit, pushed; the user may push to origin.
fn task(repo: &Repo, name: &str) {
    branch::start(repo, vec![format!("Make {name}")], Some(name.into()), false, None).unwrap();
    std::fs::write(repo.root.join(format!("{name}.txt")), "x\n").unwrap();
    work::commit(repo, vec![], true, false).unwrap();
    branch::desc(repo, vec![format!("Make {name}\n\nIt is needed.")], None, false).unwrap();
}

fn serve_created(f: &FakeGh, n: u64, head_repo: &str) {
    f.route("40-create", "pr create *", format!("https://github.com/o/n/pull/{n}\n").as_bytes());
    f.json(
        "41-pr",
        &format!("api repos/o/n/pulls/{n}"),
        json!({ "number": n, "html_url": format!("https://github.com/o/n/pull/{n}"), "user": user("me", 5),
                "head": { "ref": "x", "repo": { "full_name": head_repo } } }),
    );
}

#[test]
fn open_pushes_to_origin_when_allowed() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, _) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    f.json(
        "10-repo",
        "repo view --json nameWithOwner,url",
        json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" }),
    );
    f.json("11-perm", "repo view o/n --json viewerPermission", json!({ "viewerPermission": "WRITE" }));
    serve_created(&f, 9, "o/n");
    task(&repo, "feat");
    let pr = repo.pr_open(&f.gh(), "feat", &OpenPr { draft: true, ..OpenPr::default() }).unwrap();
    assert_eq!((pr.number, pr.remote.as_deref(), pr.head_branch.as_deref()), (9, Some("origin"), Some("feat")));
    let create = f.calls().into_iter().find(|c| c.starts_with("pr create")).unwrap();
    assert!(
        create.contains("--head feat --base main --title Make feat --body It is needed.~~made with spruce --draft"),
        "{create}"
    );
    assert_eq!(repo.pr_of("feat").unwrap().unwrap().number, 9);
    let e = repo.pr_open(&f.gh(), "feat", &OpenPr::default()).unwrap_err();
    assert_eq!(e.slug, "pr_exists");
}

#[test]
fn open_forks_when_origin_is_read_only_and_pushes_only_code() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, _) = world(tmp.path());
    let fork = tmp.path().join("fork.git");
    git(tmp.path(), &["init", "-q", "--bare", fork.to_str().unwrap()]);
    let f = FakeGh::new(tmp.path());
    f.json(
        "10-repo",
        "repo view --json nameWithOwner,url",
        json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" }),
    );
    f.json("11-perm", "repo view o/n --json viewerPermission", json!({ "viewerPermission": "READ" }));
    f.json("12-user", "api user", json!({ "login": "me" }));
    f.route("13-fork", "repo fork o/n --remote=false --clone=false", b"");
    serve_created(&f, 10, "me/n");
    task(&repo, "fix");
    // the fork remote exists already (as `gh repo fork` would have made it, here a local bare repository)
    git(&repo.root, &["remote", "add", "fork", fork.to_str().unwrap()]);
    let pr = repo.pr_open(&f.gh(), "fix", &OpenPr::default()).unwrap();
    assert_eq!(pr.remote.as_deref(), Some("fork"));
    let create = f.calls().into_iter().find(|c| c.starts_with("pr create")).unwrap();
    assert!(create.contains("--head me:fix"), "{create}");
    let refs = git(&fork, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/fix", "only the code goes to the fork");
    assert!(!f.calls().iter().any(|c| c.starts_with("repo fork")), "an existing fork remote is used as it is");

    // a later push of the task updates the PR's branch on the fork too
    std::fs::write(repo.root.join("fix.txt"), "y\n").unwrap();
    let out = work::commit(&repo, vec![], true, false).unwrap();
    let head = git(&repo.root, &["rev-parse", "HEAD"]);
    assert_eq!(git(&fork, &["rev-parse", "refs/heads/fix"]), head, "{}", out.human);
}

#[test]
fn attach_keeps_a_discussion_for_a_commit_landed_outside() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, bare, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    // the PR was merged on GitHub: its commit is on main without a spruce task
    git(&repo.root, &["push", "-q", "origin", &format!("{sha}:refs/heads/main")]);
    let t = repo.pr_attach(&f.gh(), &sha, "https://github.com/o/n/pull/7").unwrap();
    assert_eq!(t.branch, "pr-7");
    let m = repo.branch("pr-7").unwrap();
    assert_eq!((m.status, m.merged_as.as_deref()), (Status::Merged, Some(sha.as_str())));
    assert_eq!(repo.pr_discussion("pr-7").unwrap().unwrap().comments.len(), 1);
    assert!(!git(&bare, &["for-each-ref", "refs/spruce/branches/pr-7"]).is_empty());
}

#[test]
fn attach_takes_who_landed_from_the_trailer_before_the_committer() {
    for (trailer, by) in [("\n\nSpruce-Merged-By: CM <cm@example.com>", Some("CM <cm@example.com>")), ("", None)] {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, _, sha) = world(tmp.path());
        let f = FakeGh::new(tmp.path());
        serve_pr7(&f, &sha);
        let tree = format!("{sha}^{{tree}}");
        let c = git(&repo.root, &["commit-tree", &tree, "-p", &sha, "-m", &format!("Landed{trailer}")]);
        git(&repo.root, &["push", "-q", "origin", &format!("{c}:refs/heads/main")]);
        repo.pr_attach(&f.gh(), &c, "https://github.com/o/n/pull/7").unwrap();
        let committer = git(&repo.root, &["log", "-1", "--format=%cn <%ce>", &c]);
        assert_ne!(committer, "CM <cm@example.com>");
        assert_eq!(repo.branch("pr-7").unwrap().merged_by.as_deref(), Some(by.unwrap_or(&committer)));
    }
}

#[test]
fn attachments_over_the_cap_keep_only_the_link() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    f.route("20-img", "*user-attachments/assets/img1", &vec![b'x'; spruce_vcs_core::pr::FILE_CAP as usize + 1]);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    let d = repo.pr_discussion("pr-7").unwrap().unwrap();
    let img = d.files.iter().find(|a| a.url.ends_with("img1")).unwrap();
    assert!(!img.fetched && img.path.is_none());
    assert_eq!(img.reason.as_deref(), Some("too_big"));
    // not tried again
    let tries = || f.calls().iter().filter(|c| c.contains("img1")).count();
    let before = tries();
    repo.pr_sync(&f.gh(), "pr-7").unwrap();
    assert_eq!(tries(), before);
}

/// The canned answers `pr open` needs for o/n, with the login's permission there.
fn serve_open(f: &FakeGh, permission: &str, n: u64, head_repo: &str) {
    f.json(
        "10-repo",
        "repo view --json nameWithOwner,url",
        json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" }),
    );
    f.json("11-perm", "repo view o/n --json viewerPermission", json!({ "viewerPermission": permission }));
    f.json("12-user", "api user", json!({ "login": "me" }));
    serve_created(f, n, head_repo);
}

#[test]
fn open_forks_by_url_without_adding_a_remote() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, _) = world(tmp.path());
    let fork = tmp.path().join("fork.git");
    git(tmp.path(), &["init", "-q", "--bare", fork.to_str().unwrap()]);
    let f = FakeGh::new(tmp.path());
    serve_open(&f, "READ", 11, "me/n");
    f.route("13-fork", "repo fork o/n --remote=false --clone=false", b"");
    task(&repo, "fix");
    // the fork's URL (https, as origin is not ssh) leads to the local bare repository
    let url = "https://github.com/me/n.git";
    git(&repo.root, &["config", &format!("url.{}.insteadOf", fork.display()), url]);
    let pr = repo.pr_open(&f.gh(), "fix", &OpenPr::default()).unwrap();
    assert_eq!(pr.remote.as_deref(), Some(url));
    assert!(f.calls().iter().any(|c| c.starts_with("repo fork o/n")));
    assert_eq!(git(&repo.root, &["remote"]), "origin", "no remote added");
    assert_eq!(git(&fork, &["for-each-ref", "--format=%(refname)"]), "refs/heads/fix");
    std::fs::write(repo.root.join("fix.txt"), "z\n").unwrap();
    work::commit(&repo, vec![], true, false).unwrap();
    assert_eq!(git(&fork, &["rev-parse", "refs/heads/fix"]), git(&repo.root, &["rev-parse", "HEAD"]));
}

#[test]
fn open_says_why_when_it_can_neither_push_nor_fork() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, _) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_open(&f, "READ", 12, "me/n");
    f.fail("13-fork", "repo fork o/n --remote=false --clone=false", "forking is disabled for this repository");
    task(&repo, "fix");
    let e = repo.pr_open(&f.gh(), "fix", &OpenPr::default()).unwrap_err();
    assert_eq!(e.slug, "cannot_fork");
    assert!(e.message.starts_with("you cannot push to o/n and it cannot be forked ("), "{}", e.message);
    assert!(e.message.contains("forking is disabled") && e.message.contains("ask the owner to allow forks of o/n"));
}

#[test]
fn open_to_another_remote() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, _) = world(tmp.path());
    let upstream = tmp.path().join("upstream.git");
    git(tmp.path(), &["init", "-q", "--bare", upstream.to_str().unwrap()]);
    git(&repo.root, &["remote", "add", "upstream", upstream.to_str().unwrap()]);
    let f = FakeGh::new(tmp.path());
    serve_open(&f, "WRITE", 13, "o/n");
    task(&repo, "feat");
    let o = OpenPr { remote: Some("upstream".into()), ..OpenPr::default() };
    let pr = repo.pr_open(&f.gh(), "feat", &o).unwrap();
    assert_eq!(pr.remote.as_deref(), Some("upstream"));
    assert_eq!(git(&upstream, &["for-each-ref", "--format=%(refname)"]), "refs/heads/feat", "code only");
}

#[test]
fn local_records_keep_every_record_out_of_the_remote() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, bare, _) = world(tmp.path());
    let repo = Repo::open(&tmp.path().join("work"), Options { local_records: true, ..opts() }).unwrap();
    let f = FakeGh::new(tmp.path());
    serve_open(&f, "WRITE", 14, "o/n");
    let spruce_refs = || git(&bare, &["for-each-ref", "--format=%(refname)", "refs/spruce/"]);
    let before = spruce_refs();
    task(&repo, "feat");
    let pr = repo.pr_open(&f.gh(), "feat", &OpenPr::default()).unwrap();
    assert_eq!(pr.number, 14);
    assert!(!git(&bare, &["rev-parse", "refs/heads/feat"]).is_empty(), "the code is on the remote");
    assert_eq!(spruce_refs(), before, "no record went to the remote");
    // a fetch does not drop them
    repo.fetch().unwrap();
    assert_eq!(repo.pr_of("feat").unwrap().unwrap().number, 14);
}

/// GitHub's reviews of PR 7: (id, login, state, time), all at `sha`.
fn serve_reviews(f: &FakeGh, sha: &str, list: &[(u64, &str, &str, &str)]) {
    let one = |(id, who, state, at): &(u64, &str, &str, &str)| {
        json!({ "id": id, "user": user(who, *id), "state": state, "body": "words", "submitted_at": at,
                "commit_id": sha, "html_url": "u" })
    };
    let all: Vec<Value> = list.iter().map(one).collect();
    f.json("13-reviews", "api --paginate repos/o/n/pulls/7/reviews?per_page=100", json!(all));
}

#[test]
fn merge_asks_the_policy_about_the_reviews_it_has_just_synced() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, bare, sha) = world(tmp.path());
    std::fs::create_dir_all(repo.root.join(".git/spruce")).unwrap();
    std::fs::write(repo.root.join(".git/spruce/config.toml"), "[merge]\nrequired_approvals = 2\n").unwrap();
    let repo = Repo::open(&repo.root, opts()).unwrap();
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    let (one, two) =
        ((201, "one", "APPROVED", "2026-12-01T12:00:00Z"), (202, "two", "APPROVED", "2026-12-01T13:00:00Z"));
    serve_reviews(&f, &sha, &[one]);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    repo.branch_ready("pr-7", Some(&sha), None).unwrap();
    let main = git(&bare, &["rev-parse", "main"]);
    let land = || repo.branch_merge("pr-7", &MergeOpts { gh: Some(f.gh()), ..MergeOpts::default() });
    let refused = || {
        let MergeError::Policy { blockers } = land().unwrap_err() else { panic!("another refusal") };
        assert_eq!(git(&bare, &["rev-parse", "main"]), main);
        blockers.iter().map(|b| (b.kind.as_str(), b.approvals)).collect::<Vec<_>>()
    };
    assert_eq!(refused(), [("missing_approvals", 1)], "the approval on GitHub counts");
    // the second reviewer asks for changes on GitHub; nobody ran `pr sync`, the landing did
    let no = (203, "two", "CHANGES_REQUESTED", "2026-12-01T14:00:00Z");
    serve_reviews(&f, &sha, &[one, two, no]);
    assert_eq!(refused(), [("not_ready", 1), ("changes_requested", 1), ("missing_approvals", 1)]);
    // ready again changes nothing about it, also after another sync
    repo.branch_ready("pr-7", Some(&sha), None).unwrap();
    assert_eq!(refused(), [("changes_requested", 1), ("missing_approvals", 1)]);
    // and then approves; both approvals are GitHub's
    serve_reviews(&f, &sha, &[one, two, no, (204, "two", "APPROVED", "2026-12-01T15:00:00Z")]);
    land().unwrap();
    assert_eq!(repo.branch("pr-7").unwrap().status, Status::Merged);
}

#[test]
fn an_old_approval_synced_late_does_not_end_a_request_made_here() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _, sha) = world(tmp.path());
    let f = FakeGh::new(tmp.path());
    serve_pr7(&f, &sha);
    serve_reviews(&f, &sha, &[]);
    repo.pr_adopt(&f.gh(), 7, None, None).unwrap();
    review::add(&repo, "pr-7", Verdict::RequestChanges, "not yet").unwrap();
    repo.branch_ready("pr-7", Some(&sha), None).unwrap();
    // given on GitHub before that request, seen after it
    serve_reviews(&f, &sha, &[(201, "one", "APPROVED", "2020-01-01T12:00:00Z")]);
    let e = repo.branch_merge("pr-7", &MergeOpts { gh: Some(f.gh()), ..MergeOpts::default() }).unwrap_err();
    let MergeError::Policy { blockers } = e else { panic!("{e:?}") };
    assert_eq!(blockers.iter().map(|b| b.kind.as_str()).collect::<Vec<_>>(), ["changes_requested"]);
    // a review of an older commit says nothing of this one
    let old = "d".repeat(40);
    serve_reviews(&f, &old, &[(205, "one", "APPROVED", "2099-01-01T12:00:00Z")]);
    let e = repo.branch_merge("pr-7", &MergeOpts { gh: Some(f.gh()), ..MergeOpts::default() }).unwrap_err();
    assert_eq!(e.slug(), "merge_policy");
}
