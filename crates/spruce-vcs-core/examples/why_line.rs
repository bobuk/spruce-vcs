//! Where a line came from: the commit, its task branch, the agent step that wrote it and the prompt behind it.
//!
//! `cargo run -p spruce-vcs-core --example why_line -- FILE LINE [REPO]`

use spruce_vcs_core::{Options, Repo};

fn main() -> Result<(), spruce_vcs_core::Error> {
    let mut args = std::env::args().skip(1);
    let (Some(file), Some(line)) = (args.next(), args.next().and_then(|l| l.parse().ok())) else {
        eprintln!("usage: why_line FILE LINE [REPO]");
        std::process::exit(2);
    };
    let root = args.next().unwrap_or_else(|| ".".into());
    let repo = Repo::open(std::path::Path::new(&root), Options::from_config())?;
    let o = repo.why(&file, line, None)?;
    println!("{}:{}  {}", o.path, o.line, o.text.trim());
    match &o.commit {
        Some(c) => println!("commit  {} {}", &c[..10.min(c.len())], o.title.as_deref().unwrap_or("")),
        None => println!("commit  (not committed yet)"),
    }
    if let Some(b) = &o.branch {
        println!("task    {b}");
    }
    if let Some(s) = &o.step {
        println!("step    #{} {} (session {})", s.event.seq, s.event.summary, s.session);
        if let Some(p) = &s.prompt {
            println!(
                "prompt  #{} {}",
                p.seq,
                p.data["prompt"].as_str().unwrap_or(&p.summary).lines().next().unwrap_or("")
            );
        }
    }
    Ok(())
}
