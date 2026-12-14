//! Every task branch of a repository with its state and title.
//!
//! `cargo run -p spruce-vcs-core --example list_branches -- [PATH]` (default: the current directory)

use spruce_vcs_core::meta::{self, Status};
use spruce_vcs_core::{Options, Repo};

fn main() -> Result<(), spruce_vcs_core::Error> {
    let path = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    // like the CLI: identity, main and journal policy from the repository's own config
    let repo = Repo::open(std::path::Path::new(&path), Options::from_config())?;
    for b in repo.branch_list()? {
        let title = b.description.lines().next().unwrap_or("");
        // marked ready by its agent, and not moved since
        let ready = if b.status == Status::Open && meta::is_ready(&repo, &b) { " (ready)" } else { "" };
        println!("{:<36} {:<7}{ready:<8} {title}", b.name, b.status.as_str());
    }
    Ok(())
}
