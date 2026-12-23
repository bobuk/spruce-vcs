//! spruce-vcs-core: task branches, the agent journal and history kept in plain git refs.
//!
//! The library has no hidden state: it never reads the current directory or environment variables and never
//! prints. Open a repository with [`Repo::open`] and [`Options`]; every operation takes the `Repo`.
//! The `ops` modules are the commands of the `spruce` CLI; they return an [`Out`] (data plus a human summary and
//! recommended next commands) and print nothing.

pub mod accept;
pub mod agent_landing;
mod anonymous;
pub mod api;
pub mod branch_wait;
pub mod checks;
pub mod config;
pub mod error;
mod fetched;
pub mod fsmonitor;
pub mod git;
pub mod gitfiles;
mod ignore;
pub mod journal;
mod journal_cache;
mod journal_dest;
pub mod journal_gc;
pub mod journal_history;
mod journal_private;
pub mod journal_prune;
pub mod journal_spool;
pub mod journal_store;
pub mod journal_stream;
mod journal_summary;
pub mod journal_sync;
pub mod journal_trajectory;
pub mod journal_trajectory_stats;
pub mod landing;
pub mod lockmerge;
pub mod locks;
pub mod mark_follow;
pub mod marks;
pub mod meta;
pub mod oplog;
pub mod ops;
pub mod output;
pub mod overlap;
pub mod owners;
pub mod paths;
pub mod people;
pub mod policy;
pub mod pr;
pub mod prepare;
pub mod preview;
pub mod publications;
mod record_public;
mod record_sync;
pub mod records;
pub mod redact;
pub mod remote_read;
pub mod repo;
pub mod review;
pub mod revisions;
pub mod safe;
pub mod search;
pub mod signature;
pub mod slot;
mod snapshot;
pub mod sparse;
pub mod stack;
pub mod threads;
mod trust;
pub mod usage;
pub mod util;
pub mod visibility;
pub mod why;

pub use agent_landing::{AgentLanding, LandingMode};
pub use api::{Adopt, MergeError, MergedByAgent, Step};
pub use checks::{Check, NewCheck, Outcome};
pub use error::{Error, ErrorKind, Result};
pub use journal_spool::StepOutcome;
pub use marks::Mark;
pub use meta::{BranchMeta, trailers};
pub use ops::merge::{MergeOpts, Merged};
pub use output::Out;
pub use owners::{OwnedPath, PathOwners, StaleApproval};
pub use policy::{Blocker, BlockerKind, PolicyOverride};
pub use repo::{Identity, JournalPush, Main, MainMode, Options, Repo};
pub use threads::{NewThread, Point, ReviewThread, Side};
pub use visibility::{Destination, Visibility};
