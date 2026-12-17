//! git's ignore rules, for the in-process snapshot (`snapshot.rs`): `wildmatch` (a port of git's `wildmatch.c`)
//! and the patterns of `.gitignore`, `info/exclude` and `core.excludesFile` (`dir.c`: `add_patterns_from_buffer`,
//! `parse_path_pattern`, `match_basename`, `match_pathname`, `last_matching_pattern_from_list`). With
//! `core.ignorecase` the patterns match as git's do then: ASCII letters in either case (`WM_CASEFOLD`).

/// `*` and `?` do not match `/` (git's `WM_PATHNAME`).
pub(crate) const PATHNAME: u8 = 1;
/// ASCII letters match in either case (git's `WM_CASEFOLD`, set by `core.ignorecase`).
pub(crate) const CASEFOLD: u8 = 2;

const MATCH: i8 = 0;
const NOMATCH: i8 = 1;
const ABORT_ALL: i8 = -1;
const ABORT_TO_STARSTAR: i8 = -2;

/// git's `wildmatch(pattern, text, flags) == WM_MATCH`.
pub(crate) fn wildmatch(pattern: &[u8], text: &[u8], flags: u8) -> bool {
    dowild(pattern, 0, text, 0, flags) == MATCH
}

fn is_glob_special(c: u8) -> bool {
    matches!(c, b'*' | b'?' | b'[' | b'\\')
}

/// `dowild` of `wildmatch.c`: the pattern and the text are read past their ends as NUL, as the C strings are.
fn dowild(p: &[u8], mut pi: usize, t: &[u8], mut ti: usize, flags: u8) -> i8 {
    let at = |s: &[u8], i: usize| s.get(i).copied().unwrap_or(0);
    let pathname = flags & PATHNAME != 0;
    let fold = flags & CASEFOLD != 0;
    let low = |c: u8| if fold { c.to_ascii_lowercase() } else { c };
    while at(p, pi) != 0 {
        let mut p_ch = at(p, pi);
        let mut t_ch = at(t, ti);
        if t_ch == 0 && p_ch != b'*' {
            return ABORT_ALL;
        }
        // as git: the text character and the pattern's own are folded here (not those read further on, as
        // the one after `\` or in a class)
        t_ch = low(t_ch);
        p_ch = low(p_ch);
        match p_ch {
            b'?' => {
                if pathname && t_ch == b'/' {
                    return NOMATCH;
                }
            }
            b'*' => {
                let match_slash;
                pi += 1;
                if at(p, pi) == b'*' {
                    // the second star; the character before the first one is two back
                    let prev_p = pi;
                    while at(p, pi + 1) == b'*' {
                        pi += 1;
                    }
                    pi += 1;
                    if !pathname {
                        match_slash = true;
                    } else if (prev_p < 2 || p[prev_p - 2] == b'/')
                        && (at(p, pi) == 0 || at(p, pi) == b'/' || (at(p, pi) == b'\\' && at(p, pi + 1) == b'/'))
                    {
                        // `foo/**/bar` matches `foo/bar` too
                        if at(p, pi) == b'/' && dowild(p, pi + 1, t, ti, flags) == MATCH {
                            return MATCH;
                        }
                        match_slash = true;
                    } else {
                        match_slash = false;
                    }
                } else {
                    match_slash = !pathname;
                }
                if at(p, pi) == 0 {
                    // a trailing `**` matches everything, a trailing `*` only what has no more slashes
                    if !match_slash && t[ti..].contains(&b'/') {
                        return ABORT_TO_STARSTAR;
                    }
                    return MATCH;
                } else if !match_slash && at(p, pi) == b'/' {
                    // one star and a slash: the rest of this folder name
                    match t[ti..].iter().position(|&c| c == b'/') {
                        Some(k) => ti += k,
                        None => return ABORT_ALL,
                    }
                    // the slash is matched by the loop
                    pi += 1;
                    ti += 1;
                    continue;
                }
                let mut tc = t_ch;
                loop {
                    if tc == 0 {
                        break;
                    }
                    // a literal after the star: skip to where it is (not past a slash the star cannot match)
                    let pc = at(p, pi);
                    if !is_glob_special(pc) {
                        let pc = low(pc);
                        loop {
                            tc = at(t, ti);
                            if tc == 0 || (!match_slash && tc == b'/') {
                                break;
                            }
                            tc = low(tc);
                            if tc == pc {
                                break;
                            }
                            ti += 1;
                        }
                        if tc != pc {
                            return if match_slash { ABORT_ALL } else { ABORT_TO_STARSTAR };
                        }
                    }
                    let matched = dowild(p, pi, t, ti, flags);
                    if matched != NOMATCH {
                        if !match_slash || matched != ABORT_TO_STARSTAR {
                            return matched;
                        }
                    } else if !match_slash && tc == b'/' {
                        return ABORT_TO_STARSTAR;
                    }
                    ti += 1;
                    tc = at(t, ti);
                }
                return ABORT_ALL;
            }
            b'[' => {
                pi += 1;
                p_ch = at(p, pi);
                if p_ch == b'^' {
                    p_ch = b'!';
                }
                let negated = p_ch == b'!';
                if negated {
                    pi += 1;
                    p_ch = at(p, pi);
                }
                let mut prev_ch = 0u8;
                let mut matched = false;
                loop {
                    if p_ch == 0 {
                        return ABORT_ALL;
                    }
                    if p_ch == b'\\' {
                        pi += 1;
                        p_ch = at(p, pi);
                        if p_ch == 0 {
                            return ABORT_ALL;
                        }
                        if t_ch == p_ch {
                            matched = true;
                        }
                    } else if p_ch == b'-' && prev_ch != 0 && at(p, pi + 1) != 0 && at(p, pi + 1) != b']' {
                        pi += 1;
                        p_ch = at(p, pi);
                        if p_ch == b'\\' {
                            pi += 1;
                            p_ch = at(p, pi);
                            if p_ch == 0 {
                                return ABORT_ALL;
                            }
                        }
                        if (t_ch <= p_ch && t_ch >= prev_ch)
                            || (fold
                                && t_ch.is_ascii_lowercase()
                                && t_ch.to_ascii_uppercase() <= p_ch
                                && t_ch.to_ascii_uppercase() >= prev_ch)
                        {
                            matched = true;
                        }
                        p_ch = 0; // so that prev_ch becomes 0
                    } else if p_ch == b'[' && at(p, pi + 1) == b':' {
                        pi += 2;
                        let s = pi;
                        while at(p, pi) != 0 && at(p, pi) != b']' {
                            pi += 1;
                        }
                        if at(p, pi) == 0 {
                            return ABORT_ALL;
                        }
                        let i = pi as isize - s as isize - 1;
                        if i < 0 || p[pi - 1] != b':' {
                            // no `:]`: a plain `[`
                            pi = s - 2;
                            p_ch = b'[';
                            if t_ch == p_ch {
                                matched = true;
                            }
                        } else {
                            let class = &p[s..s + i as usize];
                            let c = t_ch;
                            let hit = match class {
                                b"alnum" => c.is_ascii_alphanumeric(),
                                b"alpha" => c.is_ascii_alphabetic(),
                                b"blank" => c == b' ' || c == b'\t',
                                b"cntrl" => c.is_ascii_control(),
                                b"digit" => c.is_ascii_digit(),
                                b"graph" => c.is_ascii_graphic(),
                                b"lower" => c.is_ascii_lowercase(),
                                b"print" => c.is_ascii_graphic() || c == b' ',
                                b"punct" => c.is_ascii_punctuation(),
                                b"space" => matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c),
                                b"upper" => c.is_ascii_uppercase() || (fold && c.is_ascii_lowercase()),
                                b"xdigit" => c.is_ascii_hexdigit(),
                                _ => return ABORT_ALL,
                            };
                            if hit {
                                matched = true;
                            }
                            p_ch = 0;
                        }
                    } else if t_ch == p_ch {
                        matched = true;
                    }
                    prev_ch = p_ch;
                    pi += 1;
                    p_ch = at(p, pi);
                    if p_ch == b']' {
                        break;
                    }
                }
                if matched == negated || (pathname && t_ch == b'/') {
                    return NOMATCH;
                }
            }
            _ => {
                if p_ch == b'\\' {
                    // a literal next character (a pattern ending in `\` matches nothing: NUL is no text character)
                    pi += 1;
                    p_ch = at(p, pi);
                }
                if t_ch != p_ch {
                    return NOMATCH;
                }
            }
        }
        pi += 1;
        ti += 1;
    }
    if ti < t.len() { NOMATCH } else { MATCH }
}

/// One line of an ignore file.
#[derive(Clone, Debug)]
pub(crate) struct Pattern {
    /// Without `!` and a trailing `/`.
    pat: Vec<u8>,
    negative: bool,
    must_be_dir: bool,
    /// No `/` in it: matched against the base name at any depth.
    no_dir: bool,
}

/// The patterns of one ignore file, and the folder they apply to (`""` or `a/b/`).
#[derive(Clone, Debug, Default)]
pub(crate) struct PatternList {
    base: Vec<u8>,
    patterns: Vec<Pattern>,
}

impl PatternList {
    /// The patterns of a file's contents (`add_patterns_from_buffer`): a UTF-8 BOM skipped, `#` comments and
    /// blank lines dropped, one `\r` before the line end dropped, trailing unescaped spaces trimmed.
    pub(crate) fn parse(text: &[u8], base: &[u8]) -> PatternList {
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
        let mut patterns = vec![];
        for line in text.split(|&b| b == b'\n') {
            if line.is_empty() || line[0] == b'#' {
                continue;
            }
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            // a C string ends at a NUL
            let line = match line.iter().position(|&b| b == 0) {
                Some(n) => &line[..n],
                None => line,
            };
            let line = trim_trailing_spaces(line);
            if let Some(p) = Pattern::parse(line) {
                patterns.push(p);
            }
        }
        PatternList { base: base.to_vec(), patterns }
    }

    /// The last pattern that matches `path` (from the root of the worktree; `basename` its last part): `Some(true)`
    /// excluded, `Some(false)` re-included by a `!` pattern, `None` no pattern matches. `fold`: `core.ignorecase`
    /// (the folder of the list is the walked path's own prefix, so only the patterns need folding).
    pub(crate) fn matches(&self, path: &[u8], basename: &[u8], is_dir: bool, fold: bool) -> Option<bool> {
        let cf = if fold { CASEFOLD } else { 0 };
        for p in self.patterns.iter().rev() {
            if p.must_be_dir && !is_dir {
                continue;
            }
            let hit = if p.no_dir {
                wildmatch(&p.pat, basename, cf)
            } else {
                let Some(name) = path.strip_prefix(&self.base[..]) else { continue };
                let pat = p.pat.strip_prefix(b"/").unwrap_or(&p.pat);
                wildmatch(pat, name, PATHNAME | cf)
            };
            if hit {
                return Some(!p.negative);
            }
        }
        None
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }
}

impl Pattern {
    /// `parse_path_pattern`.
    fn parse(line: &[u8]) -> Option<Pattern> {
        if line.is_empty() {
            return None;
        }
        let (negative, mut p) = match line.strip_prefix(b"!") {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let mut must_be_dir = false;
        if let Some(rest) = p.strip_suffix(b"/") {
            p = rest;
            must_be_dir = true;
        }
        if p.is_empty() {
            // matches no name
            return None;
        }
        Some(Pattern { no_dir: !p.contains(&b'/'), pat: p.to_vec(), negative, must_be_dir })
    }
}

/// `trim_trailing_spaces` of `dir.c`: spaces at the end go, unless a backslash escapes them.
fn trim_trailing_spaces(line: &[u8]) -> &[u8] {
    let mut last_space = None;
    let mut i = 0;
    while i < line.len() {
        match line[i] {
            b' ' => {
                if last_space.is_none() {
                    last_space = Some(i);
                }
            }
            b'\\' => {
                i += 1;
                if i >= line.len() {
                    return line;
                }
                last_space = None;
            }
            _ => last_space = None,
        }
        i += 1;
    }
    match last_space {
        Some(n) => &line[..n],
        None => line,
    }
}

/// The attributes an attributes file may set that change what `git add` stores (a filter, end-of-line
/// conversion, `ident`, an encoding), or a macro that may hide them: any of these words anywhere in the file
/// sends the snapshot to git.
pub(crate) fn attributes_may_convert(text: &[u8]) -> bool {
    const WORDS: [&[u8]; 6] = [b"filter", b"text", b"eol", b"ident", b"encoding", b"crlf"];
    let lower = text.to_ascii_lowercase();
    WORDS.iter().any(|w| lower.windows(w.len()).any(|x| x == *w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildmatch_follows_git() {
        // from git's t/t3070-wildmatch.sh (pathname matching, `wildmatch` column)
        let yes: &[(&str, &str)] = &[
            ("foo", "foo"),
            ("???", "foo"),
            ("*", "foo"),
            ("f*", "foo"),
            ("*f", "f"),
            ("*foo*", "foo"),
            ("*ob*a*r*", "foobar"),
            ("*ab", "aaaaaaabababab"),
            ("foo\\*", "foo*"),
            ("t[a-g]n", "ten"),
            ("t[!a-g]n", "ton"),
            ("t[^a-g]n", "ton"),
            ("a[]]b", "a]b"),
            ("a[]-]b", "a-b"),
            ("a[]-]b", "a]b"),
            ("a[]a-]b", "aab"),
            ("]", "]"),
            ("foo/**/bar", "foo/bar"),
            ("foo/**/bar", "foo/baz/bar"),
            ("foo/**/bar", "foo/b/a/z/bar"),
            ("**/foo", "foo"),
            ("**/foo", "XXX/foo"),
            ("**/foo", "bar/baz/foo"),
            ("*/foo", "bar/foo"),
            ("**/bar*", "foo/bar/baz/bar"),
            ("**/bar/*", "deep/foo/bar/baz"),
            ("**/bar/**", "deep/foo/bar/baz/"),
            ("**/bar/*/*", "deep/foo/bar/baz/x"),
            ("foo/**/**/bar", "foo/b/a/z/bar"),
            ("[[:alpha:]][[:digit:]][[:upper:]]", "a1B"),
            ("[[:digit:][:upper:][:space:]]", "1"),
            ("[[:xdigit:]]", "f"),
            ("[a-c[:digit:]x-z]", "5"),
            ("*/*/*", "foo/bba/arr"),
            ("**/**/**", "foo/bb/aa/rr"),
            ("*X*i", "abcXdefXghi"),
            ("*/*X*/*/*i", "ab/cXd/efXg/hi"),
            ("**/*X*/**/*i", "ab/cXd/efXg/hi"),
            ("XXX/\\[/YYY", "XXX/[/YYY"),
        ];
        let no: &[(&str, &str)] = &[
            ("bar", "foo"),
            ("??", "foo"),
            ("foo\\*", "foobar"),
            ("t[!a-g]n", "ten"),
            ("a[]a-]b", "aAb"),
            ("foo*bar", "foo/baz/bar"),
            ("foo**bar", "foo/baz/bar"),
            ("foo?bar", "foo/bar"),
            ("foo[/]bar", "foo/bar"),
            ("*/foo", "bar/baz/foo"),
            ("**/bar/*", "deep/foo/bar"),
            ("**/bar/*/*", "deep/foo/bar/baz"),
            ("*/*/*", "foo/bar"),
            ("*/*/*", "foo/bb/aa/rr"),
            ("*X*i", "abcXdefXghi/x"),
            ("[[:alpha:]][[:digit:]][[:upper:]]", "a1b"),
            ("[[:nope:]]", "a"),
            ("**/foo", "foo/bar"),
        ];
        for (p, t) in yes {
            assert!(wildmatch(p.as_bytes(), t.as_bytes(), PATHNAME), "{p} should match {t}");
        }
        for (p, t) in no {
            assert!(!wildmatch(p.as_bytes(), t.as_bytes(), PATHNAME), "{p} should not match {t}");
        }
        // without PATHNAME a star crosses slashes
        assert!(wildmatch(b"foo*bar", b"foo/baz/bar", 0));
        assert!(wildmatch(b"*.log", b"a/b.log", 0));
    }

    #[test]
    fn casefold_follows_git() {
        // checked with `git -c core.ignorecase=true check-ignore --no-index` (git 2.x): a letter after `\` or alone
        // in a class is not folded, ranges and `[:upper:]`/`[:lower:]` are
        let cases: &[(&str, &str, bool)] = &[
            ("*.LOG", "a.log", true),
            ("*.log", "A.LOG", true),
            ("[A]x", "ax", false),
            ("[A]x", "Ax", false),
            ("[a]x", "Ax", true),
            ("[A-C]x", "bx", true),
            ("[a-c]x", "Bx", true),
            ("[[:upper:]]x", "ax", true),
            ("[[:lower:]]x", "Ax", true),
            ("\\Ax", "Ax", false),
            ("\\Ax", "ax", false),
            ("\\ax", "Ax", true),
            ("d/*.TXT", "D/x.txt", true),
            ("*X", "abx", true),
            ("Foo*", "foobar", true),
            ("[B-a]", "A", true),
            ("[Z-y]", "z", true),
            ("[!A]x", "ax", true),
            ("sub/**/X.txt", "sub/q/x.txt", true),
        ];
        for (p, t, want) in cases {
            assert_eq!(wildmatch(p.as_bytes(), t.as_bytes(), PATHNAME | CASEFOLD), *want, "{p} on {t}");
        }
        assert!(!wildmatch(b"*.LOG", b"a.log", PATHNAME));
        let l = PatternList::parse(b"Build/\n/Top.txt\n", b"");
        assert_eq!(l.matches(b"build", b"build", true, true), Some(true));
        assert_eq!(l.matches(b"top.TXT", b"top.TXT", false, true), Some(true));
        assert_eq!(l.matches(b"build", b"build", true, false), None);
    }

    #[test]
    fn ignore_lines_are_parsed_as_git_does() {
        let l = PatternList::parse(b"\xef\xbb\xbf# c\n*.log  \nbuild/\n!keep.log\n/root.txt\r\nsp\\ \n\n", b"");
        assert_eq!(l.matches(b"a/x.log", b"x.log", false, false), Some(true));
        assert_eq!(l.matches(b"keep.log", b"keep.log", false, false), Some(false));
        assert_eq!(l.matches(b"build", b"build", false, false), None);
        assert_eq!(l.matches(b"a/build", b"build", true, false), Some(true));
        assert_eq!(l.matches(b"root.txt", b"root.txt", false, false), Some(true));
        assert_eq!(l.matches(b"a/root.txt", b"root.txt", false, false), None);
        assert_eq!(l.matches(b"sp ", b"sp ", false, false), Some(true));
        let sub = PatternList::parse(b"/x\nd/*.c\n", b"src/");
        assert_eq!(sub.matches(b"src/x", b"x", false, false), Some(true));
        assert_eq!(sub.matches(b"src/d/a.c", b"a.c", false, false), Some(true));
        assert_eq!(sub.matches(b"src/e/d/a.c", b"a.c", false, false), None);
    }
}
