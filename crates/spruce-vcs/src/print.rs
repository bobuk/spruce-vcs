//! Printing results: JSON on stdout, or a human summary on stdout and hints on stderr.

use crate::color;
use serde_json::Value;
use spruce_vcs_core::output::{err_json, ok_json};
use spruce_vcs_core::policy::owner_lines;
use spruce_vcs_core::{Error, ErrorKind, Out};

pub fn print_ok(out: &Out, json: bool, when: color::When) {
    if json {
        println!("{}", serde_json::to_string_pretty(&ok_json(out)).unwrap_or_default());
    } else {
        if !out.human.is_empty() {
            let text = out.human.trim_end();
            if color::stdout(when) {
                println!("{}", color::paint(text));
            } else {
                println!("{text}");
            }
        }
        print_next(&out.next, color::stderr(when));
    }
}

pub fn print_err(e: &Error, json: bool, when: color::When) {
    let e = &crate::safe::shown_error(e.clone());
    if json {
        println!("{}", serde_json::to_string_pretty(&err_json(e)).unwrap_or_default());
    } else {
        let c = color::stderr(when);
        if c {
            // the first line is the error; what follows (e.g. verify's list) is ordinary output
            let (first, rest) = e.message.split_once('\n').unwrap_or((&e.message, ""));
            eprintln!("{}", color::error(first));
            if !rest.is_empty() {
                eprintln!("{}", color::paint(rest));
            }
        } else {
            eprintln!("error: {}", e.message);
        }
        if let ErrorKind::MergePolicy { blockers } = &e.kind {
            for l in owner_lines(blockers) {
                eprintln!("{}", if c { color::paint(&l) } else { l });
            }
        }
        if let Some(paths) = e.data.get("conflict_paths").and_then(Value::as_array) {
            for p in paths {
                let p = p.as_str().unwrap_or("");
                if c {
                    eprintln!("{}", color::conflict(p));
                } else {
                    eprintln!("  conflict: {p}");
                }
            }
        }
        print_next(&e.next, c);
    }
}

fn print_next(next: &[String], c: bool) {
    if !next.is_empty() {
        eprintln!();
        for n in next {
            if c {
                eprintln!("{}", color::hint(n));
            } else {
                eprintln!("  → {n}");
            }
        }
    }
}

/// Where `spruce mark follow` reports: events on stdout (one JSON line each with `--json`); the output of its
/// commands streamed as it comes, to stderr with `--json` (stdout then carries only JSON).
pub struct FollowSink {
    pub json: bool,
}

impl spruce_vcs_core::mark_follow::Sink for FollowSink {
    fn event(&mut self, data: &Value, human: &str) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = if self.json { writeln!(out, "{data}") } else { writeln!(out, "{human}") };
        let _ = out.flush();
    }

    fn output(&mut self, line: &[u8], stderr: bool) {
        use std::io::Write;
        if stderr || self.json {
            let mut e = std::io::stderr().lock();
            let _ = e.write_all(line);
            let _ = e.flush();
        } else {
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(line);
            let _ = o.flush();
        }
    }
}
