//! What `spruce why FILE` costs in a repository with many landed branches: the branch records are read once, no git
//! process is started for a pair of commits, and more branches or commits start no more processes.

mod common;
use common::*;

/// The git processes `why` started, by their arguments, and its answer.
fn traced(env: &Env, dir: &Path, target: &str) -> (Vec<Vec<String>>, Value) {
    let trace = env.root.join("trace");
    let _ = std::fs::remove_file(&trace);
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), dir, &["--json", "why", target])
        .env("GIT_TRACE2_EVENT", &trace)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let calls = std::fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["event"] == "start")
        .map(|v| v["argv"].as_array().unwrap().iter().skip(1).map(|a| a.as_str().unwrap().to_string()).collect())
        .collect();
    (calls, serde_json::from_slice(&out.stdout).unwrap())
}

/// `count` more branches that landed by a merge without trailers, each a record that names no landing commit, and as
/// many direct commits on main; `log.txt` changes in every commit.
fn land(env: &Env, dir: &Path, from: usize, count: usize) {
    let mut s = String::new();
    let mut n = from * 10 + 1;
    let main = env.git(dir, &["rev-parse", "main"]);
    let mut tip = main.clone();
    let who = "committer T <t@example.com> 1700000000 +0000";
    let mut commit = |s: &mut String, r: &str, parents: &[&str], files: &[(&str, String)]| {
        n += 1;
        s.push_str(&format!("commit {r}\nmark :{n}\n{who}\ndata 4\nwork\nfrom {}\n", parents[0]));
        parents[1..].iter().for_each(|p| s.push_str(&format!("merge {p}\n")));
        files.iter().for_each(|(f, t)| s.push_str(&format!("M 100644 inline {f}\ndata {}\n{t}\n", t.len())));
        format!(":{n}")
    };
    for i in from..from + count {
        let log = |what: &str| [("log.txt", format!("{what} {i}\n"))];
        let work = commit(&mut s, "refs/heads/tmp", &[&tip], &log("branch"));
        let direct = commit(&mut s, "refs/heads/tmp", &[&tip], &log("direct"));
        tip = commit(&mut s, "refs/heads/tmp", &[&direct, &work], &log("merge"));
    }
    s.push_str(&format!("reset refs/heads/main\nfrom {tip}\n\nreset refs/heads/tmp\nfrom {tip}\n\n"));
    import(env, dir, &s);
    env.git(dir, &["reset", "-q", "--hard", "main"]);
    let merges = env.git(dir, &["rev-list", "--first-parent", "--merges", "--parents", &format!("{main}..main")]);
    let mut s = String::new();
    for (i, l) in merges.lines().enumerate() {
        let p: Vec<&str> = l.split(' ').collect();
        let (name, base) = (format!("task{:04}", from + i), env.git(dir, &["rev-parse", &format!("{}^", p[2])]));
        let toml = format!(
            "format = 1\nname = \"{name}\"\nauthor = \"T <t@example.com>\"\ncreated = \"2026-12-01T00:00:00Z\"\n\
             base = \"{base}\"\nstatus = \"merged\"\nhead = \"{}\"\nmerged_as = \"{}\"\n",
            p[2],
            "f".repeat(40)
        );
        s.push_str(&format!("commit refs/spruce/branches/{name}\n{who}\ndata 4\nmeta\nfrom {}\ndeleteall\n", p[2]));
        s.push_str(&format!("M 100644 inline branch.toml\ndata {}\n{toml}\n", toml.len()));
    }
    import(env, dir, &s);
}

fn import(env: &Env, dir: &Path, stream: &str) {
    use std::io::Write;
    let mut c = env.cmd("git", dir, &["fast-import", "--quiet", "--force"]).stdin(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(stream.as_bytes()).unwrap();
    assert!(c.wait().unwrap().success());
}

#[test]
fn many_branches_start_no_more_processes() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let mut counts = vec![];
    for (from, count) in [(0, 5), (5, 60)] {
        land(&env, &dir, from, count);
        let records = env.git(&dir, &["for-each-ref", "refs/spruce/branches/"]);
        assert_eq!(records.lines().count(), from + count);

        let (calls, v) = traced(&env, &dir, "log.txt");
        let tasks = v["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 30.min(2 * (from + count)), "{v:#}");
        let of = |what: &str| calls.iter().filter(|a| a.iter().any(|x| x == what)).count();
        assert_eq!(of("merge-base"), 0, "{calls:#?}");
        assert_eq!(of("refs/spruce/branches/"), 1, "the records are read once: {calls:#?}");
        assert_eq!(of("rev-list"), 1, "one graph: {calls:#?}");
        counts.push(calls.len());

        // a line that came in by a merge no record names: base..head finds its task
        let work = env.git(&dir, &["rev-parse", "main^2"]);
        let line = env.ok(&dir, &["why", "log.txt:1", "--rev", &work]);
        assert_eq!(line["commit"], work.as_str(), "{line:#}");
        assert_eq!(line["branch_from"], "metadata", "{line:#}");
        assert_eq!(line["merge_commit"], env.git(&dir, &["rev-parse", "main"]).as_str(), "{line:#}");
    }
    assert_eq!(counts[0], counts[1], "the number of processes does not depend on the number of branches");
    assert!(counts[1] <= 16, "{counts:?}");
}
