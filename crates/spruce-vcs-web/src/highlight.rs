//! Colours for code in diffs: comments, strings, numbers and keywords, by the extension of the file. A line may start
//! inside a comment or a string of the line before ([`State`]). It never drops or changes a character.

use super::html::esc;

/// Where a line starts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Code,
    Comment,
    /// In the string of this number in `Lang::strings`.
    Text(usize),
}

struct Quote {
    open: &'static str,
    close: &'static str,
    /// Goes on over lines.
    long: bool,
    /// `\` takes the meaning of the next character.
    escapes: bool,
}

pub struct Lang {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    /// The longer ones first.
    strings: &'static [Quote],
    /// `'` opens a character of one letter or an escape, and else a lifetime.
    chars: bool,
    words: &'static str,
}

const fn q(open: &'static str, close: &'static str, long: bool, escapes: bool) -> Quote {
    Quote { open, close, long, escapes }
}

const DOUBLE: Quote = q("\"", "\"", false, true);
const SINGLE: Quote = q("'", "'", false, true);
const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

static RUST: Lang = Lang {
    line: &["//"],
    block: C_BLOCK,
    strings: &[q("r#\"", "\"#", true, false), q("\"", "\"", true, true)],
    chars: true,
    words: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod \
            move mut pub ref return self Self static struct super trait true type unsafe use where while",
};
static C_LIKE: Lang = Lang {
    line: &["//"],
    block: C_BLOCK,
    strings: &[q("\"\"\"", "\"\"\"", true, false), DOUBLE, SINGLE],
    chars: false,
    words: "abstract auto bool boolean break byte case catch char class const constexpr continue default defer define do \
            double else endif enum explicit extends extern false final finally float for foreach friend fun func function \
            guard if ifdef ifndef implements import in include inline int interface internal let long namespace new null \
            nullptr object operator override package private protected protocol public return self short signed sizeof \
            static string struct super switch template this throw throws true try typedef typename union unsigned using \
            val var virtual void volatile when while echo use",
};
static SCRIPT: Lang = Lang {
    line: &["//"],
    block: C_BLOCK,
    strings: &[q("`", "`", true, true), DOUBLE, SINGLE],
    chars: false,
    words: "any as async await boolean break case catch class const continue debugger default delete do else enum export \
            extends false finally for from function get if implements import in instanceof interface let new null number \
            of private protected public readonly return set static string super switch this throw true try type typeof \
            undefined var void while yield",
};
static GO: Lang = Lang {
    line: &["//"],
    block: C_BLOCK,
    strings: &[q("`", "`", true, false), DOUBLE, SINGLE],
    chars: false,
    words: "bool break byte case chan const continue default defer else error fallthrough false for func go goto if \
            import int interface map nil package range return select string struct switch true type var",
};
static PYTHON: Lang = Lang {
    line: &["#"],
    block: None,
    strings: &[q("\"\"\"", "\"\"\"", true, true), q("'''", "'''", true, true), DOUBLE, SINGLE],
    chars: false,
    words: "False None True and as assert async await break class continue def del elif else except finally for from \
            global if import in is lambda match nonlocal not or pass raise return self try while with yield",
};
static SHELL: Lang = Lang {
    line: &["#"],
    block: None,
    strings: &[q("\"", "\"", true, true), q("'", "'", true, false)],
    chars: false,
    words: "and begin break case continue do done elif else end esac exit export fi for function if in local not or \
            return set shift source then trap unless until while",
};
static RUBY: Lang = Lang {
    line: &["#"],
    block: Some(("=begin", "=end")),
    strings: &[DOUBLE, SINGLE],
    chars: false,
    words: "alias and begin break case class def do else elsif end ensure false for if in module next nil not or raise \
            redo rescue retry return self super then true undef unless until when while yield",
};
static DATA: Lang = Lang {
    line: &["#"],
    block: None,
    strings: &[q("\"\"\"", "\"\"\"", true, true), q("'''", "'''", true, false), DOUBLE, SINGLE],
    chars: false,
    words: "false no null off on true yes",
};
static JSON: Lang = Lang { line: &["//"], block: None, strings: &[DOUBLE], chars: false, words: "false null true" };
static SQL: Lang = Lang {
    line: &["--"],
    block: C_BLOCK,
    strings: &[q("'", "'", true, false), DOUBLE],
    chars: false,
    words: "ALTER AND AS BEGIN BY CASE COMMIT CREATE DELETE DISTINCT DROP ELSE END EXISTS FROM GROUP HAVING IN INDEX \
            INNER INSERT INTO IS JOIN KEY LEFT LIKE LIMIT NOT NULL ON OR ORDER PRIMARY REFERENCES RETURNING SELECT SET \
            TABLE THEN UNION UNIQUE UPDATE VALUES VIEW WHEN WHERE WITH alter and as begin by case commit create delete \
            distinct drop else end exists from group having in index inner insert into is join key left like limit not \
            null on or order primary references returning select set table then union unique update values view when \
            where with",
};
static MARKUP: Lang =
    Lang { line: &[], block: Some(("<!--", "-->")), strings: &[q("\"", "\"", true, false)], chars: false, words: "" };
static CSS: Lang =
    Lang { line: &[], block: C_BLOCK, strings: &[DOUBLE, SINGLE], chars: false, words: "important inherit none auto" };
static LUA: Lang = Lang {
    line: &["--"],
    block: Some(("--[[", "]]")),
    strings: &[q("[[", "]]", true, false), DOUBLE, SINGLE],
    chars: false,
    words: "and break do else elseif end false for function goto if in local nil not or repeat return then true until \
            while",
};

/// The language of a file; `None`: shown as it is.
pub fn lang(path: &str) -> Option<&'static Lang> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or(name).to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => &RUST,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" | "java" | "kt" | "kts" | "swift" | "cs"
        | "php" | "scala" | "dart" | "proto" | "groovy" | "gradle" | "zig" => &C_LIKE,
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" => &SCRIPT,
        "go" => &GO,
        "py" | "pyi" => &PYTHON,
        "sh" | "bash" | "zsh" | "fish" | "makefile" | "dockerfile" | "mk" => &SHELL,
        "rb" | "gemspec" | "rakefile" | "gemfile" => &RUBY,
        "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "properties" => &DATA,
        "json" | "jsonc" => &JSON,
        "sql" => &SQL,
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => &MARKUP,
        "css" | "scss" | "less" => &CSS,
        "lua" => &LUA,
        _ => return None,
    })
}

/// `cls` empty: plain.
type Token<'a> = (&'static str, &'a str);

/// The end of a string that is open in `s` at `from`; `None`: not on this line.
fn closing(s: &str, from: usize, q: &Quote) -> Option<usize> {
    let mut i = from;
    while i < s.len() {
        if q.escapes && s[i..].starts_with('\\') {
            i += 1 + s[i + 1..].chars().next().map_or(0, char::len_utf8);
        } else if s[i..].starts_with(q.close) {
            return Some(i + q.close.len());
        } else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    None
}

/// Where a Rust character that opens at the start of `s` ends; `None`: a lifetime.
fn char_end(s: &str) -> Option<usize> {
    let mut c = s.char_indices().skip(1);
    match c.next()?.1 {
        '\\' => s.get(3..).and_then(|r| r.find('\'')).filter(|&n| n < 10).map(|n| n + 4),
        '\'' => None,
        _ => c.next().filter(|(_, x)| *x == '\'').map(|(i, _)| i + 1),
    }
}

fn tokens<'a>(lang: &Lang, s: &'a str, state: &mut State) -> Vec<Token<'a>> {
    let mut found: Vec<Token> = vec![];
    let (mut i, mut plain) = (0, 0);
    match *state {
        State::Code => {}
        State::Comment => {
            let end = lang.block.and_then(|(_, close)| s.find(close).map(|n| n + close.len()));
            i = end.unwrap_or(s.len());
            found.push(("hc", &s[..i]));
            if end.is_none() {
                return found;
            }
        }
        State::Text(n) => {
            let end = lang.strings.get(n).and_then(|q| closing(s, 0, q));
            i = end.unwrap_or(s.len());
            found.push(("hs", &s[..i]));
            if end.is_none() {
                return found;
            }
        }
    }
    *state = State::Code;
    plain = plain.max(i);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next().unwrap_or(' ');
        let block = lang.block.filter(|(open, _)| rest.starts_with(open));
        let string = lang.strings.iter().position(|q| rest.starts_with(q.open));
        let (cls, end) = if let Some((open, close)) = block {
            match rest[open.len()..].find(close) {
                Some(n) => ("hc", i + open.len() + n + close.len()),
                None => {
                    *state = State::Comment;
                    ("hc", s.len())
                }
            }
        } else if lang.line.iter().any(|l| rest.starts_with(l))
            // `$#` and `a#b` are no comments
            && (c != '#' || i == 0 || s[..i].ends_with(char::is_whitespace))
        {
            ("hc", s.len())
        } else if let Some(n) = string {
            let q = &lang.strings[n];
            let end = closing(s, i + q.open.len(), q);
            if end.is_none() && q.long {
                *state = State::Text(n);
            }
            ("hs", end.unwrap_or(s.len()))
        } else if lang.chars && c == '\'' {
            match char_end(rest) {
                Some(n) => ("hs", i + n),
                None => ("", i + 1),
            }
        } else if word(c) {
            let end = i + rest.find(|c| !word(c)).unwrap_or(rest.len());
            let w = &s[i..end];
            let cls = if c.is_ascii_digit() {
                "hn"
            } else if lang.words.split_ascii_whitespace().any(|k| k == w) {
                "hk"
            } else {
                ""
            };
            (cls, end)
        } else {
            ("", i + c.len_utf8())
        };
        if !cls.is_empty() {
            if plain < i {
                found.push(("", &s[plain..i]));
            }
            found.push((cls, &s[i..end]));
            plain = end;
        }
        i = end;
    }
    if plain < s.len() {
        found.push(("", &s[plain..]));
    }
    found
}

/// The state after a line, for the lines above what is shown.
pub fn skip(lang: Option<&Lang>, line: &str, state: &mut State) {
    if let Some(l) = lang {
        tokens(l, line, state);
    }
}

/// The line as HTML, escaped.
pub fn line(lang: Option<&Lang>, line: &str, state: &mut State) -> String {
    let Some(l) = lang else { return esc(line) };
    tokens(l, line, state)
        .iter()
        .map(|(cls, t)| match *cls {
            "" => esc(t),
            c => format!("<span class=\"{c}\">{}</span>", esc(t)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(path: &str, lines: &[&str]) -> Vec<String> {
        let mut st = State::default();
        lines.iter().map(|l| line(lang(path), l, &mut st)).collect()
    }

    #[test]
    fn classes_by_language() {
        assert_eq!(
            html("a.rs", &["let x: &'a str = \"<b>\"; // 'x'"]),
            ["<span class=\"hk\">let</span> x: &amp;&#39;a str = <span class=\"hs\">&quot;&lt;b&gt;&quot;</span>; \
                 <span class=\"hc\">// &#39;x&#39;</span>"]
        );
        assert_eq!(
            html("a.rs", &["'\\''+'é'"]),
            ["<span class=\"hs\">&#39;\\&#39;&#39;</span>+<span class=\"hs\">&#39;é&#39;</span>"]
        );
        assert_eq!(
            html("a.py", &["x = 10  # ten"]),
            ["x = <span class=\"hn\">10</span>  <span class=\"hc\"># ten</span>"]
        );
        assert_eq!(html("a.txt", &["let <x>"]), ["let &lt;x&gt;"]);
    }

    #[test]
    fn comments_and_strings_go_on_over_lines() {
        let l = html("a.c", &["a /* b", "int c", "d */ int e"]);
        assert_eq!(l[1], "<span class=\"hc\">int c</span>");
        assert_eq!(l[2], "<span class=\"hc\">d */</span> <span class=\"hk\">int</span> e");
        let l = html("a.py", &["x = \"\"\"one", "def", "\"\"\" + y"]);
        assert_eq!(
            (l[1].as_str(), l[2].as_str()),
            ("<span class=\"hs\">def</span>", "<span class=\"hs\">&quot;&quot;&quot;</span> + y")
        );
        assert_eq!(html("a.c", &["\"open", "int"])[1], "<span class=\"hk\">int</span>");
    }

    #[test]
    fn nothing_is_lost() {
        let odd = [
            "\"\\",
            "'\\",
            "'",
            "'''",
            "/*/",
            "*/ é\"ü\\é",
            "r#\"x",
            "\"# 'é",
            "`${a}\\",
            "--[[ x",
            "]] é",
            "#",
            "a#b $#",
        ];
        for path in [
            "a.rs", "a.c", "a.ts", "a.go", "a.py", "a.sh", "a.rb", "a.toml", "a.json", "a.sql", "a.html", "a.css",
            "a.lua",
        ] {
            let mut st = State::default();
            for l in odd {
                let t: String = tokens(lang(path).unwrap(), l, &mut st).iter().map(|(_, t)| *t).collect();
                assert_eq!(t, l, "{path}");
            }
        }
    }
}
