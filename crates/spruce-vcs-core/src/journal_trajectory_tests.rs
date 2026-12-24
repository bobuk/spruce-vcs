use super::*;
use serde_json::json;

fn ev(kind: &str, time: &str, traj: Value) -> Event {
    serde_json::from_value(json!({
        "format": 1, "seq": 1, "time": time, "session": "s", "agent": "cm", "type": kind,
        "data": { "run": 7, "trajectory": traj }
    }))
    .unwrap()
}

fn call(id: &str, start: u64, op: &str, file: Option<&str>, ok: bool) -> Event {
    ev(
        CALL,
        "2026-12-01T10:00:00Z",
        json!({ "format": 1, "family": "claude", "model": "m", "id": id, "start": start, "op": op,
                "file": file, "done": true, "ok": ok, "limit": "unknown" }),
    )
}

#[test]
fn edit_then_read_of_the_same_file_counts_once() {
    let events = vec![
        call("a", 1, "edit", Some("f1"), true),
        call("b", 2, "read", Some("f1"), true),
        call("c", 3, "edit", Some("f1"), true),
        call("d", 4, "execute", None, true),
        call("e", 5, "read", Some("f1"), true),
        call("f", 6, "edit", Some("f2"), false),
        call("g", 7, "read", Some("f2"), true),
    ];
    let s = run_stats("s", &events).unwrap();
    assert_eq!((s.calls, s.edits, s.edit_reads, s.run), (7, 2, 1, Some(7)));
}

#[test]
fn repeated_events_of_a_call_merge_and_order_by_start() {
    let mut late = call("a", 1, "edit", Some("f1"), true);
    late.data["trajectory"]["bytes"] = json!(5);
    let events = vec![call("b", 2, "read", Some("f1"), true), late, call("a", 1, "edit", Some("f1"), true)];
    let s = run_stats("s", &events).unwrap();
    assert_eq!((s.calls, s.edit_reads, s.result_bytes.clone()), (2, 1, vec![5]));
}

#[test]
fn a_session_with_no_trajectory_has_no_stats_and_bad_data_is_skipped() {
    assert!(run_stats("s", &[ev("tool", "2026-12-01T10:00:00Z", json!(null))]).is_none());
    let bad = ev(CALL, "2026-12-01T10:00:00Z", json!({ "format": 1, "id": 3 }));
    let newer = ev(CALL, "2026-12-01T10:00:00Z", json!({ "format": 99, "id": "x", "start": 1 }));
    let s = run_stats("s", &[bad, newer]).unwrap();
    assert_eq!((s.calls, s.skipped, s.family.as_str()), (0, 2, UNKNOWN_FAMILY));
}

#[test]
fn pooled_quantiles_use_the_rounded_index() {
    let a = RunStats { family: "f".into(), result_bytes: vec![1, 2, 3], ..Default::default() };
    let b = RunStats { family: "f".into(), result_bytes: vec![10], ..Default::default() };
    let g = &summarize([&a, &b])[0];
    // sorted 1 2 3 10: median index round(1.5) = 2 → 3, p90 index round(2.7) = 3 → 10
    assert_eq!((g.result_bytes.n, g.result_bytes.median, g.result_bytes.p90), (4, Some(3), Some(10)));
    assert_eq!(g.edit_read_rate, None);
}

#[test]
fn file_identity_resolves_dots_and_hides_the_path() {
    let root = std::path::Path::new("/slot");
    let a = file_identity(root, std::path::Path::new("/slot/src/../src/./a.rs"));
    assert_eq!(a, file_identity(root, std::path::Path::new("src/a.rs")));
    assert_eq!(a.len(), 16);
    assert!(!a.contains("a.rs"));
}

#[test]
fn compare_gives_deltas_only_when_both_sides_exist() {
    let g = |model: Option<&str>, edits, reads| Group {
        family: "claude".into(),
        model: model.map(String::from),
        edits,
        edit_reads: reads,
        edit_read_rate: (edits > 0).then_some(reads as f64 / edits as f64),
        ..Default::default()
    };
    let rows = compare(vec![g(Some("m"), 4, 2), g(None, 1, 1)], vec![g(Some("m"), 4, 1)]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].delta.as_ref().unwrap().edit_read_pp, Some(25.0));
    assert!(rows[1].model.is_none() && rows[1].delta.is_none());
}
