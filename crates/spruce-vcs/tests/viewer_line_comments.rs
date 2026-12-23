//! Threads on lines in the viewer, as a browser without scripts uses it: links select lines, forms start threads,
//! answer and resolve them. What the pages say is what `spruce review --json` says.

mod common;
#[path = "common/net.rs"]
mod net;
use common::*;
use net::*;

// ---------- reading pages ----------

fn unesc(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// The text of a piece of a page; every `<` in it is a tag's.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some((before, tag)) = rest.split_once('<') {
        out.push_str(before);
        rest = tag.split_once('>').expect("a closed tag").1;
    }
    unesc(&(out + rest))
}

fn attr(tag: &str, name: &str) -> Option<String> {
    Some(unesc(tag.split_once(&format!(" {name}=\""))?.1.split('"').next()?))
}

/// A line of code on one side of the diff: path, side or both, number(s), text. In the order of the page.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    path: String,
    sign: char,
    old: u64,
    new: u64,
    text: String,
}

/// The number in a cell; a line that goes on has an arrow there.
fn num(cell: &str) -> Option<u64> {
    let t = plain(cell);
    if t == "↳" { None } else { Some(t.parse().unwrap_or(0)) }
}

/// The code of the diff on a page. In a side-by-side table the deleted and the added lines of a row count as they would
/// in a unified one.
fn code(page: &str) -> Vec<Line> {
    let mut all: Vec<Line> = vec![];
    for file in page.split("<details class=\"file\"").skip(1) {
        let path = attr(file, "data-path").unwrap();
        let Some((_, table)) = file.split_once("<table class=\"diff") else { continue };
        let table = table.split("</table>").next().unwrap();
        let mut added: Vec<Line> = vec![];
        let mut add = |all: &mut Vec<Line>, line: Option<Line>, on: Option<&str>| match (line, on) {
            (Some(l), _) if l.sign == '+' && table.starts_with(" split") => added.push(l),
            (Some(l), _) => {
                if l.sign == ' ' {
                    all.append(&mut added);
                }
                all.push(l);
            }
            (None, Some(more)) => match added.last_mut().or(all.last_mut()) {
                Some(l) => l.text.push_str(more),
                // a line of the part before goes on
                None => all.push(Line { path: path.clone(), sign: '…', old: 0, new: 0, text: more.to_string() }),
            },
            (None, None) => all.append(&mut added),
        };
        for row in table.split("<tr").skip(1) {
            let cells: Vec<&str> = row.split("<td").skip(1).collect();
            let cell = |i: usize| cells[i].split_once('>').unwrap().1.rsplit_once("</td>").unwrap().0;
            if row.starts_with(" class=\"thread\"") {
                continue;
            }
            if row.starts_with(" class=\"hunk\"") {
                add(&mut all, None, None);
                continue;
            }
            if row.starts_with(" class=\"meta\"") {
                continue;
            }
            let line = |sign, old, new, text| Some(Line { path: path.clone(), sign, old, new, text });
            if table.starts_with(" split") {
                assert_eq!(cells.len(), 4, "{row}");
                let has = |i: usize, c: &str| cells[i].split('>').next().unwrap().contains(c);
                let same = !["add", "del", "void", "meta"].iter().any(|c| has(1, c) || has(3, c));
                if same {
                    match num(cell(0)) {
                        None => add(&mut all, None, Some(&plain(cell(1)))),
                        Some(old) => {
                            assert_eq!(cell(1), cell(3));
                            add(&mut all, line(' ', old, num(cell(2)).unwrap(), plain(cell(1))), None);
                        }
                    }
                    continue;
                }
                for (i, c, sign) in [(0, "del", '-'), (2, "add", '+')] {
                    if has(i + 1, c) {
                        let n = num(cell(i));
                        let t = plain(cell(i + 1));
                        match n {
                            None => add(&mut all, None, Some(&t)),
                            Some(n) if sign == '-' => add(&mut all, line(sign, n, 0, t), None),
                            Some(n) => add(&mut all, line(sign, 0, n, t), None),
                        }
                    }
                }
            } else {
                assert_eq!(cells.len(), 3, "{row}");
                let sign = match row.split('>').next().unwrap() {
                    " class=\"add\"" => '+',
                    " class=\"del\"" => '-',
                    _ => ' ',
                };
                match (num(cell(0)), num(cell(1))) {
                    (Some(old), Some(new)) => add(&mut all, line(sign, old, new, plain(cell(2))), None),
                    _ => add(&mut all, None, Some(&plain(cell(2)))),
                }
            }
        }
        all.append(&mut added);
    }
    all
}

/// The same from git, for names without anything special.
fn code_of_git(env: &Env, dir: &Path, range: &str) -> Vec<Line> {
    let raw = env.git(dir, &["diff", "-M", "--no-color", range]);
    let (mut all, mut path, mut old, mut new) = (vec![], String::new(), 0, 0);
    for l in raw.lines() {
        if let Some(p) = l.strip_prefix("+++ b/") {
            path = p.trim_end_matches('\t').to_string();
        } else if l.starts_with("@@") {
            let at = |s: &str| s[1..].split(',').next().unwrap().parse::<u64>().unwrap();
            let mut w = l.split(' ').skip(1);
            (old, new) = (at(w.next().unwrap()), at(w.next().unwrap()));
        } else if old + new > 0 && l.starts_with(['+', '-', ' ']) && !l.starts_with("--- a/") && l != "--- /dev/null" {
            let sign = l.chars().next().unwrap();
            let (o, n) = (if sign == '+' { 0 } else { old }, if sign == '-' { 0 } else { new });
            all.push(Line { path: path.clone(), sign, old: o, new: n, text: l[1..].to_string() });
            old += (sign != '+') as u64;
            new += (sign != '-') as u64;
        }
    }
    all
}

/// The link in the cell of a line.
fn line_link(page: &str, path: &str, side: &str, line: u64) -> String {
    let file = page.split("<details class=\"file\"").find(|f| attr(f, "data-path").as_deref() == Some(path)).unwrap();
    let cell = file.split("<td").find(|c| attr(c, "id").is_some_and(|i| i.ends_with(&format!("-{side}{line}"))));
    attr(cell.unwrap_or_else(|| panic!("no line {line} on the {side} side of {path}")), "href").expect("a link")
}

fn next_link(page: &str) -> Option<String> {
    page.split("<a rel=\"next\"").nth(1).and_then(|t| attr(t, "href"))
}

fn thread_html<'a>(page: &'a str, id: &str) -> &'a str {
    let at = page.find(&format!("id=\"{id}\"")).unwrap_or_else(|| panic!("no thread {id}"));
    let start = page[..at].rfind("<article").unwrap();
    page[start..].split("</article>").next().unwrap()
}

/// A page with where it is, for its relative links.
struct Page {
    path: String,
    html: String,
}

struct Browser<'a>(&'a Viewer);

impl Browser<'_> {
    fn open(&self, link: &str) -> Page {
        let link = link.split('#').next().unwrap();
        let (status, html) = self.0.get(link);
        assert_eq!(status, 200, "{link}");
        Page { path: link.split('?').next().unwrap().to_string(), html }
    }

    fn follow(&self, on: &Page, link: &str) -> Page {
        self.open(&if link.starts_with('?') { format!("{}{link}", on.path) } else { link.to_string() })
    }

    /// Fill in the form that starts with `id` or holds the thread `id`, and press `button`: the page after it.
    fn submit(&self, page: &Page, id: &str, button: &str, fields: &[(&str, &str)]) -> Page {
        let (r, to) = self.try_submit(page, id, button, fields);
        assert_eq!(r, 303);
        self.open(&to)
    }

    fn try_submit(&self, page: &Page, id: &str, button: &str, fields: &[(&str, &str)]) -> (u16, String) {
        let form = page
            .html
            .split("<form ")
            .skip(1)
            .map(|f| f.split("</form>").next().unwrap())
            .find(|f| f.contains(&format!("id=\"{id}\"")) || f.contains(&format!("name=\"thread\" value=\"{id}\"")))
            .unwrap_or_else(|| panic!("no form {id}"));
        assert!(form.contains(&format!("name=\"action\" value=\"{button}\"")), "{form}");
        let mut all: Vec<(String, String)> = form
            .split("<input")
            .skip(1)
            .filter(|i| !i.contains("type=\"checkbox\""))
            .map(|i| (attr(i, "name").unwrap(), attr(i, "value").unwrap_or_default()))
            .filter(|(k, _)| k != "token")
            .collect();
        for (k, v) in fields.iter().chain(&[("action", button)]) {
            assert!(form.contains(&format!("name=\"{k}\"")), "the form has no {k}");
            all.retain(|(n, _)| n != k);
            all.push((k.to_string(), v.to_string()));
        }
        let all: Vec<(&str, &str)> = all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        self.0.post(&attr(form, "action").unwrap(), &page.html, &all)
    }
}

// ---------- the repository ----------

fn fill(n: usize) -> String {
    (1..=n).map(|i| format!("let row_{i} = {i};\n")).collect()
}

/// The task `t1` changes `src/a.rs` (a line changed, one deleted, some added), renames a file and adds one.
fn repository(env: &Env) -> PathBuf {
    let dir = env.root.join("app");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/a.rs"), fill(30)).unwrap();
    std::fs::write(dir.join("old name.py"), "import os\nx = 1\ny = 2\nprint(x, y)\n").unwrap();
    env.ok(&dir, &["init", "--local-main"]);
    env.ok(&dir, &["start", "--name", "t1", "Escape <b>everything</b>"]);
    let text = fill(30)
        .replace("let row_5 = 5;\n", "let tag = \"<script>alert('x')</script>\"; // a & b\nlet more = 1;\n")
        .replace("let row_20 = 20;\n", "");
    std::fs::write(dir.join("src/a.rs"), text).unwrap();
    std::fs::rename(dir.join("old name.py"), dir.join("new name.py")).unwrap();
    std::fs::write(dir.join("new name.py"), "import os\nx = 1\ny = 3\nprint(x, y)\n").unwrap();
    std::fs::write(dir.join("q.sql"), "-- one\n++ two\n").unwrap();
    env.ok(&dir, &["commit"]);
    dir
}

fn thread(env: &Env, dir: &Path, id: &str) -> Value {
    env.ok(dir, &["review", "t1", "--thread", id])["thread"].clone()
}

fn only_thread(env: &Env, dir: &Path) -> Value {
    let all = env.ok(dir, &["review", "t1"])["threads"].clone();
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    all[0].clone()
}

// ---------- tests ----------

#[test]
fn both_views_show_the_lines_of_git_with_colours_and_nothing_unescaped() {
    let env = Env::new();
    let dir = repository(&env);
    let v = env.viewer(&dir, false);
    let b = Browser(&v);
    let page = b.open("/branch/t1");
    let truth = code_of_git(&env, &dir, "main..t1");
    assert!(truth.iter().any(|l| l.sign == '-' && l.old == 20) && truth.iter().any(|l| l.text == "++ two"));
    assert_eq!(code(&page.html), truth);
    let link =
        attr(page.html.split("class=\"tabs view\"").nth(1).unwrap().split("<a").nth(2).unwrap(), "href").unwrap();
    let split = b.follow(&page, &link);
    assert!(split.html.contains("<table class=\"diff split\">"));
    assert_eq!(code(&split.html), truth);
    for p in [&page.html, &split.html] {
        assert!(!p.contains("<script") && !p.contains("<b>everything"), "{p}");
        for part in [
            "<span class=\"hk\">let</span> tag = <span class=\"hs\">&quot;&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;&quot;</span>; \
             <span class=\"hc\">// a &amp; b</span>",
            "<span class=\"hk\">import</span> os",
            "<span class=\"hc\">-- one</span>",
            "renamed from old name.py",
        ] {
            assert!(p.contains(part), "{part}");
        }
    }
    // the changed line and what took its place stand side by side
    let row = split.html.split("<tr").find(|r| r.contains("row_5 ")).unwrap();
    assert!(row.contains("class=\"c del\"") && row.contains("class=\"c add\"") && row.contains("tag"), "{row}");
}

#[test]
fn a_thread_from_the_click_to_the_resolution() {
    let env = Env::new();
    let dir = repository(&env);
    let v = env.viewer(&dir, false);
    let b = Browser(&v);
    let page = b.open("/branch/t1");
    assert!(!page.html.contains("id=\"compose\""));
    // two clicks are a range, in whatever order
    let one = b.follow(&page, &line_link(&page.html, "src/a.rs", "new", 6));
    assert!(one.html.contains("id=\"compose\""));
    let two = b.follow(&one, &line_link(&one.html, "src/a.rs", "new", 5));
    let said = "Not <i>this</i> & \"that\"\r\n\r\n`<script>`";
    let done = b.submit(&two, "compose", "create", &[("text", said), ("request_fix", "1")]);
    assert!(done.html.contains("Fix requested"), "{}", done.html);
    let t = only_thread(&env, &dir);
    let id = t["id"].as_str().unwrap().to_string();
    assert_eq!(t["text"], "Not <i>this</i> & \"that\"\n\n`<script>`");
    assert_eq!(t["author"], "Tester");
    assert_eq!(t["original"]["snippet"], "let tag = \"<script>alert('x')</script>\"; // a & b\nlet more = 1;");
    let at = |t: &Value| {
        let c = &t["current"];
        (c["path"].clone(), c["side"].clone(), c["start_line"].clone(), c["end_line"].clone())
    };
    assert_eq!(at(&t), (json!("src/a.rs"), json!("new"), json!(5), json!(6)));
    assert_eq!((&t["request_fix"], &t["blocking"]), (&json!(true), &json!(true)));
    // it stands under its last line, once, and says that it blocks, as the CLI does
    let html = thread_html(&done.html, &id);
    assert!(html.contains("data-blocking=\"true\"") && html.contains("fix requested"), "{html}");
    assert!(plain(html).contains("Not <i>this</i> & \"that\"") && !html.contains("<i>"), "{html}");
    assert_eq!(done.html.matches(&format!("<article class=\"lt fix wanted\" id=\"{id}\"")).count(), 1);
    let above = done.html.split(&format!("id=\"{id}\"")).next().unwrap();
    assert!(above.rsplit("<tr").nth(1).unwrap().contains("-new6\""), "under line 6");
    assert!(done.html.contains("data-blocker=\"changes_requested\""));
    assert!(done.html.contains("requested fix(es) on lines, open until resolved"));
    assert_eq!(env.ok(&dir, &["review", "t1"])["changes_requested"], true);
    for list in ["/", "/branches"] {
        assert!(b.open(list).html.contains("changes requested"), "{list}");
    }
    // the general form is there too, and an approval there does not end it
    let (status, to) = v.post("/branch/t1/review", &done.html, &[("action", "approve"), ("text", "")]);
    assert_eq!(status, 303);
    assert!(b.open(&to).html.contains("data-blocker=\"changes_requested\""));

    let page = b.submit(&done, &id, "reply", &[("text", "Escaped <now>")]);
    assert!(plain(thread_html(&page.html, &id)).contains("Escaped <now>"));
    let page = b.submit(&page, &id, "resolve", &[("text", "")]);
    let html = thread_html(&page.html, &id);
    assert!(html.contains("data-state=\"resolved\"") && html.contains("Resolved by Tester"), "{html}");
    assert!(!page.html.contains("data-blocker=\"changes_requested\""));
    let t = thread(&env, &dir, &id);
    assert_eq!((t["state"].as_str(), t["replies"].as_array().unwrap().len()), (Some("resolved"), 1));
    assert_eq!(t["replies"][0]["text"], "Escaped <now>");
    let page = b.submit(&page, &id, "reopen", &[("text", "Not quite")]);
    assert!(thread_html(&page.html, &id).contains("data-state=\"open\""));
    assert_eq!(env.ok(&dir, &["review", "t1"])["changes_requested"], true);
    // resolved on the command line: resolved on the page
    env.ok(&dir, &["review", "t1", "--resolve", &id]);
    assert!(thread_html(&b.open("/branch/t1").html, &id).contains("data-state=\"resolved\""));
}

#[test]
fn deleted_and_unchanged_lines_are_selected_by_their_side_in_both_views() {
    let env = Env::new();
    let dir = repository(&env);
    let v = env.viewer(&dir, false);
    let b = Browser(&v);
    // (path in the diff, side, line, path of the thread, its text)
    let cases = [
        ("src/a.rs", "old", 20, "src/a.rs", "let row_20 = 20;"),
        ("src/a.rs", "old", 19, "src/a.rs", "let row_19 = 19;"),
        ("src/a.rs", "new", 20, "src/a.rs", "let row_19 = 19;"),
        ("new name.py", "old", 3, "old name.py", "y = 2"),
        ("new name.py", "new", 3, "new name.py", "y = 3"),
        ("q.sql", "new", 2, "q.sql", "++ two"),
    ];
    for view in ["/branch/t1", "/branch/t1?view=split"] {
        for (file, side, line, path, text) in cases {
            let page = b.open(view);
            let page = b.follow(&page, &line_link(&page.html, file, side, line));
            assert_eq!(page.html.contains("diff split"), view.contains("split"), "the view stays");
            let page = b.submit(&page, "compose", "create", &[("text", "Here")]);
            assert_eq!(page.html.contains("diff split"), view.contains("split"), "the view stays");
            let threads = env.ok(&dir, &["review", "t1"])["threads"].clone();
            let t = threads.as_array().unwrap().last().unwrap().clone();
            let o = &t["original"];
            assert_eq!(
                (&o["path"], &o["side"], &o["start_line"], &o["end_line"], &o["snippet"]),
                (&json!(path), &json!(side), &json!(line), &json!(line), &json!(text)),
                "{view} {file}"
            );
            let id = t["id"].as_str().unwrap();
            let above = page.html.split(&format!("<article class=\"lt wanted\" id=\"{id}\"")).next().unwrap();
            let row = above.rsplit("<tr").find(|r| !r.starts_with(" class=\"thread\"")).unwrap();
            assert!(row.contains(&format!("-{side}{line}\"")), "{view} {file}: {row}");
        }
    }
    assert_eq!(env.ok(&dir, &["review", "t1"])["changes_requested"], false);
    // no line of the file: said, with the text kept
    let page = b.open("/branch/t1");
    let page = b.follow(&page, &line_link(&page.html, "q.sql", "new", 1));
    let page = b.submit(&page, "compose", "create", &[("text", "Too <far>"), ("to", "9")]);
    assert!(page.html.contains("q.sql has 2 line(s) on the new side, not 9"), "{}", page.html);
    assert!(page.html.contains(">Too &lt;far&gt;</textarea>"));
    let page = b.submit(&page, "compose", "create", &[("text", "Too <far>"), ("to", "2")]);
    assert!(page.html.contains("Thread started."));
}

#[test]
fn an_outdated_thread_is_on_the_page_with_what_was_reviewed() {
    let env = Env::new();
    let dir = repository(&env);
    let v = env.viewer(&dir, false);
    let b = Browser(&v);
    let page = b.open("/branch/t1");
    let stale = b.follow(&page, &line_link(&page.html, "src/a.rs", "new", 5));
    // pushed while the visitor writes: the thread is on what they saw
    let text = std::fs::read_to_string(dir.join("src/a.rs")).unwrap();
    std::fs::write(dir.join("src/a.rs"), format!("// first\n{}", text.replace("let tag =", "let label ="))).unwrap();
    env.ok(&dir, &["commit"]);
    let page = b.submit(&stale, "compose", "create", &[("text", "Name it"), ("request_fix", "1")]);
    let t = only_thread(&env, &dir);
    let id = t["id"].as_str().unwrap();
    assert_eq!((&t["outdated"], &t["current"], &t["blocking"]), (&json!(true), &Value::Null, &json!(true)));
    let html = thread_html(&page.html, id);
    assert!(html.contains("data-outdated=\"true\"") && html.contains("data-blocking=\"true\""), "{html}");
    let commit = t["original"]["commit"].as_str().unwrap();
    for part in ["<figcaption>", "role=\"region\"", "aria-label=\"line 5 of src/a.rs (as changed)\"", "tabindex=\"0\""]
    {
        assert!(html.contains(part), "{part}: {html}");
    }
    assert!(html.contains(&format!("href=\"/commit/{commit}\"")), "{html}");
    let on = html.split("<tr class=\"on\">").nth(1).unwrap().split("</tr>").next().unwrap();
    assert_eq!(plain(on), "5let tag = \"<script>alert('x')</script>\"; // a & b");
    // not in the diff, and answered all the same
    assert!(!page.html.split("id=\"changes\"").nth(1).unwrap().contains("<article"));
    let page = b.submit(&page, id, "resolve", &[("text", "Renamed")]);
    assert!(thread_html(&page.html, id).contains("data-state=\"resolved\""));
}

/// A diff of more than 2,000,000 bytes, then another file.
fn large(env: &Env) -> PathBuf {
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["start", "--name", "t1", "Large"]);
    let mut big: String = (1..=10_500).map(|i| format!("{i} <{}>\n", "é".repeat(98))).collect();
    // one line that is more than a part may hold
    big.push_str(&format!("{}\n", "0123456789".repeat(25_000)));
    big.push_str("the last line\n");
    std::fs::write(dir.join("big.txt"), big).unwrap();
    std::fs::write(dir.join("next.rs"), fill(30)).unwrap();
    env.ok(&dir, &["commit"]);
    dir
}

#[test]
fn a_large_diff_is_whole_in_parts() {
    let env = Env::new();
    let dir = large(&env);
    assert!(env.git(&dir, &["diff", "main..t1"]).len() > 2_000_000);
    let truth = code_of_git(&env, &dir, "main..t1");
    let v = env.viewer(&dir, false);
    let read = |view: &str| {
        let b = Browser(&v);
        let mut page = b.open(&format!("/branch/t1{view}"));
        let (mut all, mut parts, mut in_pieces) = (vec![], 0, 0);
        loop {
            parts += 1;
            assert!(page.html.len() < 3_000_000, "part {parts} is bounded: {}", page.html.len());
            assert!(!page.html.contains("truncated"));
            let mut lines = code(&page.html);
            if lines[0].sign == '…' {
                let rest = lines.remove(0);
                let last: &mut Line = all.last_mut().unwrap();
                assert_eq!(last.path, rest.path);
                last.text.push_str(&rest.text);
                in_pieces += 1;
            }
            all.append(&mut lines);
            let Some(next) = next_link(&page.html) else { break };
            page = b.follow(&page, &next);
        }
        assert!(in_pieces > 0, "the long line is in more than one part");
        (all, parts)
    };
    let ((unified, n), (split, m)) = std::thread::scope(|s| {
        let other = s.spawn(|| read("?view=split"));
        (read(""), other.join().unwrap())
    });
    assert!(n > 10 && n == m, "{n} {m}");
    for all in [unified, split] {
        assert_eq!(all.len(), truth.len());
        assert!(all == truth, "first difference: {:?}", all.iter().zip(&truth).find(|(a, b)| a != b));
    }
}

#[test]
fn a_thread_far_down_a_large_diff() {
    let env = Env::new();
    let dir = large(&env);
    let v = env.viewer(&dir, false);
    let b = Browser(&v);
    let mut page = b.open("/branch/t1");
    while !page.html.contains("-new7000\"") {
        page = b.follow(&page, &next_link(&page.html).expect("line 7000"));
    }
    let page = b.follow(&page, &line_link(&page.html, "big.txt", "new", 7000));
    let page = b.submit(&page, "compose", "create", &[("text", "Down here"), ("to", "7001")]);
    let t = only_thread(&env, &dir);
    assert_eq!((&t["current"]["start_line"], &t["current"]["end_line"]), (&json!(7000), &json!(7001)));
    let id = t["id"].as_str().unwrap();
    // the page after the form, and the link from the first part, open where it stands
    let first = b.open("/branch/t1");
    assert!(!first.html.contains("-new7001\""));
    let link = first.html.split("Show it in the diff").next().unwrap().rsplit("<a").next().unwrap();
    assert!(link.contains(id), "{link}");
    for page in [&page, &b.follow(&first, &attr(&format!(" {link}"), "href").unwrap())] {
        let above = page.html.split("id=\"changes\"").nth(1).unwrap().split(&format!("id=\"{id}\"")).next().unwrap();
        assert!(above.rsplit("<tr").nth(1).unwrap().contains("-new7001\""));
    }
    // the last file is one link from the end, and takes threads too
    let mut page = first;
    while let Some(next) = next_link(&page.html) {
        page = b.follow(&page, &next);
    }
    let page = b.follow(&page, &line_link(&page.html, "next.rs", "new", 30));
    let page = b.submit(&page, "compose", "create", &[("text", "The end")]);
    assert!(page.html.contains("Thread started."));
    let all = env.ok(&dir, &["review", "t1"])["threads"].clone();
    assert_eq!(all[1]["current"]["path"], "next.rs");
}

/// Every ref and every recorded operation.
fn state(env: &Env, dir: &Path) -> String {
    env.git(dir, &["for-each-ref"]) + &env.ok(dir, &["op", "log"])["ops"].to_string()
}

#[test]
fn who_may_read_and_write_threads() {
    let env = Env::new();
    let dir = large(&env);
    let id = env.ok(&dir, &["review", "t1", "--at", "big.txt:9000", "-m", "Secret words"])["thread"]["id"].clone();
    let id = id.as_str().unwrap();
    let pages =
        ["/branch/t1", "/branch/t1?chunk=3", "/branch/t1?view=split&chunk=2", &format!("/branch/t1?thread={id}")];
    let create = [
        ("action", "create"),
        ("path", "big.txt"),
        ("side", "new"),
        ("from", "1"),
        ("to", "2"),
        ("text", "x"),
        ("request_fix", "1"),
    ];
    let reply = [("action", "reply"), ("thread", id), ("text", "x")];
    let resolve = [("action", "resolve"), ("thread", id), ("text", "")];
    let reopen = [("action", "reopen"), ("thread", id), ("text", "")];
    let writes: [&[(&str, &str)]; 4] = [&create, &reply, &resolve, &reopen];
    let refused = |c: &Client, key: &str, what: &str| {
        let before = state(&env, &dir);
        for w in writes {
            let mut f = w.to_vec();
            f.push(("token", key));
            assert_eq!(c.post("/branch/t1/thread", &f).status, 403, "{what}: {w:?}");
        }
        assert_eq!(state(&env, &dir), before, "{what}");
    };

    let args: Vec<String> = documented_args();
    let args: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--public-read").collect();
    let srv = Srv::start(&env, &dir, &args);
    let proxy = Proxy::new(srv.port);
    let (guest, local) = (proxy.visitor(), srv.local());
    // the key of the forms, from a page of who may have it
    let key = token(&local.get("/branch/t1").body);
    for p in pages {
        let r = guest.get(p);
        assert_eq!(r.status, 401, "{p}");
        assert!(!r.body.contains("big.txt") && !r.body.contains("Secret words"), "{p}");
    }
    refused(&guest, &key, "a guest");
    let (member, _) = guest.log_in(&srv.code());
    refused(&member, "", "no form key");
    refused(&member, "0000", "another form key");
    refused(&Client { origin: "https://evil.example.com".into(), ..member.clone() }, &key, "another site");
    for p in pages {
        let r = member.get(p);
        assert_eq!(r.status, 200, "{p}");
        assert!(r.body.contains("big.txt"));
    }
    let mut f = create.to_vec();
    f.push(("token", &key));
    let r = member.post("/branch/t1/thread", &f);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(env.ok(&dir, &["review", "t1"])["threads"][1]["blocking"], true);
    drop(srv);

    // everybody reads, whoever logged in writes
    let srv = Srv::start(&env, &dir, &[&args[..], &["--public-read"]].concat());
    let guest = Proxy::new(srv.port).visitor();
    let reads_only = |c: &Client, what: &str| {
        for p in pages.iter().chain(&["/branch/t1?path=big.txt&side=new&from=1&to=2"]) {
            let r = c.get(p);
            assert_eq!(r.status, 200, "{what}: {p}");
            assert!(r.body.contains("Secret words") && r.body.contains("part ") && no_actions(&r.body), "{what}: {p}");
            assert!(!r.body.contains("#compose") && !r.body.contains("<textarea"), "{what}: {p}");
        }
    };
    let key = token(&srv.local().get("/branch/t1").body);
    reads_only(&guest, "a reader");
    refused(&guest, &key, "a reader");
    drop(srv);

    // over plain HTTP from the network there is no login at all
    if let Some(ip) = network_address() {
        let srv = Srv::start(&env, &dir, &["--bind", "0.0.0.0"]);
        let host = format!("{ip}:{}", srv.port);
        let far = Client { to: host.clone(), origin: format!("http://{host}"), host, extra: String::new() };
        let key = token(&srv.local().get("/branch/t1").body);
        assert_eq!(far.get(pages[1]).status, 403);
        refused(&far, &key, "the network");
    }

    let srv = Srv::start(&env, &dir, &[&args[..], &["--read-only"]].concat());
    let (member, _) = Proxy::new(srv.port).visitor().log_in(&srv.code());
    for (c, what) in [(&srv.local(), "read-only, here"), (&member, "read-only, logged in")] {
        reads_only(c, what);
        refused(c, &key, what);
    }
}
