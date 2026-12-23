use crate::error::{Error, Result, USAGE};
use crate::git::Git;
use crate::output::Out;
use crate::repo::{Options, RefUpdate, Repo};
use serde_json::json;
use std::path::PathBuf;

/// What spruce up to 0.9.2 wrote into `remote.<name>.fetch`, right over this clone's records. `Repo::open` takes them
/// out (see [`crate::records::stop_mirroring`]).
pub(crate) const REFSPECS: [&str; 4] = [
    "+refs/spruce/branches/*:refs/spruce/branches/*",
    "+refs/spruce/marks/*:refs/spruce/marks/*",
    "+refs/spruce/locks/*:refs/spruce/locks/*",
    "+refs/marks/*:refs/marks/*",
];

/// Says that spruce was set up here, also in a clone whose tree has no `.spruce/` (see `Repo::is_spruce`).
pub(crate) fn set_up_file(common_dir: &std::path::Path) -> PathBuf {
    common_dir.join("spruce/set-up")
}

pub(crate) fn note_set_up(repo: &Repo) {
    let _ = crate::journal::write_atomic(&set_up_file(&repo.common_dir), b"");
}

/// The journal refspecs, for a plain `git fetch` too, with `journal.fetch = "all"`. Records come only with spruce's own
/// fetch, which does not lose what the remote has not got yet.
pub(crate) fn configure_refspecs(repo: &Repo, journals: &[String]) -> Result<()> {
    let (g, remote) = (&repo.git, &repo.remote);
    let key = format!("remote.{remote}.fetch");
    if journals.is_empty() {
        crate::journal_sync::drop_refspecs(repo);
    }
    note_set_up(repo);
    let existing = g.run(&["config", "--get-all", &key]).unwrap_or_default();
    for spec in journals {
        if !existing.lines().any(|l| l == spec) {
            g.run(&["config", "--add", &key, spec])?;
        }
    }
    Ok(())
}

/// Set up spruce in `dir` (created and `git init`ed when needed). Relative paths must be resolved by the caller.
/// `config`: the `.spruce/config.toml` written into a repository without commits (e.g. [`DEFAULT_CONFIG`](crate::config::DEFAULT_CONFIG) plus the
/// caller's own sections); a repository that has commits or a config keeps what it has, whatever `config` says.
/// With `opts.main = Some(Main::Local(..))` no remote is needed: main is a local branch (recorded as `main = "local"` in
/// the repository's personal config, and in a new `.spruce/config.toml`).
pub fn init(
    dir: PathBuf,
    remote: Option<String>,
    create_remote: Option<PathBuf>,
    config: &str,
    opts: Options,
) -> Result<Out> {
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let mut remote = remote;
    if let Some(bare) = create_remote {
        std::fs::create_dir_all(&bare)?;
        let bare = bare.canonicalize()?;
        Git::with_envs(&bare, opts.git_env.clone()).run(&["init", "--bare", "-q", "-b", "main"])?;
        remote = Some(bare.to_string_lossy().into_owned());
    }
    let g = Git::with_envs(&dir, opts.git_env.clone());
    if !dir.join(".git").exists() {
        g.run(&["init", "-q", "-b", "main"])?;
    }
    let pre = Repo::open(&dir, opts.clone())?;
    let local = pre.is_local_main();
    if local {
        set_personal(&pre.common_dir, "main", "\"local\"")?;
        if pre.main != "main" {
            g.run(&["config", "spruce.main", &pre.main])?;
        }
    }
    let rname = pre.remote.clone();
    if let Some(url) = &remote {
        if g.ok(&["remote", "get-url", &rname]) {
            g.run(&["remote", "set-url", &rname, url])?;
        } else {
            g.run(&["remote", "add", &rname, url])?;
        }
    }
    let has_remote = g.ok(&["remote", "get-url", &rname]);
    if !has_remote && !local {
        return Err(Error::new(USAGE, "no_remote", "spruce needs a remote: any git URL or a local bare repository")
            .next("spruce init --remote <git-url>")
            .next("spruce init --create-remote ../<name>.git"));
    }
    if has_remote {
        note_set_up(&pre);
    }
    let repo = Repo::open(&dir, opts.clone())?;
    let g = repo.git.clone();
    repo.fetch()?;
    let mut seeded = false;
    if repo.main_head().is_none() {
        if repo.head().is_none() {
            let cfg = dir.join(".spruce/config.toml");
            if !cfg.exists() {
                std::fs::create_dir_all(cfg.parent().expect("parent"))?;
                let text = match (local, config.contains("main = \"remote\"")) {
                    (true, true) => config.replacen("main = \"remote\"", "main = \"local\" ", 1),
                    (true, false) => format!("main = \"local\"\n\n{config}"),
                    (false, _) => config.to_string(),
                };
                std::fs::write(&cfg, text)?;
            }
            // lock files merge through `spruce merge-driver lock` (git merges them as text where it is not set up)
            crate::lockmerge::write_attributes(&dir)?;
            if repo.is_safe() {
                use crate::safe::stage;
                let message = Some("Initial import");
                let c = stage::Commit {
                    specs: &[],
                    message,
                    no_verify: false,
                    from: None,
                    merged: false,
                    what: "initial import",
                };
                stage::commit(&repo, c, |_| Ok(()))?;
            } else {
                g.run(&["add", "-A"])?;
                g.run(&["commit", "-q", "-m", "Initial import"])?;
            }
        }
        if repo.main_head().is_none() {
            let head = repo.head().expect("HEAD after commit");
            repo.push(&[RefUpdate { src: Some(head), dst: format!("refs/heads/{}", repo.main), expect: None }])?;
        }
        seeded = true;
    }
    repo.leave_main()?;
    // the project's config came into the tree only now, from main or from the template: what is set up and said from
    // here on is what the next command goes by
    let warnings = repo.take_journal_warnings();
    let repo = Repo::open(&dir, opts)?;
    warnings.into_iter().for_each(|w| repo.journal_warning(w));
    let local = repo.is_local_main();
    if has_remote {
        configure_refspecs(&repo, &crate::journal_sync::fetch_refspecs(&repo))?;
    }
    let url = if has_remote { Some(g.run(&["remote", "get-url", &rname])?) } else { None };
    let place = match (&url, local) {
        (Some(u), false) => format!("remote {u}"),
        (Some(u), true) => format!("local main, remote {u}"),
        (None, _) => "local main, no remote".to_string(),
    };
    let mut human = format!("spruce ready in {} ({place}){}", dir.display(), if seeded { ", main seeded" } else { "" });
    if let Some(line) = crate::records::line(&repo) {
        human.push_str(&format!("\n{line}"));
    }
    let landing = crate::agent_landing::mode(&repo, None);
    human.push_str(&format!("\n{}", landing.line()));
    let mut data = json!({ "root": dir, "remote": url, "main": repo.main, "main_mode": repo.config.main,
                           "seeded_main": seeded, "landing": landing });
    if has_remote {
        // who can read what the pushes will send
        repo.destination();
        for line in repo.take_publication_notices() {
            human.push_str(&format!("\n{line}"));
        }
        data["publication"] = json!(repo.last_publication());
    }
    tell_warnings(&repo, &mut human, &mut data);
    Ok(Out::new(human, data).next("spruce start \"<summary>\"").next("spruce agent install <agent>"))
}

/// The directory name `git clone` would pick for `url`.
pub fn clone_dir_name(url: &str) -> PathBuf {
    let base = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("repo");
    PathBuf::from(base.trim_end_matches(".git"))
}

/// Clone into `dest` (an absolute path, or relative to the process's directory).
pub fn clone(url: String, dest: PathBuf, opts: Options) -> Result<Out> {
    clone_paths(url, dest, &[], opts)
}

/// `clone`; with `paths`, a partial clone (`--filter=blob:none`: file contents are fetched when needed) with a
/// sparse checkout of those directories (relative to the root; the top-level files come too).
pub fn clone_paths(url: String, dest: PathBuf, paths: &[String], opts: Options) -> Result<Out> {
    if dest.exists() && std::fs::read_dir(&dest)?.next().is_some() {
        return Err(Error::new(USAGE, "dest_exists", format!("{} exists and is not empty", dest.display())));
    }
    let dirs = crate::sparse::normalize(paths)?;
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).map(PathBuf::from).unwrap_or_else(|| ".".into());
    std::fs::create_dir_all(&parent)?;
    let d = dest.to_string_lossy();
    let mut args = vec!["clone", "-q"];
    if !dirs.is_empty() {
        // a local path clones by hard links and ignores the filter (git says so on stderr): nothing to save there
        args.extend(["--filter=blob:none", "--no-checkout"]);
    }
    args.extend([url.as_str(), &d]);
    Git::with_envs(&parent, opts.git_env.clone()).run(&args)?;
    let dir = dest.canonicalize()?;
    let missing = if dirs.is_empty() {
        vec![]
    } else {
        crate::sparse::clone_checkout(&Git::with_envs(&dir, opts.git_env.clone()), &dirs)?
    };
    let repo = Repo::open(&dir, opts)?;
    let g = repo.git.clone();
    configure_refspecs(&repo, &crate::journal_sync::fetch_refspecs(&repo))?;
    repo.fetch()?;
    repo.leave_main()?;
    let sparse = crate::sparse::current(&repo);
    let partial =
        g.run(&["config", "--type=bool", &format!("remote.{}.promisor", repo.remote)]).is_ok_and(|v| v == "true");
    let mut human = format!("cloned into {}", dir.display());
    if let Some(s) = &sparse {
        human.push_str(&format!(" ({}{})", crate::sparse::describe(s), if partial { ", partial clone" } else { "" }));
    }
    if !missing.is_empty() {
        human.push_str(&format!("\nnot in the tree (yet): {}", missing.join(", ")));
    }
    let mut data = json!({ "dir": dir, "remote": url });
    if !dirs.is_empty() {
        data["sparse"] = crate::sparse::to_json(&sparse);
        data["partial"] = json!(partial);
        data["missing"] = json!(missing);
    }
    tell_warnings(&repo, &mut human, &mut data);
    Ok(Out::new(human, data).next(format!("cd {} && spruce start \"<summary>\"", dir.display())))
}

/// What went wrong with the journals on the way (`journal.mode = "remote"` that is not set up here, or whose repository
/// did not answer): the project itself is ready.
fn tell_warnings(repo: &Repo, human: &mut String, data: &mut serde_json::Value) {
    let warnings = repo.take_journal_warnings();
    for w in &warnings {
        human.push_str(&format!("\nwarning: {w}"));
    }
    if !warnings.is_empty() {
        data["warnings"] = json!(warnings);
    }
}

/// Set `key = value` (a TOML value) in the personal config `<common git dir>/spruce/config.toml`.
fn set_personal(common_dir: &std::path::Path, key: &str, value: &str) -> Result<()> {
    let p = common_dir.join("spruce/config.toml");
    std::fs::create_dir_all(p.parent().expect("parent"))?;
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| !l.trim_start().starts_with(&format!("{key} ")) && !l.trim_start().starts_with(&format!("{key}=")))
        .map(String::from)
        .collect();
    lines.insert(0, format!("{key} = {value}"));
    std::fs::write(&p, lines.join("\n") + "\n")?;
    Ok(())
}
