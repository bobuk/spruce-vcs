//! `spruce journal stats --json`: the trajectory metrics of agent Runs (`call` and `model` events), next to the old
//! journal volume fields, from the real CLI on temporary journals.

mod common;
use common::*;

const SECRETS: [&str; 5] = ["SECRET_PROMPT", "SECRET_ARG", "SECRET_FILE", "SECRET_OUTPUT", "SECRET_REPLY"];

struct J<'a> {
    env: &'a Env,
    dir: PathBuf,
}

impl J<'_> {
    fn record(&self, session: &str, step: Value) {
        let (code, v) =
            self.env.spruce_in(&self.dir, &["journal", "record", "--session", session, "-"], Some(&step.to_string()));
        assert_eq!(code, 0, "{v:#}");
    }

    /// A step CM writes that is not a trajectory event: it carries contents the statistics must never show.
    fn plain(&self, session: &str, run: u64, time: &str) {
        self.record(
            session,
            json!({ "kind": "prompt", "summary": "SECRET_PROMPT", "agent": "cm", "time": time,
                    "data": { "run": run, "turn": 1, "call": 0, "tool": null, "prompt": "SECRET_PROMPT" } }),
        );
        self.record(
            session,
            json!({ "kind": "tool", "summary": "edit SECRET_FILE", "agent": "cm", "time": time,
                    "data": { "run": run, "turn": 1, "call": 1, "tool": "edit", "args": "SECRET_ARG" } }),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        s: &str,
        run: u64,
        model: Option<&str>,
        id: &str,
        start: u64,
        op: &str,
        file: Option<&str>,
        more: Value,
    ) {
        let mut t = json!({ "format": 1, "family": "claude", "model": model, "id": id, "start": start, "op": op,
                            "file": file, "done": true, "ok": true, "limit": "unknown",
                            // a field the format does not know: never copied into the statistics
                            "path": "SECRET_FILE" });
        for (k, v) in more.as_object().unwrap() {
            t[k] = v.clone();
        }
        self.record(
            s,
            json!({ "kind": "call", "summary": "", "agent": "cm", "time": "2026-12-15T10:00:01Z",
                    "data": { "run": run, "turn": 1, "call": 0, "tool": null, "trajectory": t } }),
        );
    }

    fn model(&self, s: &str, run: u64, model: Option<&str>, fixed: Option<u64>) {
        self.record(
            s,
            json!({ "kind": "model", "summary": "", "agent": "cm", "time": "2026-12-15T10:00:02Z",
                    "data": { "run": run, "trajectory": { "format": 1, "family": "claude", "model": model,
                                                          "fixed_tokens": fixed } } }),
        );
    }
}

fn setup(env: &Env) -> J<'_> {
    let a = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&a, &["start", "--name", "ext", "External"]);
    J { env, dir: a }
}

#[test]
fn stats_keep_the_volume_fields_and_add_trajectory_periods() {
    let env = Env::new();
    let j = setup(&env);
    let opus = Some("opus");
    let none = json!({});
    // Run 1, current period: pairs, an intervening call, a failed edit, concurrent calls ending out of order, a
    // repeated update, timeouts, empty, multibyte and absent sizes, known and unknown fixed tokens.
    j.plain("r1", 1, "2026-12-15T10:00:00Z");
    j.call("r1", 1, opus, "c1", 1, "edit", Some("fa"), json!({ "bytes": 0 }));
    j.call("r1", 1, opus, "c2", 2, "read", Some("fa"), json!({ "bytes": "привет".len() }));
    j.call("r1", 1, opus, "c3", 3, "edit", Some("fa"), none.clone());
    j.call("r1", 1, opus, "c4", 4, "execute", None, json!({ "timed_out": true, "limit": "limited", "bytes": 100 }));
    j.call("r1", 1, opus, "c5", 5, "read", Some("fa"), json!({ "bytes": 7 }));
    j.call("r1", 1, opus, "c6", 6, "edit", Some("fb"), json!({ "ok": false }));
    j.call("r1", 1, opus, "c7", 7, "read", Some("fb"), json!({ "bytes": 5 }));
    j.call("r1", 1, opus, "c9", 9, "read", Some("fc"), json!({ "bytes": 40 }));
    j.call("r1", 1, opus, "c8", 8, "edit", Some("fc"), json!({ "bytes": 20 }));
    j.call("r1", 1, opus, "c9", 9, "read", Some("fc"), json!({ "bytes": 40 }));
    j.call("r1", 1, opus, "c10", 10, "edit", Some("fd"), none.clone());
    j.call("r1", 1, opus, "c11", 11, "execute", None, json!({ "timed_out": false, "limit": "unlimited", "bytes": 3 }));
    j.model("r1", 1, opus, Some(1000));
    j.model("r1", 1, opus, None);
    j.model("r1", 1, opus, Some(1200));
    // Run 2, current period: its first read of the file Run 1 edited last is no pair (a Run boundary).
    j.plain("r2", 2, "2026-12-16T10:00:00Z");
    j.call("r2", 2, opus, "c1", 1, "read", Some("fd"), json!({ "bytes": 1000 }));
    j.call("r2", 2, opus, "c2", 2, "edit", Some("fa"), none.clone());
    // Run 3, current period, model unknown.
    j.plain("r3", 3, "2026-12-17T10:00:00Z");
    j.call("r3", 3, None, "c1", 1, "edit", Some("fa"), none.clone());
    j.call("r3", 3, None, "c2", 2, "read", Some("fa"), none.clone());
    j.model("r3", 3, None, None);
    // Run 4, previous period.
    j.plain("r4", 4, "2026-12-10T10:00:00Z");
    j.call("r4", 4, opus, "c1", 1, "edit", Some("fa"), none.clone());
    j.call("r4", 4, opus, "c2", 2, "execute", None, json!({ "timed_out": true, "limit": "limited", "bytes": 50 }));
    j.call("r4", 4, opus, "c3", 3, "read", Some("fa"), none.clone());
    j.model("r4", 4, opus, Some(900));
    // An older journal with no trajectory events (previous period), and a Run before both periods.
    j.plain("old", 5, "2026-12-11T10:00:00Z");
    j.plain("r6", 6, "2026-11-01T10:00:00Z");
    j.call("r6", 6, opus, "c1", 1, "edit", Some("fa"), none.clone());

    let v = env.ok(&j.dir, &["journal", "stats", "--days", "7", "--now", "2026-12-20T12:00:00Z"]);
    // the old volume fields
    assert_eq!(v["sessions"], 6, "{v:#}");
    assert_eq!(v["metadata_only"], 0);
    assert_eq!(v["events"], 37);
    assert!(v["size_bytes"].as_u64().unwrap() > 0);
    assert_eq!(v["metadata_size_bytes"], 0);
    assert_eq!(v["prunable"], 0);
    assert_eq!(v["prunable_older_than"], "30d");
    assert!(v["oldest_last_event"].is_string() && v["newest_last_event"].is_string());
    // the new ones
    assert_eq!(v["trajectory_format"], 1);
    let t = &v["trajectory"];
    assert_eq!((t["format"].as_u64(), t["sessions"].as_u64()), (Some(1), Some(6)));
    let runs: Vec<&str> = t["runs"].as_array().unwrap().iter().map(|r| r["session"].as_str().unwrap()).collect();
    assert_eq!(runs, ["r6", "r4", "r1", "r2", "r3"]);
    assert_eq!(
        t["runs"][2],
        json!({ "session": "r1", "run": 1, "family": "claude", "model": "opus", "started": "2026-12-15T10:00:00Z",
                "calls": 11, "edits": 4, "edit_reads": 2, "timed_out": 1, "limited": 1, "unlimited": 1,
                "limit_unknown": 9, "result_bytes": [0, 3, 5, 7, 12, 20, 40, 100], "requests": 3,
                "fixed_tokens": [1000, 1200], "skipped": 0 })
    );
    let current = json!({ "family": "claude", "model": "opus", "runs": 2, "calls": 13, "edits": 5, "edit_reads": 2,
        "edit_read_rate": 0.4, "timed_out": 1, "limited": 1, "unlimited": 1, "limit_unknown": 11,
        "result_bytes": { "n": 9, "median": 12, "p90": 100 }, "requests": 3,
        "fixed_tokens": { "n": 2, "median": 1200, "p90": 1200 } });
    let previous = json!({ "family": "claude", "model": "opus", "runs": 1, "calls": 3, "edits": 1, "edit_reads": 0,
        "edit_read_rate": 0.0, "timed_out": 1, "limited": 1, "unlimited": 0, "limit_unknown": 2,
        "result_bytes": { "n": 1, "median": 50, "p90": 50 }, "requests": 1,
        "fixed_tokens": { "n": 1, "median": 900, "p90": 900 } });
    let unknown = json!({ "family": "claude", "model": null, "runs": 1, "calls": 2, "edits": 1, "edit_reads": 1,
        "edit_read_rate": 1.0, "timed_out": 0, "limited": 0, "unlimited": 0, "limit_unknown": 2,
        "result_bytes": { "n": 0, "median": null, "p90": null }, "requests": 1,
        "fixed_tokens": { "n": 0, "median": null, "p90": null } });
    assert_eq!(
        t["periods"],
        json!({
            "days": 7,
            "current": { "from": "2026-12-13T12:00:00Z", "to": "2026-12-20T12:00:00Z", "sessions": 3, "runs": 3 },
            "previous": { "from": "2026-12-06T12:00:00Z", "to": "2026-12-13T12:00:00Z", "sessions": 2, "runs": 1 },
            "groups": [
                { "family": "claude", "model": "opus", "current": current, "previous": previous,
                  "delta": { "runs": 1, "calls": 10, "edit_read_pp": 40.0, "timed_out": 0, "unlimited": 1,
                             "limit_unknown": 9, "result_bytes_median": -38, "result_bytes_p90": 50,
                             "fixed_tokens_median": 300 } },
                { "family": "claude", "model": null, "current": unknown, "previous": null, "delta": null }
            ]
        }),
        "{:#}",
        t["periods"]
    );
    let text = v.to_string();
    for s in SECRETS {
        assert!(!text.contains(s), "{s} in the statistics: {text}");
    }
    // the journal itself is as it was: history steps and their numbers
    let r1 = env.ok(&j.dir, &["journal", "--session", "r1"]);
    let kinds: Vec<&str> = r1["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "tool" || **k == "prompt").count(), 2, "{kinds:?}");
}

#[test]
fn a_journal_with_no_trajectory_events_has_empty_periods() {
    let env = Env::new();
    let j = setup(&env);
    j.plain("old", 1, "2026-12-19T13:00:00Z");
    let v = env.ok(&j.dir, &["journal", "stats", "--days", "1", "--now", "2026-12-20T12:00:00Z"]);
    assert_eq!((v["sessions"].as_u64(), v["events"].as_u64()), (Some(1), Some(2)));
    assert_eq!(
        v["trajectory"],
        json!({ "format": 1, "sessions": 1, "runs": [],
                "periods": { "days": 1,
                    "current": { "from": "2026-12-19T12:00:00Z", "to": "2026-12-20T12:00:00Z", "sessions": 1, "runs": 0 },
                    "previous": { "from": "2026-12-18T12:00:00Z", "to": "2026-12-19T12:00:00Z", "sessions": 0, "runs": 0 },
                    "groups": [] } })
    );
    let (code, v) = env.spruce(&j.dir, &["journal", "stats", "--now", "yesterday"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_time")), "{v:#}");
}
