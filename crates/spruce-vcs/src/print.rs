//! Printing results: JSON on stdout, or a human summary on stdout and hints on stderr.

use crate::color;
use serde_json::Value;
use spruce_vcs_core::output::{err_json, ok_json};
use spruce_vcs_core::{Error, Out};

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
