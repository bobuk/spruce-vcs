//! The GitHub of the tests of `pr/close.rs`: `fake_gh.py` and what it remembers, in a folder of the test.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub struct Hub {
    pub dir: PathBuf,
}

impl Hub {
    /// `o/n`, with `gh` logged in as `lead`.
    pub fn new(root: &Path) -> Hub {
        let hub = Hub { dir: root.join("hub") };
        std::fs::create_dir_all(&hub.dir).unwrap();
        let state =
            json!({ "viewer": "lead", "default": "o/n", "next": 1000, "prs": {}, "comments": {}, "commits": {} });
        std::fs::write(hub.dir.join("state.json"), state.to_string()).unwrap();
        hub
    }

    pub fn program() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../spruce-vcs/tests/common/fake_gh.py")
    }

    pub fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join("state.json")).unwrap()).unwrap()
    }

    /// Change what GitHub has (between commands of spruce).
    pub fn set(&self, change: impl FnOnce(&mut Value)) {
        let mut s = self.state();
        change(&mut s);
        std::fs::write(self.dir.join("state.json"), s.to_string()).unwrap();
    }

    /// PR `n` of o/n by `contrib`, from `branch` of `from`, with one commit.
    pub fn open_pr(&self, n: u64, from: &str, branch: &str, sha: &str) {
        let pr = json!({
            "number": n, "title": format!("Change {n}"), "state": "open", "draft": false, "merged": false,
            "html_url": format!("https://github.com/o/n/pull/{n}"), "user": { "login": "contrib", "id": 11 },
            "body": "It is needed.", "created_at": "2026-12-01T10:00:00Z",
            "head": { "ref": branch, "sha": sha, "repo": { "full_name": from } },
            "base": { "ref": "main", "repo": { "full_name": "o/n" } }
        });
        let commit = json!([{ "sha": sha, "author": { "login": "contrib", "id": 11 },
            "commit": { "author": { "name": "Contributor", "email": "c@example.com" }, "message": "change" } }]);
        self.set(|s| {
            s["prs"][format!("o/n#{n}")] = pr;
            s["commits"][format!("o/n#{n}")] = commit;
        });
    }

    pub fn pr(&self, n: u64) -> Value {
        self.state()["prs"][format!("o/n#{n}")].clone()
    }

    pub fn is_open(&self, n: u64) -> bool {
        self.pr(n)["state"] == "open"
    }

    pub fn comments(&self, n: u64) -> Vec<String> {
        let all = self.state()["comments"][format!("o/n#{n}")].as_array().cloned().unwrap_or_default();
        all.iter().map(|c| c["body"].as_str().unwrap().to_string()).collect()
    }

    /// The next `times` requests like `on` fail: `before` they are done, or `after` that, with the answer lost. `say`:
    /// what `gh` prints, or `kill`: the program that ran it dies.
    pub fn fault(&self, on: &str, when: &str, times: u64, say: &str) {
        let f = json!({ "on": on, "when": when, "times": times, "say": say });
        self.set(|s| match s["faults"].as_array_mut() {
            Some(list) => list.push(f),
            None => s["faults"] = json!([f]),
        });
    }

    pub fn heal(&self) {
        self.set(|s| s["faults"] = json!([]));
    }

    pub fn requests(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.dir.join("requests.log")).unwrap_or_default();
        log.lines().map(String::from).collect()
    }

    /// Everything that changed something on GitHub, or tried to.
    pub fn writes(&self) -> Vec<String> {
        self.requests().into_iter().filter(|r| !r.starts_with("GET ") && !r.starts_with("GRAPHQL ")).collect()
    }
}

/// What spruce says on PR `n` about its landing as `squash`.
pub fn landed(n: u64, squash: &str) -> String {
    let short = &squash[..10];
    format!(
        "Landed in `main` as [{short}](https://github.com/o/n/commit/{squash}).\n\n\
         <!-- spruce:landing:o/n#{n}:{squash} -->"
    )
}

/// The same after `by` reverted it.
pub fn reverted(n: u64, squash: &str, by: &str) -> String {
    let link = |c: &str| format!("[{}](https://github.com/o/n/commit/{c})", &c[..10]);
    format!(
        "Landed in `main` as {}, and reverted by {}: these changes are no longer in `main`.\n\n\
         <!-- spruce:landing:o/n#{n}:{squash} -->",
        link(squash),
        link(by)
    )
}
