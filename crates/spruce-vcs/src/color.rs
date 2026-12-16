//! Terminal colours for the human output. spruce-vcs-core produces plain text; this layer highlights the parts a reader
//! scans for (commit ids, branch states, hints, errors, verdicts) with ANSI escapes. JSON is never coloured.
//!
//! The palette follows the web viewer: green = ready/ok/added, blue = open/prompt, magenta = merged, grey = closed and
//! secondary detail, yellow = ids, red = errors, conflicts and removals.

use regex::Regex;
use std::io::IsTerminal;
use std::sync::OnceLock;

/// `--color`: when to colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, Default)]
pub enum When {
    /// When the output is a terminal and `NO_COLOR` is not set
    #[default]
    Auto,
    Always,
    Never,
}

/// Whether to colour a stream: `--color`, then `NO_COLOR` / `CLICOLOR_FORCE`, then whether it is a terminal.
pub fn enabled(when: When, terminal: bool) -> bool {
    match when {
        When::Always => true,
        When::Never => false,
        When::Auto => {
            if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
                return false;
            }
            if std::env::var("CLICOLOR_FORCE").is_ok_and(|v| !v.is_empty() && v != "0") {
                return true;
            }
            terminal && std::env::var("TERM").map_or(true, |t| t != "dumb")
        }
    }
}

pub fn stdout(when: When) -> bool {
    enabled(when, std::io::stdout().is_terminal())
}

pub fn stderr(when: When) -> bool {
    enabled(when, std::io::stderr().is_terminal())
}

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const BLUE: &str = "\x1b[34m";
const MAGENTA: &str = "\x1b[35m";
const CYAN: &str = "\x1b[36m";
const BOLD_RED: &str = "\x1b[1;31m";
const BOLD_GREEN: &str = "\x1b[1;32m";

/// A highlighting rule: a pattern and the style of its first capture group (or the whole match).
struct Rule {
    re: Regex,
    style: fn(&str) -> &'static str,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let r = |p: &str, style: fn(&str) -> &'static str| Rule { re: Regex::new(p).expect("colour rule"), style };
        vec![
            // verify / prepare verdicts at the start of a line
            r(r"^(ok) ", |_| BOLD_GREEN),
            r(r"^(!!) ", |_| BOLD_RED),
            // verify: accepted violations (`.spruce/verify.toml`) and stale entries
            r(r"^(ok~) ", |_| YELLOW),
            r(r"^   (~ [a-z_]+):", |_| DIM),
            r(r"^(warning):", |_| YELLOW),
            // section headings
            r(r"^((?:by (?:model|branch|session|day))|usage · .*|session \S+)$", |_| BOLD),
            // labels of `why` and `usage`
            r(r"^  (commit|step|prompt|tokens|cost) ", |_| DIM),
            r(r"^(tokens|cost) ", |_| DIM),
            // a branch's state: `name  merged  author`, `name — merged`
            r(r"(?:\s|— )(open|ready|merged|closed)(?:\s{2}|$|\s+\()", |s| match s {
                "open" => BLUE,
                "ready" => GREEN,
                "merged" => MAGENTA,
                _ => DIM,
            }),
            // journal step kinds in `journal list`
            r(r"^\s*\d+\s+\d\d:\d\d:\d\d\s+(prompt|message|tool|stop|usage|session\.start|session\.end|undo|restore)\b", |s| {
                match s {
                    "prompt" => BLUE,
                    "message" => GREEN,
                    "undo" | "restore" => YELLOW,
                    "tool" => "",
                    _ => DIM,
                }
            }),
            r(r"(●)", |_| GREEN),
            // `[branch]` after a log line
            r(r"(\[[a-z0-9][a-z0-9._-]*\])", |_| CYAN),
            // problems: verify's violation kinds, failed preparation steps
            r(r"^\s{5}([a-z_]+):", |_| RED),
            r(r"\b(FAILED)\b", |_| RED),
            // git-style diffstat
            r(r"(\d+ insertions?\(\+\))", |_| GREEN),
            r(r"(\d+ deletions?\(-\))", |_| RED),
            // `+12 -3` pairs only (a lone `-1` is usually a command-line argument)
            r(r"(?:^|\s)(\+\d+)\s+[-−]\d+\b", |_| GREEN),
            r(r"(?:^|\s)\+\d+\s+([-−]\d+)\b", |_| RED),
            // `code` in descriptions
            r(r"(`[^`\n]+`)", |_| CYAN),
            // commit ids and session ids
            r(r"\b([0-9a-f]{7,40})\b", |_| YELLOW),
            r(r"\b([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b", |_| YELLOW),
            // emails, times and dates: secondary detail
            r(r"(<[^<>\s]+@[^<>\s]+>)", |_| DIM),
            r(r"\b(\d{4}-\d\d-\d\d(?:[T ]\d\d:\d\d(?::\d\d(?:\.\d+)?)?Z?)?)", |_| DIM),
            r(r"(?:^|\s)(\d\d:\d\d:\d\d)\b", |_| DIM),
            r(r"\b(\d+ (?:min|h|d) ago|just now)\b", |_| DIM),
            // estimated money
            r(r"(~\$\d[\d.,]*)", |_| BOLD),
        ]
    })
}

/// Colour one line: every rule marks spans; earlier rules win where spans overlap.
fn paint_line(line: &str) -> String {
    let mut spans: Vec<(usize, usize, &'static str)> = vec![];
    for rule in rules() {
        for caps in rule.re.captures_iter(line) {
            let Some(m) = caps.get(1).or_else(|| caps.get(0)) else { continue };
            let style = (rule.style)(m.as_str());
            if style.is_empty() || m.start() == m.end() {
                continue;
            }
            if spans.iter().any(|&(s, e, _)| m.start() < e && s < m.end()) {
                continue;
            }
            spans.push((m.start(), m.end(), style));
        }
    }
    if spans.is_empty() {
        return line.to_string();
    }
    spans.sort_by_key(|s| s.0);
    let mut out = String::with_capacity(line.len() + spans.len() * 8);
    let mut at = 0;
    for (s, e, style) in spans {
        out.push_str(&line[at..s]);
        out.push_str(style);
        out.push_str(&line[s..e]);
        out.push_str(RESET);
        at = e;
    }
    out.push_str(&line[at..]);
    out
}

/// Colour a block of human output. Text that already carries escapes (e.g. search matches) is left as it is.
pub fn paint(text: &str) -> String {
    text.split('\n')
        .map(|l| if l.contains('\x1b') { l.to_string() } else { paint_line(l) })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `error: ...` on stderr.
pub fn error(msg: &str) -> String {
    format!("{BOLD_RED}error:{RESET} {msg}")
}

/// `  conflict: path` on stderr.
pub fn conflict(path: &str) -> String {
    format!("  {RED}conflict:{RESET} {path}")
}

/// `  → command` hints: the arrow dim, the command in cyan, a trailing `# comment` dim.
pub fn hint(cmd: &str) -> String {
    let (c, comment) = match cmd.find("  #") {
        Some(i) => (&cmd[..i], &cmd[i..]),
        None => (cmd, ""),
    };
    format!("  {DIM}→{RESET} {CYAN}{c}{RESET}{DIM}{comment}{RESET}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> String {
        Regex::new("\x1b\\[[0-9;]*m").unwrap().replace_all(s, "").into_owned()
    }

    #[test]
    fn colouring_never_changes_the_text() {
        let samples = [
            "  s8-stable-json-urls              merged  Grigory Bakunov S8: stable --json for status",
            "4210922052 Viewer redesign: industrial mono on paper (stark) [viewer-redesign] Grigory Bakunov <g@x.io>",
            "ok 4210922052 Viewer redesign                landed by Grigory Bakunov <g@x.io>",
            "!! 1234567890 Sneaky direct commit           landed by Stranger <who@example.com>",
            "     no_trailers: a commit on main that is not a spruce landing",
            "ok~ 1234567890 Landed by CM                  landed by CM <cm@example.com>",
            "   ~ no_trailers: a commit on main that is not a spruce landing",
            "warning: .spruce/verify.toml: 1234567 has no violations (accept_nothing)",
            " 676  02:51:21  tool           ● Bash cargo test",
            " 677  02:51:22  prompt           add a hello file",
            "14 files changed, 722 insertions(+), 34 deletions(-)",
            "usage · since 7d",
            "cost    ~$65.99 (estimate from list prices)",
            "19dfd35d-940b-44e6-a399-824cf7ea07d3  -   681 steps  2026-12-14T02:54:24Z  claude-code",
            "- `docs/json.md`: every field",
            "",
        ];
        for s in samples {
            assert_eq!(plain(&paint(s)), s);
        }
    }

    #[test]
    fn the_parts_that_matter_are_coloured() {
        assert!(paint("  name                 merged  Ann title").contains(&format!("{MAGENTA}merged{RESET}")));
        assert!(paint("  name                 open  Ann title").contains(&format!("{BLUE}open{RESET}")));
        assert!(paint("x — closed").contains(&format!("{DIM}closed{RESET}")));
        assert!(paint("  a-very-long-branch-name closed  Ann t").contains(&format!("{DIM}closed{RESET}")));
        // words in titles and arguments in step summaries stay plain
        assert_eq!(
            plain(&paint("t: lock files merge without conflicts")),
            paint("t: lock files merge without conflicts")
        );
        assert!(!paint("Bash cat x | head -1").contains(RED));
        assert!(paint("  +12 -3").contains(&format!("{GREEN}+12{RESET}")));
        assert!(paint("     no_trailers: a commit").contains(&format!("{RED}no_trailers{RESET}")));
        // a state word inside a title is left alone
        assert!(!paint("  name   open  Ann: open questions").contains(&format!("{BLUE}open{RESET} questions")));
        assert!(paint("ok 4210922052 title").starts_with(&format!("{BOLD_GREEN}ok{RESET}")));
        assert!(paint("!! 4210922052 title").starts_with(&format!("{BOLD_RED}!!{RESET}")));
        assert!(paint("ok~ 4210922052 title").starts_with(&format!("{YELLOW}ok~{RESET}")));
        assert!(paint("   ~ no_trailers: a commit").contains(&format!("{DIM}~ no_trailers{RESET}")));
        assert!(!paint("   ~ no_trailers: a commit").contains(RED));
        assert!(paint("4210922052 title [viewer-redesign] Ann").contains(&format!("{YELLOW}4210922052{RESET}")));
        assert!(paint("4210922052 title [viewer-redesign] Ann").contains(&format!("{CYAN}[viewer-redesign]{RESET}")));
        assert!(paint(" 677  02:51:22  prompt   hi").contains(&format!("{BLUE}prompt{RESET}")));
        assert!(paint("a, 3 insertions(+), 2 deletions(-)").contains(&format!("{RED}2 deletions(-){RESET}")));
        assert!(hint("spruce merge x   # usually done by a human").contains(&format!("{CYAN}spruce merge x {RESET}")));
        // already-coloured text (search matches) is not touched again
        let pre = "match \x1b[1;33mword\x1b[0m 1234567";
        assert_eq!(paint(pre), pre);
    }

    #[test]
    fn when_to_colour() {
        assert!(enabled(When::Always, false));
        assert!(!enabled(When::Never, true));
    }
}
