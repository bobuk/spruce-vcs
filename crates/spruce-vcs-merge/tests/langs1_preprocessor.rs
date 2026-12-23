//! What two sides add at one place of a C or C++ file, against a small preprocessor: when the merge is clean, the
//! lines that are compiled and the macros defined at the end are the same whichever side's addition comes first, for
//! every setting of the names asked. And what one side changes in a declaration that was there compiles in a clean
//! merge as it does on that side, whatever macros the other adds or removes. Written with none of the crate's code.

use spruce_vcs_merge::{Lang, structural};
use std::collections::{BTreeMap, BTreeSet};

type Macros = BTreeMap<String, String>;

fn words(s: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let n = if word(c) { rest.find(|c| !word(c)).unwrap_or(rest.len()) } else { c.len_utf8() };
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    out
}

/// `s` with its macros put in, those of what they put in too. (The parameters of a macro stay as they are.)
fn expand(s: &str, macros: &Macros, hidden: &[&str]) -> String {
    let of = |w: &str| match macros.get(w) {
        Some(body) if !hidden.contains(&w) => expand(body, macros, &[hidden, &[w]].concat()),
        _ => w.to_string(),
    };
    words(s).into_iter().map(of).collect()
}

fn holds(condition: &str, macros: &Macros) -> bool {
    let c = condition.trim();
    if let Some(name) = c.strip_prefix("defined(") {
        return macros.contains_key(name.trim_end_matches(')'));
    }
    // a name that is no macro counts as 0
    expand(c, macros, &[]).trim().parse::<i64>().is_ok_and(|n| n != 0)
}

/// The compiled lines with their macros put in, sorted, and the macros at the end.
fn preprocess(text: &str, mut macros: Macros) -> (Vec<String>, Macros) {
    let mut out = vec![];
    // of each open `#if`: whether its branch is compiled, and whether one was
    let mut open: Vec<(bool, bool)> = vec![];
    let text = text.replace("\\\n", " ");
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (word, rest) = l.split_once(' ').unwrap_or((l, ""));
        let outer = |open: &[(bool, bool)]| open.iter().all(|o| o.0);
        let on = outer(&open);
        match word {
            "#if" => open.push((holds(rest, &macros), holds(rest, &macros))),
            "#ifdef" => open.push((macros.contains_key(rest), macros.contains_key(rest))),
            "#ifndef" => open.push((!macros.contains_key(rest), !macros.contains_key(rest))),
            "#elif" | "#else" => {
                let (_, was) = open.pop().unwrap();
                let now = !was && (word == "#else" || holds(rest, &macros));
                open.push((now, was || now));
            }
            "#endif" => drop(open.pop().unwrap()),
            _ if !on => {}
            "#define" => {
                let end = rest.find([' ', '(']).unwrap_or(rest.len());
                macros.insert(rest[..end].to_string(), rest[end..].trim().to_string());
            }
            "#undef" => drop(macros.remove(rest)),
            // it defines a name of its own and one that others ask for
            "#include" => {
                macros.insert(format!("IN_{}", rest.trim_matches('"').replace(".h", "").to_uppercase()), "1".into());
                macros.insert("CONFIGURED".into(), "1".into());
            }
            // it holds for every line from here on
            "#pragma" => drop(macros.insert("the pragma".into(), rest.into())),
            _ => out.push(format!("{:?} {}", macros.get("the pragma"), expand(l, &macros, &[]))),
        }
    }
    assert!(open.is_empty(), "{text}");
    out.sort();
    (out, macros)
}

/// What a side adds; `$` is the side.
const ADDED: &[&str] = &[
    "#define FOO 1",
    "#define FOO",
    "#define BAR 5",
    "#define BAR FOO",
    "#undef FOO",
    "#undef BAR",
    "#include \"$.h\"",
    "#pragma pack(1)",
    "#define TWICE_$(x) \\\n    ((x) + \\\n     FOO)",
    "int $_plain;",
    "int $_value = FOO;",
    "int $_by_way_of = BAR;",
    "int $_f(void) { return 2; }",
    "int $_f(void)\n{\n#ifdef FOO\n    return 1;\n#endif\n    return 2;\n}",
    "int $_f(void)\n{\n#if BAR\n    return 1;\n#endif\n    return 2;\n}",
    "int $_f(void)\n{\n#define FOO 3\n    return 3;\n}",
    "int $_f(void)\n{\n#  include \"$.h\"\n    return 3;\n}",
    "struct $_s {\n#undef FOO\n    int a;\n};",
    "struct $_s {\n#ifdef FOO\n    int a;\n#endif\n    int b;\n};",
    "#ifdef FOO\nint $_x;\n#endif",
    "#ifdef FOO\n#endif",
    "#ifndef FOO\nint $_x;\n#endif",
    "#ifdef CONFIGURED\nint $_x;\n#endif",
    "#ifdef OTHER\nint $_x;\n#else\nint $_y;\n#endif",
    "#if defined(FOO)\nint $_x;\n#endif",
    "#if BAR\nint $_x;\n#endif",
    "#if 0\nint $_x;\n#endif",
    "#ifdef OTHER\nint $_x;\n#elif defined(FOO)\nint $_y;\n#endif",
    "#ifdef OTHER\n#  ifndef FOO\nint $_x;\n#  endif\n#endif",
    "#ifndef FOO\n#define FOO 4\n#endif",
    "#ifndef $_H\n#define $_H\nint $_x;\n#endif",
    "#ifdef OTHER\n#include \"$.h\"\n#endif",
];

/// The scopes the additions are made in.
const AROUND: &[(&str, &str)] = &[
    ("int before;\n", "int after = FOO;\n"),
    ("#define BAR (FOO + 1)\nint before;\n", "int after;\n"),
    ("#ifndef GUARD\nint before;\n", "int after = BAR;\n#endif\n"),
    ("#ifdef OTHER\nint before;\n", "#else\nint after;\n#endif\n"),
    ("struct s {\n    int before;\n", "    int after;\n};\n"),
];

fn settings() -> Vec<Macros> {
    let (first, second) = ([None, Some("0"), Some("1")], [None, Some("0"), Some("1"), Some("FOO")]);
    let mut out = vec![];
    for (f, b) in first.iter().flat_map(|f| second.iter().map(move |b| (f, b))) {
        for other in [None, Some("1")] {
            let all = [("FOO", *f), ("BAR", *b), ("OTHER", other)];
            out.push(all.iter().filter_map(|(k, v)| Some((k.to_string(), v.as_ref()?.to_string()))).collect());
        }
    }
    out
}

fn check(lang: Lang) {
    if lang.grammar().is_none() {
        return;
    }
    let settings = settings();
    let (mut clean, mut refused, mut careful) = (0, 0, BTreeSet::new());
    for (i, (head, tail)) in AROUND.iter().enumerate() {
        for (x, y) in ADDED.iter().flat_map(|x| ADDED.iter().map(move |y| (x, y))) {
            let (x, y) = (x.replace('$', "OURS"), y.replace('$', "THEIRS"));
            if i == 4 && (x.contains('{') || y.contains('{') || x.contains('=') || y.contains('=')) {
                continue; // no functions in a C struct
            }
            let [b, o, t] = ["".into(), format!("{x}\n"), format!("{y}\n")].map(|s: String| format!("{head}{s}{tail}"));
            if o == t {
                continue;
            }
            let both = [format!("{x}\n{y}"), format!("{y}\n{x}")].map(|s| format!("{head}{s}\n{tail}"));
            // code that names BAR says nothing of FOO when another file defines the one by the other
            let seen = |m: &&Macros| !both[0].contains("by_way_of") || m.get("BAR").is_none_or(|b| b != "FOO");
            let differs = settings
                .iter()
                .filter(seen)
                .any(|m| preprocess(&both[0], m.clone()) != preprocess(&both[1], m.clone()));
            match structural(lang, &b, &o, &t) {
                Ok((got, conflicts)) if conflicts.is_empty() => {
                    let lines = |s: &str| s.lines().filter(|l| !l.is_empty()).map(String::from).collect::<Vec<_>>();
                    assert_eq!(lines(&got), lines(&both[0]), "ours first");
                    assert!(!differs, "clean, and the order matters:\n{got}");
                    clean += 1;
                }
                // one name defined, or one condition added, in two ways: a conflict around it
                Ok(_) => {}
                Err(_) => {
                    refused += 1;
                    if !differs {
                        careful.insert(format!("{x}\n--\n{y}"));
                    }
                }
            }
        }
    }
    if std::env::var_os("SHOW").is_some() {
        println!(
            "{clean} clean, {refused} refused; refused with no difference:\n{}",
            careful.into_iter().collect::<Vec<_>>().join("\n=====\n")
        );
    }
    assert!(clean > 100 && refused > 100, "{clean} clean, {refused} refused");
}

#[test]
fn c_additions_whose_order_matters_are_not_merged() {
    check(Lang::C);
}

#[test]
fn cpp_additions_whose_order_matters_are_not_merged() {
    check(Lang::Cpp);
}

/// The directives one side adds or removes, the names they are about in or out of a condition.
const SET: &[&str] = &[
    "#define FOO 1",
    "#define FOO",
    "#undef FOO",
    "#define BAR FOO",
    "#undef BAR",
    "#ifdef OTHER\n#define FOO 1\n#endif",
    "#ifndef FOO\n#define FOO 4\n#endif",
    "#ifdef OTHER\n#undef FOO\n#endif",
    "#define UNUSED 1",
];

/// A declaration, and what the other side makes of it.
const CHANGED: &[(&str, &str)] = &[
    ("int x = 0;", "int x = FOO;"),
    ("int x = 0;", "int x = BAR;"),
    ("int x = 0;", "int x = 7;"),
    ("int f(void) { return 0; }", "int f(void) { return FOO; }"),
    ("int f(void) {\n    return 0;\n}", "int f(void) {\n#ifdef FOO\n    return 1;\n#endif\n    return 0;\n}"),
    ("int f(void) {\n    return 0;\n}", "int f(void) {\n#if BAR\n    return 1;\n#endif\n    return 0;\n}"),
    ("#ifdef SOME\nint x = 0;\n#endif", "#ifdef SOME\nint x = FOO;\n#endif"),
    ("#ifdef SOME\nint x;\n#endif", "#ifdef SOME\nint x;\n#ifdef FOO\nint y;\n#endif\n#endif"),
    ("#define SIZE 1\nint x[SIZE];", "#define SIZE FOO\nint x[SIZE];"),
    ("struct s { int x[1]; };", "struct s { int x[FOO]; };"),
];

/// One side adds or removes a directive, the other changes a declaration that was there: in a clean merge the change
/// compiles to what it compiles to on its side.
fn check_changed(lang: Lang) {
    if lang.grammar().is_none() {
        return;
    }
    let mut settings = settings();
    // nothing in this file says that another one defines BAR by way of FOO
    settings.retain(|m| m.get("BAR").is_none_or(|b| b != "FOO"));
    settings.iter_mut().for_each(|m| drop(m.insert("SOME".into(), "1".into())));
    let (mut clean, mut refused) = (0, 0);
    for (set, (was, is)) in SET.iter().flat_map(|s| CHANGED.iter().map(move |c| (s, c))) {
        // `BAR` is in the file or not, and the two changes stand next to each other or not
        for (head, gap) in [("", ""), ("#define BAR FOO\n", ""), ("", "int between;\n")] {
            for (removes, swapped) in [(true, false), (true, true), (false, false), (false, true)] {
                // the directive in front of the declaration
                let of = |set: &str, declaration: &str, end: &str| {
                    let set = if set.is_empty() { String::new() } else { format!("{set}\n") };
                    format!("int start;\n{head}{set}{gap}{declaration}\n{end}int end;\n")
                };
                let (before, after) = if removes { (*set, "") } else { ("", *set) };
                // a change of each at the end, so that git's merge has a conflict in any case
                let base = of(before, was, "");
                let sets = of(after, was, "int one;\n");
                let changes = of(before, is, "int two;\n");
                let (ours, theirs) = if swapped { (&changes, &sets) } else { (&sets, &changes) };
                match structural(lang, &base, ours, theirs) {
                    Ok((got, conflicts)) if conflicts.is_empty() => {
                        for m in &settings {
                            let (merged, own) = (preprocess(&got, m.clone()).0, preprocess(&changes, m.clone()).0);
                            let merged: Vec<_> = merged.into_iter().filter(|l| !l.ends_with("int one;")).collect();
                            assert_eq!(
                                merged, own,
                                "{m:?}: the change means something else in\n{got}\nthan in\n{changes}"
                            );
                        }
                        clean += 1;
                    }
                    Ok(_) => {}
                    Err(_) => refused += 1,
                }
            }
        }
    }
    assert!(clean > 100 && refused > 100, "{clean} clean, {refused} refused");
}

#[test]
fn c_changes_that_ask_for_a_macro_of_the_other_side_are_not_merged() {
    check_changed(Lang::C);
}

#[test]
fn cpp_changes_that_ask_for_a_macro_of_the_other_side_are_not_merged() {
    check_changed(Lang::Cpp);
}
