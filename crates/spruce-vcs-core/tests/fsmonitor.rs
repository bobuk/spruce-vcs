//! A stuck fsmonitor daemon: the deadline on git commands, the retry without fsmonitor, the daemon stopped; the
//! `auto` threshold; worktree prune stopping a worktree's daemon. A fake `git` plays the stuck daemon: a command
//! run with fsmonitor hangs, the same command with `-c core.fsmonitor=false` answers.

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::fsmonitor::{self, AUTO_FILES, Mode};
use spruce_vcs_core::git::Git;
use spruce_vcs_core::ops::{branch, setup, worktree};
use spruce_vcs_core::{Identity, Options, Repo};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The fake: logs every call; `config --get core.fsmonitor` says `$FAKE_FSM`; `fsmonitor--daemon stop` succeeds;
/// with `-c core.fsmonitor=false` it answers (`rev-parse --absolute-git-dir`: `$FAKE_GITDIR`, else `ok`);
/// without it, `commit` first touches the index when `$FAKE_TOUCH` is set, then everything hangs (or with
/// `FAKE_FSM=false` takes a moment, as a slow command does).
const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
case "$*" in
  "config --get core.fsmonitor") echo "$FAKE_FSM"; exit 0;;
  "fsmonitor--daemon stop") exit 0;;
  *core.fsmonitor=false*--absolute-git-dir*) echo "$FAKE_GITDIR"; exit 0;;
  *core.fsmonitor=false*--git-path*) echo "$FAKE_GITDIR/fsmonitor--daemon.ipc"; exit 0;;
  *core.fsmonitor=false*) echo ok; exit 0;;
esac
case "$*" in commit*) [ -n "$FAKE_TOUCH" ] && : > "$FAKE_GITDIR/index";; esac
if [ "$FAKE_FSM" = false ]; then exec sleep 1; fi
exec sleep 60
"#;

struct Fake {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    log: PathBuf,
}

impl Fake {
    fn new() -> Fake {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(dir.join("gitdir")).unwrap();
        std::fs::write(dir.join("git"), FAKE).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.join("log");
        Fake { _tmp: tmp, dir, log }
    }

    fn git(&self, fsm: &str, touch: bool) -> Git {
        let mut env = vec![
            ("FAKE_LOG".to_string(), self.log.to_string_lossy().into_owned()),
            ("FAKE_FSM".into(), fsm.into()),
            ("FAKE_GITDIR".into(), self.dir.join("gitdir").to_string_lossy().into_owned()),
        ];
        if touch {
            env.push(("FAKE_TOUCH".into(), "1".into()));
        }
        Git::with_envs(&self.dir, env).with_program(self.dir.join("git")).with_timeout(Some(Duration::from_millis(300)))
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().map(String::from).collect()
    }
}

fn warned_about(dir: &Path) -> bool {
    // warnings are process-wide: only this test's directory counts
    fsmonitor::take_warnings().iter().any(|w| w.contains(&dir.display().to_string()))
}

#[test]
fn a_stuck_daemon_is_stopped_and_the_read_runs_again_without_it() {
    let f = Fake::new();
    let out = f.git("true", false).run(&["status", "--porcelain"]).unwrap();
    assert_eq!(out, "ok");
    let calls = f.calls();
    // under load the hung command may log after spruce asked for core.fsmonitor
    assert!(calls.contains(&"status --porcelain".to_string()), "{calls:?}");
    assert!(calls.contains(&"fsmonitor--daemon stop".to_string()), "{calls:?}");
    assert_eq!(calls.last().unwrap(), "-c core.fsmonitor=false status --porcelain");
    assert!(warned_about(&f.dir));
}

#[test]
fn without_fsmonitor_a_slow_command_is_waited_for() {
    let f = Fake::new();
    let out = f.git("false", false).output(&["status"], None).unwrap();
    assert!(out.status.success());
    let calls = f.calls();
    assert!(!calls.iter().any(|c| c.contains("daemon stop") || c.contains("core.fsmonitor=false")), "{calls:?}");
}

#[test]
fn a_commit_that_left_no_trace_runs_again() {
    let f = Fake::new();
    assert_eq!(f.git("true", false).run(&["commit", "-q", "-m", "x"]).unwrap(), "ok");
    assert_eq!(f.calls().last().unwrap(), "-c core.fsmonitor=false commit -q -m x");
}

#[test]
fn a_commit_that_wrote_the_index_is_not_run_again() {
    let f = Fake::new();
    let e = f.git("true", true).run(&["commit", "-q", "-m", "x"]).unwrap_err();
    assert_eq!(e.slug, "git_timeout");
    assert!(!f.calls().iter().any(|c| c.ends_with("commit -q -m x") && c.contains("fsmonitor=false")));
    assert!(f.calls().contains(&"fsmonitor--daemon stop".to_string()));
}

#[test]
fn network_commands_never_use_fsmonitor() {
    let f = Fake::new();
    assert_eq!(f.git("true", false).run(&["fetch", "--prune", "origin"]).unwrap(), "ok");
    assert_eq!(f.calls(), vec!["-c core.fsmonitor=false fetch --prune origin".to_string()]);
}

fn index_with(path: &Path, entries: u32) {
    let mut b = b"DIRC".to_vec();
    b.extend_from_slice(&2u32.to_be_bytes());
    b.extend_from_slice(&entries.to_be_bytes());
    std::fs::write(path, b).unwrap();
}

#[test]
fn auto_turns_it_on_for_big_repositories_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let git = Git::with_envs(dir, vec![("GIT_CONFIG_GLOBAL".into(), "/dev/null".into())]);
    git.run(&["init", "-q"]).unwrap();
    let index = dir.join(".git/index");
    index_with(&index, AUTO_FILES as u32 - 1);
    assert_eq!(fsmonitor::index_entries(&index), Some(AUTO_FILES - 1));
    assert!(!fsmonitor::wanted(Mode::Auto, &git));
    assert!(fsmonitor::wanted(Mode::On, &git));
    index_with(&index, AUTO_FILES as u32);
    assert!(fsmonitor::wanted(Mode::Auto, &git));
    assert!(!fsmonitor::wanted(Mode::Off, &git));
}

#[test]
fn prune_stops_the_daemon_of_a_worktree_it_removes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let env: Vec<(String, String)> = vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
    ];
    let opts = Options {
        identity: Some(Identity { name: "T".into(), email: "t@example.com".into(), signing_key: None }),
        git_env: env,
        ..Options::default()
    };
    let work = root.join("work");
    setup::init(work.clone(), None, Some(root.join("remote.git")), DEFAULT_CONFIG, opts.clone()).unwrap();
    let repo = Repo::open(&work, opts).unwrap();
    let wt = root.join("wt");
    branch::start_from(
        &repo,
        "side work",
        Some("side".into()),
        branch::Place::Worktree(Some(wt.clone())),
        branch::Origin::Main,
    )
    .unwrap();
    branch::close_in(&repo, vec!["side".into()], None).unwrap();
    // real git, but this worktree "has fsmonitor on" and stopping its daemon is logged
    let log = root.join("stops");
    let shim = root.join("git-shim");
    std::fs::write(
        &shim,
        format!(
            "#!/bin/sh\ncase \"$*\" in\n  \"config --get core.fsmonitor\") echo true; exit 0;;\n  \
             \"fsmonitor--daemon stop\") pwd >> '{}'; exit 0;;\nesac\nexec git \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut repo = repo;
    repo.git = repo.git.clone().with_program(&shim);
    let out = worktree::prune(&repo, false).unwrap();
    assert_eq!(out.data["removed"][0]["branch"], "side", "{}", out.human);
    assert!(!wt.exists());
    let stops = std::fs::read_to_string(&log).unwrap();
    assert_eq!(stops.trim(), wt.display().to_string());
}
