//! `spruce pr` from the CLI, and where PRs show up (review, why, log, search, show, list): a fake `gh` named by
//! `SPRUCE_GH` serves canned GitHub answers; the remote is a local bare repository.

mod common;
use common::*;

const SCRIPT: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
args="$*"
printf '%s' "$args" | tr '\n' '~' >> "$d/calls.log"; echo >> "$d/calls.log"
for f in "$d"/routes/*; do
  [ -f "$f" ] || continue
  pat=$(head -n 1 "$f")
  case "$args" in
    $pat) tail -n +2 "$f"; exit 0;;
  esac
done
echo "fake gh: no route for: $args" >&2
exit 1
"#;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake image bytes";

struct Gh {
    dir: PathBuf,
}

impl Gh {
    fn new(root: &Path) -> Gh {
        let dir = root.join("fake-gh");
        std::fs::create_dir_all(dir.join("routes")).unwrap();
        std::fs::write(dir.join("gh"), SCRIPT).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        Gh { dir }
    }

    fn route(&self, name: &str, pattern: &str, body: &[u8]) {
        let mut data = format!("{pattern}\n").into_bytes();
        data.extend_from_slice(body);
        std::fs::write(self.dir.join("routes").join(name), data).unwrap();
    }

    fn json(&self, name: &str, pattern: &str, v: Value) {
        self.route(name, pattern, v.to_string().as_bytes());
    }

    /// `spruce --json ARGS` in `dir` with this gh.
    fn spruce(&self, env: &Env, dir: &Path, args: &[&str]) -> (i32, Value) {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let out = env
            .cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a)
            .env("SPRUCE_GH", self.dir.join("gh"))
            .env("FAKE_GH_DIR", &self.dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code().unwrap_or(-1), v)
    }

    fn ok(&self, env: &Env, dir: &Path, args: &[&str]) -> Value {
        let (code, v) = self.spruce(env, dir, args);
        assert_eq!(code, 0, "spruce {args:?}: {v:#}");
        v
    }
}

fn who(login: &str, id: u64) -> Value {
    json!({ "login": login, "id": id })
}

fn serve(gh: &Gh, sha: &str) {
    gh.json(
        "10-repo",
        "repo view --json nameWithOwner,url",
        json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" }),
    );
    gh.json(
        "11-pr",
        "api repos/o/n/pulls/7",
        json!({ "number": 7, "title": "Add greeting", "state": "open", "html_url": "https://github.com/o/n/pull/7",
                "user": who("contrib", 11), "created_at": "2026-12-01T10:00:00Z",
                "body": "Says hello.\n\n![shot](https://github.com/user-attachments/assets/img1)",
                "head": { "ref": "greet", "sha": sha, "repo": { "full_name": "contrib/n" } },
                "base": { "ref": "main", "repo": { "full_name": "o/n" } } }),
    );
    gh.json(
        "12-comments",
        "api --paginate repos/o/n/issues/7/comments?per_page=100",
        json!([{ "id": 101, "user": who("lead", 1), "created_at": "2026-12-01T11:00:00Z", "body": "Thanks, looks fine" }]),
    );
    gh.json(
        "13-reviews",
        "api --paginate repos/o/n/pulls/7/reviews?per_page=100",
        json!([{ "id": 201, "user": who("rev", 2), "state": "CHANGES_REQUESTED", "body": "Say hi instead",
                 "submitted_at": "2026-12-01T12:00:00Z", "commit_id": sha }]),
    );
    gh.json(
        "14-lines",
        "api --paginate repos/o/n/pulls/7/comments?per_page=100",
        json!([{ "id": 301, "user": who("rev", 2), "body": "hello -> hi please", "path": "greet.txt", "line": 1,
                 "original_line": 1, "side": "RIGHT", "commit_id": sha, "created_at": "2026-12-01T12:00:00Z" }]),
    );
    gh.json("15-timeline", "api --paginate repos/o/n/issues/7/timeline?per_page=100", json!([]));
    gh.json(
        "16-commits",
        "api --paginate repos/o/n/pulls/7/commits?per_page=100",
        json!([{ "sha": sha, "commit": { "author": { "name": "Contributor", "email": "c@example.com" } },
                 "author": who("contrib", 11) }]),
    );
    gh.json("17-checks", "api --paginate repos/o/n/commits/*/check-runs?per_page=100", json!({ "check_runs": [] }));
    gh.json("18-status", "api repos/o/n/commits/*/status", json!({ "statuses": [] }));
    gh.route("20-img", "*user-attachments/assets/img1", PNG);
}

#[test]
fn a_pr_from_adopt_to_landing() {
    let env = Env::new();
    let a = env.root.join("a");
    let remote = env.root.join("remote.git");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hello\n").unwrap();
    env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    // the contributor's commit exists only as the PR's head on the remote
    env.git(&a, &["switch", "-q", "-c", "contrib", "origin/main"]);
    std::fs::write(a.join("greet.txt"), "hello\n").unwrap();
    env.git(&a, &["add", "-A"]);
    env.git(&a, &["commit", "-q", "-m", "greet"]);
    let sha = env.git(&a, &["rev-parse", "HEAD"]);
    env.git(&a, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    env.git(&a, &["switch", "-q", "--detach", "origin/main"]);
    env.git(&a, &["branch", "-q", "-D", "contrib"]);
    let gh = Gh::new(&env.root);
    serve(&gh, &sha);

    let v = gh.ok(&env, &a, &["pr", "adopt", "7"]);
    assert_eq!(v["branch"], "pr-7");
    assert_eq!(v["pr"]["repo"], "o/n");

    let v = gh.ok(&env, &a, &["pr", "list"]);
    assert_eq!(v["tasks"][0]["branch"], "pr-7");
    assert_eq!(v["tasks"][0]["state"], "open");
    assert_eq!(v["tasks"][0]["changes_requested"], true, "{v}");

    // GitHub's change request shows in `spruce review` with spruce's own rules
    let v = gh.ok(&env, &a, &["review", "pr-7"]);
    assert_eq!(v["changes_requested"], true);
    assert_eq!(v["open"][0]["author"], "github:@rev");

    let out = env.root.join("files");
    let v = gh.ok(&env, &a, &["pr", "show", "pr-7", "--files", out.to_str().unwrap()]);
    let types: Vec<&str> = v["timeline"].as_array().unwrap().iter().map(|i| i["type"].as_str().unwrap()).collect();
    assert_eq!(types, vec!["body", "comment", "review", "line_comment"]);
    let file = PathBuf::from(v["extracted"][0]["file"].as_str().unwrap());
    assert_eq!(std::fs::read(&file).unwrap(), PNG);

    let v = gh.ok(&env, &a, &["search", "--type", "pr", "hello", "hi"]);
    assert_eq!(v["total"], 1, "{v}");
    assert_eq!(v["results"][0]["pr"], "o/n#7");
    assert_eq!(v["results"][0]["field"], "line_comment");
    let v = gh.ok(&env, &a, &["search", "looks", "fine"]);
    assert_eq!(v["results"][0]["author"], "lead", "{v}");

    // landing: a last sync, then the PR trailers
    // GitHub's change request blocks it as one of spruce's does; and the task was never marked ready
    let (code, v) = gh.spruce(&env, &a, &["merge", "pr-7"]);
    let kinds: Vec<&str> = v["blockers"].as_array().unwrap().iter().map(|b| b["kind"].as_str().unwrap()).collect();
    assert_eq!((code, kinds), (9, vec!["not_ready", "changes_requested"]), "{v:#}");
    gh.ok(&env, &a, &["review", "pr-7", "--approve"]);
    gh.ok(&env, &a, &["switch", "pr-7"]);
    gh.ok(&env, &a, &["ready"]);
    let v = gh.ok(&env, &a, &["merge", "pr-7"]);
    let commit = v["commit"].as_str().unwrap().to_string();
    let msg = env.git(&a, &["log", "-1", "--format=%B", &commit]);
    assert!(msg.contains("PR: o/n#7") && msg.contains("Co-authored-by: Contributor <c@example.com>"), "{msg}");
    let calls = std::fs::read_to_string(gh.dir.join("calls.log")).unwrap();
    assert_eq!(
        calls.lines().filter(|c| *c == "api repos/o/n/pulls/7").count(),
        5,
        "adopt, its sync, a sync per merge, the end"
    );

    let v = gh.ok(&env, &a, &["log"]);
    assert_eq!(v["commits"][0]["pr"]["number"], 7, "{v}");
    env.git(&a, &["switch", "-q", "--detach", "origin/main"]);
    let v = gh.ok(&env, &a, &["why", "greet.txt:1"]);
    assert_eq!(v["pr"]["number"], 7, "{v}");
    assert_eq!(v["pr_comments"][0]["id"], 301);
    let v = gh.ok(&env, &a, &["why", "greet.txt"]);
    assert_eq!(v["prs"][0]["number"], 7, "{v}");
    let v = gh.ok(&env, &a, &["pr", "show", &commit]);
    assert_eq!(v["branch"], "pr-7");
}
