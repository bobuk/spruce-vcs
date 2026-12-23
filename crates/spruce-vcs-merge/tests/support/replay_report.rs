//! Scoring recorded merges with both algorithms (the line merge and the merge by declarations), on the same cases:
//! used by `examples/replay.rs` and by the offline tests `langs1_replay.rs` and `langs2_replay.rs`.

use spruce_vcs_merge::{How, Lang, Mode, hunks, line_merge, merge};
use std::collections::BTreeMap;

/// One conflicted file of one merge.
pub struct Case<'a> {
    pub path: &'a str,
    pub base: &'a [u8],
    pub ours: &'a [u8],
    pub theirs: &'a [u8],
    /// What the merge commit holds; `None`: the file is gone there.
    pub committed: Option<&'a [u8]>,
}

/// What became of one case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scored {
    pub lang: &'static str,
    pub how: How,
    pub note: Option<String>,
    pub text: Vec<u8>,
    /// Conflicts the line merge leaves, and the merge by declarations.
    pub line_conflicts: usize,
    pub conflicts: usize,
    /// One of the three versions has a syntax error (so the strict languages keep the line merge).
    pub parse_failure: bool,
    /// Clean by declarations, and the same as the commit byte for byte.
    pub same: bool,
}

impl Scored {
    pub fn clean(&self) -> bool {
        self.how == How::Structural
    }
    /// Clean, and not what was committed: a person has to read it.
    pub fn differs(&self) -> bool {
        self.clean() && !self.same
    }
}

fn conflicts(text: &[u8]) -> usize {
    hunks(&String::from_utf8_lossy(text)).len()
}

/// Whether one of the versions does not parse with any grammar of this build for the path.
fn unparsed(path: &str, versions: [&[u8]; 3]) -> bool {
    let reads = |lang: Lang| {
        let mut p = tree_sitter::Parser::new();
        let Some(g) = lang.grammar() else { return false };
        // the grammar of Markdown takes a last line without its line end for an error; the merge does not
        let text = |v: &[u8]| match lang {
            Lang::Markdown if !v.ends_with(b"\n") => [v, b"\n"].concat(),
            _ => v.to_vec(),
        };
        p.set_language(&g).is_ok()
            && versions.iter().all(|v| p.parse(text(v), None).is_some_and(|t| !t.root_node().has_error()))
    };
    !Lang::candidates(path).into_iter().any(reads)
}

/// Merge one case both ways; `None` when git's line merge has no conflict in it or no grammar knows the file.
pub fn score(c: &Case) -> Option<Scored> {
    let lang = Lang::of(c.path)?;
    let (line, clean) = line_merge(c.base, c.ours, c.theirs).ok()?;
    if clean {
        return None;
    }
    let r = merge(c.path, c.base, c.ours, c.theirs, Mode::Builtin);
    let line_conflicts = conflicts(&line);
    Some(Scored {
        lang: lang.name(),
        how: r.how,
        note: r.note.clone(),
        line_conflicts,
        conflicts: if r.clean() { 0 } else { conflicts(&r.text) },
        parse_failure: unparsed(c.path, [c.base, c.ours, c.theirs]),
        same: r.how == How::Structural && c.committed == Some(&r.text[..]),
        text: r.text,
    })
}

/// The counts of one language.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Totals {
    pub cases: usize,
    /// Conflicts in all cases: with the line merge, and left by the merge by declarations.
    pub line_conflicts: usize,
    pub conflicts: usize,
    pub clean: usize,
    pub partial: usize,
    pub same: usize,
    pub differs: usize,
    pub parse_failures: usize,
}

impl Totals {
    pub fn add(&mut self, s: &Scored) {
        self.cases += 1;
        self.line_conflicts += s.line_conflicts;
        self.conflicts += s.conflicts;
        self.clean += usize::from(s.clean());
        self.partial += usize::from(s.how == How::Partial);
        self.same += usize::from(s.same);
        self.differs += usize::from(s.differs());
        self.parse_failures += usize::from(s.parse_failure);
    }
}

/// The table of the report, one row per language in the order of their names. The line merge resolves none of the
/// cases: every one of them is a file it left with conflicts.
pub fn table(by_lang: &BTreeMap<&'static str, Totals>) -> String {
    let mut out = String::from(
        "| Language | Cases | Conflicts, line merge | Conflicts, by declarations | Clean, line merge | Clean, by \
         declarations | Partial | Same as committed | Different | Parse failures |\n|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|\n",
    );
    for (lang, t) in by_lang {
        out.push_str(&format!(
            "| {lang} | {} | {} | {} | 0 | {} | {} | {} | {} | {} |\n",
            t.cases, t.line_conflicts, t.conflicts, t.clean, t.partial, t.same, t.differs, t.parse_failures
        ));
    }
    out
}
