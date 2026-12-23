use serde_json::Value;
use std::fmt;

pub const GENERAL: i32 = 1;
pub const USAGE: i32 = 2;
pub const LOCKED: i32 = 3;
pub const DIRTY: i32 = 4;
pub const CONFLICT: i32 = 5;
pub const NETWORK: i32 = 6;
pub const UNCERTIFIED: i32 = 7;
pub const INTEGRITY: i32 = 8;
pub const MERGE_POLICY: i32 = 9;

/// What went wrong, typed. Every CLI exit code (`SPEC.md` §9) is one or more of these; see [`ErrorKind::code`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    /// 1: anything else.
    General,
    /// 1: a git command failed.
    Git { status: i32, stderr: String },
    /// 2: bad arguments or the wrong state for the operation.
    Usage,
    /// 2: something that does not exist; says what: `branch`, `session`, `step`, `snapshot`, `journal`, `commit`,
    /// `mark`, `tree`.
    NotFound(String),
    /// 3: another process holds a lock; retry.
    Locked,
    /// 4: uncommitted or unpushed changes in the way.
    Dirty,
    /// 5: merge conflict in these paths.
    Conflict { paths: Vec<String> },
    /// 5: a ref changed underneath a compare-and-swap update.
    RefMoved { name: String, expected: String, actual: String },
    /// 6: the remote cannot be reached.
    Network,
    /// 6: the remote refused our credentials.
    Auth,
    /// 7: a merge prediction could not be certified.
    Uncertified,
    /// 8: an integrity check was inconclusive.
    Integrity,
    /// 9: the merge policy does not allow the landing, and why (see [`crate::policy`]).
    MergePolicy { blockers: Vec<crate::policy::Blocker> },
}

impl ErrorKind {
    pub fn code(&self) -> i32 {
        match self {
            ErrorKind::General | ErrorKind::Git { .. } => GENERAL,
            ErrorKind::Usage | ErrorKind::NotFound(_) => USAGE,
            ErrorKind::Locked => LOCKED,
            ErrorKind::Dirty => DIRTY,
            ErrorKind::Conflict { .. } | ErrorKind::RefMoved { .. } => CONFLICT,
            ErrorKind::Network | ErrorKind::Auth => NETWORK,
            ErrorKind::Uncertified => UNCERTIFIED,
            ErrorKind::Integrity => INTEGRITY,
            ErrorKind::MergePolicy { .. } => MERGE_POLICY,
        }
    }

    fn of_code(code: i32) -> ErrorKind {
        match code {
            USAGE => ErrorKind::Usage,
            LOCKED => ErrorKind::Locked,
            DIRTY => ErrorKind::Dirty,
            CONFLICT => ErrorKind::Conflict { paths: vec![] },
            NETWORK => ErrorKind::Network,
            UNCERTIFIED => ErrorKind::Uncertified,
            INTEGRITY => ErrorKind::Integrity,
            MERGE_POLICY => ErrorKind::MergePolicy { blockers: vec![] },
            _ => ErrorKind::General,
        }
    }
}

/// An error of a spruce operation. Boxed (one pointer wide); its fields are reached through `Deref`:
/// `e.kind`, `e.slug`, `e.message`, `e.next`, `e.data`.
#[derive(Debug, Clone)]
pub struct Error(pub Box<ErrorInfo>);

#[derive(Debug, Clone)]
pub struct ErrorInfo {
    pub kind: ErrorKind,
    /// Stable short name of the error, e.g. `remote_moved`, `dirty`, `no_branch` (the JSON `kind`).
    pub slug: String,
    pub message: String,
    pub next: Vec<String>,
    pub data: Value,
}

impl Error {
    pub fn new(code: i32, slug: &str, message: impl Into<String>) -> Self {
        let missing = match slug {
            "unknown_branch" => Some("branch"),
            "unknown_session" => Some("session"),
            "unknown_step" => Some("step"),
            "no_snapshot" => Some("snapshot"),
            "no_journal" => Some("journal"),
            _ => None,
        };
        let kind = match missing {
            Some(what) if code == USAGE => ErrorKind::NotFound(what.into()),
            _ => ErrorKind::of_code(code),
        };
        Error::of(kind, slug, message)
    }

    pub fn of(kind: ErrorKind, slug: &str, message: impl Into<String>) -> Self {
        Error(Box::new(ErrorInfo { kind, slug: slug.into(), message: message.into(), next: vec![], data: Value::Null }))
    }

    /// The CLI exit code.
    pub fn code(&self) -> i32 {
        self.kind.code()
    }

    /// `what`: the kind of thing missing (`branch`, `session`, `step`, `commit`, …).
    pub fn not_found(what: &str, message: impl Into<String>) -> Self {
        Error::of(ErrorKind::NotFound(what.into()), &format!("unknown_{what}"), message)
    }

    pub fn conflict(paths: Vec<String>, message: impl Into<String>) -> Self {
        Error::of(ErrorKind::Conflict { paths }, "conflict", message)
    }

    pub fn next(mut self, cmd: impl Into<String>) -> Self {
        self.next.push(cmd.into());
        self
    }

    pub fn data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }
}

impl std::ops::Deref for Error {
    type Target = ErrorInfo;
    fn deref(&self) -> &ErrorInfo {
        &self.0
    }
}

impl std::ops::DerefMut for Error {
    fn deref_mut(&mut self) -> &mut ErrorInfo {
        &mut self.0
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::new(GENERAL, "io", e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::new(GENERAL, "json", e.to_string())
    }
}

impl From<toml::de::Error> for Error {
    fn from(e: toml::de::Error) -> Self {
        Error::new(GENERAL, "config", e.to_string())
    }
}

impl From<toml::ser::Error> for Error {
    fn from(e: toml::ser::Error) -> Self {
        Error::new(GENERAL, "config", e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
