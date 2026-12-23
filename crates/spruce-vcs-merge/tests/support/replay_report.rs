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
    /// The name of [`language`].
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

/// How many syntax errors the three versions have together, read with the grammar of `lang`.
fn syntax_errors(lang: Lang, versions: [&[u8]; 3]) -> usize {
    fn count(n: tree_sitter::Node) -> usize {
        if !n.has_error() {
            return 0;
        }
        let inside: usize = (0..n.child_count()).filter_map(|i| n.child(i)).map(count).sum();
        inside + usize::from(n.is_error() || n.is_missing())
    }
    let mut p = tree_sitter::Parser::new();
    p.set_language(&lang.grammar().expect("a candidate has its grammar")).unwrap();
    // the grammar of Markdown takes a last line without its line end for an error; the merge does not
    let text = |v: &[u8]| match lang {
        Lang::Markdown if !v.ends_with(b"\n") => [v, b"\n"].concat(),
        _ => v.to_vec(),
    };
    versions.iter().map(|v| p.parse(text(v), None).map_or(1, |t| count(t.root_node()))).sum()
}

/// The language a file counts for: the one the merge reads its three versions as. A `.h` file that no grammar reads
/// whole, or that C and C++ read in two ways, is not merged; it counts for the grammar that finds the fewest errors in
/// it, C when they find as many.
pub fn language(path: &str, versions: [&[u8]; 3]) -> Option<Lang> {
    let candidates = Lang::candidates(path);
    if let [] | [_] = candidates[..] {
        return candidates.first().copied();
    }
    if let [Ok(b), Ok(o), Ok(t)] = versions.map(std::str::from_utf8)
        && let Ok(lang) = Lang::of_versions(path, b, o, t)
    {
        return Some(lang);
    }
    candidates.into_iter().min_by_key(|l| syntax_errors(*l, versions))
}

/// [`language`], when it is one of those asked for (`--lang`; none: all of them).
#[allow(dead_code)] // not every program with this module picks languages
pub fn selected(only: &[String], path: &str, versions: [&[u8]; 3]) -> Option<Lang> {
    language(path, versions).filter(|l| only.is_empty() || only.iter().any(|x| x == l.name()))
}

/// Merge one case both ways; `None` when git's line merge has no conflict in it or no grammar knows the file.
pub fn score(c: &Case) -> Option<Scored> {
    let versions = [c.base, c.ours, c.theirs];
    let lang = language(c.path, versions)?;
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
        parse_failure: Lang::candidates(c.path).into_iter().all(|l| syntax_errors(l, versions) > 0),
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
