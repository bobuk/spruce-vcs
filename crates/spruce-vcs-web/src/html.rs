//! HTML helpers: escaping, layout, text and diff rendering.

pub const STYLE: &str = concat!(include_str!("style.css"), include_str!("review.css"));

/// The colour theme the reader picked: `auto` follows the system, `light` / `dark` override it. Kept in a cookie,
/// read per request (each request runs on its own thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Auto,
    Light,
    Dark,
}

pub const THEME_COOKIE: &str = "spruce-theme";

thread_local! {
    static THEME: std::cell::Cell<Theme> = const { std::cell::Cell::new(Theme::Auto) };
}

impl Theme {
    pub fn parse(s: &str) -> Option<Theme> {
        match s {
            "auto" => Some(Theme::Auto),
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Theme::Auto => "auto",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }
    /// auto → light → dark → auto
    pub fn next(self) -> Theme {
        match self {
            Theme::Auto => Theme::Light,
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Auto,
        }
    }
    /// From a `Cookie:` header value.
    pub fn from_cookie(cookie: &str) -> Theme {
        cookie
            .split(';')
            .filter_map(|kv| kv.trim().split_once('='))
            .find(|(k, _)| *k == THEME_COOKIE)
            .and_then(|(_, v)| Theme::parse(v.trim()))
            .unwrap_or(Theme::Auto)
    }
    pub fn set_current(self) {
        THEME.with(|t| t.set(self));
    }
    pub fn current() -> Theme {
        THEME.with(|t| t.get())
    }
}

/// The stylesheet for a theme. The dark palette lives in `prefers-color-scheme: dark` blocks; a fixed theme turns
/// those blocks on (`all`) or off (`not all`) instead of keeping a second copy of them.
pub fn style(theme: Theme) -> String {
    let (media, scheme) = match theme {
        Theme::Auto => return STYLE.to_string(),
        Theme::Light => ("@media not all", "color-scheme: light;"),
        Theme::Dark => ("@media all", "color-scheme: dark;"),
    };
    STYLE.replace("@media (prefers-color-scheme: dark)", media).replace("color-scheme: light dark;", scheme)
}

/// The header control: shows the current theme, a click moves to the next one.
fn theme_switch() -> String {
    let cur = Theme::current();
    let next = cur.next();
    let what = match cur {
        Theme::Auto => "auto (follows the system)",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    format!(
        "<a class=\"theme\" href=\"/theme?set={}\" title=\"Theme: {what}. Switch to {}\" \
         aria-label=\"Theme: {what}. Switch to {}\"><svg width=\"14\" height=\"14\" viewBox=\"0 0 16 16\" \
         aria-hidden=\"true\"><circle cx=\"8\" cy=\"8\" r=\"6.5\" fill=\"none\" stroke=\"currentColor\" \
         stroke-width=\"1.5\"/><path d=\"M8 1.5a6.5 6.5 0 0 1 0 13z\" fill=\"currentColor\"/></svg>\
         <span>{}</span></a>",
        next.name(),
        next.name(),
        next.name(),
        cur.name()
    )
}

pub const LOGO: &str = r#"<svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true"><path fill="currentColor" d="M12 1.5 6.2 8.6h3.1L4.6 14.4h4.2L3.5 20.5h7.3V23h2.4v-2.5h7.3l-5.3-6.1h4.2l-4.7-5.8h3.1z"/></svg>"#;

pub const FAVICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#2c6a4c" d="M12 1.5 6.2 8.6h3.1L4.6 14.4h4.2L3.5 20.5h7.3V23h2.4v-2.5h7.3l-5.3-6.1h4.2l-4.7-5.8h3.1z"/></svg>"##;

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Percent-encode one URL path segment.
pub fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn qparam(query: &str, key: &str) -> Option<String> {
    query.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| pct_decode(v))
}

pub fn page(repo_name: &str, active: &str, title: &str, body: &str) -> String {
    let links = [
        ("/", "Overview"),
        ("/history", "History"),
        ("/branches", "Branches"),
        ("/journal", "Journal"),
        ("/tree", "Files"),
    ]
    .iter()
    .map(|(href, label)| {
        let cls = if *label == active { " class=\"active\"" } else { "" };
        format!("<a href=\"{href}\"{cls}>{label}</a>")
    })
    .collect::<String>();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{} · {}</title><link rel=\"stylesheet\" href=\"/style.css\"><link rel=\"icon\" href=\"/favicon.svg\">\
         </head><body><header class=\"top\"><div class=\"wrap\"><a class=\"brand\" href=\"/\">{LOGO}<span>spruce</span>\
         <span class=\"sep\">/</span><span>{}</span></a><nav>{links}</nav>\
         <form class=\"search\" action=\"/search\" role=\"search\"><input type=\"search\" name=\"q\" \
         placeholder=\"Search the journal\" aria-label=\"Search the journal\"></form>{}{}</div></header>\
         <main class=\"wrap\">{body}</main>\
         <footer class=\"wrap\">spruce · read straight from git, nothing cached</footer></body></html>",
        esc(title),
        esc(repo_name),
        esc(repo_name),
        if super::auth::current().guest() { "<a class=\"theme\" href=\"/login\">Log in</a>" } else { "" },
        theme_switch()
    )
}

/// A page for who may not read the repository: it names nothing of it, and links to nothing.
pub fn bare_page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{0} · spruce</title>\
         <link rel=\"stylesheet\" href=\"/style.css\"><link rel=\"icon\" href=\"/favicon.svg\"></head><body>\
         <header class=\"top\"><div class=\"wrap\"><span class=\"brand\">{LOGO}<span>spruce</span></span></div></header>\
         <main class=\"wrap\"><div class=\"head\"><h1>{0}</h1></div>{body}</main></body></html>",
        esc(title)
    )
}

pub fn pill(kind: &str, text: &str) -> String {
    format!("<span class=\"pill {kind}\">{}</span>", esc(text))
}

/// "3 min ago" style relative time for an RFC 3339 timestamp.
pub fn ago(iso: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(iso) else { return esc(iso) };
    let secs = (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds().max(0);
    let rel = match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        86_400..=604_799 => format!("{} d ago", secs / 86_400),
        _ => t.format("%Y-%m-%d").to_string(),
    };
    format!("<time title=\"{}\">{rel}</time>", esc(iso))
}

/// "+12 −3" from a `git diff --shortstat` line.
pub fn diffstat(shortstat: &str) -> String {
    let num = |word: &str| {
        shortstat
            .split(',')
            .find(|p| p.contains(word))
            .and_then(|p| p.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let (files, add, del) = (num("file"), num("insertion"), num("deletion"));
    if files == 0 {
        return String::new();
    }
    format!(
        "<span class=\"diffstat\" title=\"{files} file(s)\"><span class=\"a\">+{add}</span><span class=\"d\">−{del}</span></span>"
    )
}

fn strong(s: &str) -> String {
    let parts: Vec<&str> = s.split("**").collect();
    if parts.len() < 3 || parts.len().is_multiple_of(2) {
        return s.to_string();
    }
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| if i % 2 == 1 { format!("<strong>{p}</strong>") } else { p.to_string() })
        .collect()
}

/// Escaped text with `code` spans and **bold**.
fn inline(s: &str) -> String {
    // code spans become placeholders first, so **bold with `code` inside** still pairs up
    let parts: Vec<&str> = s.split('`').collect();
    let closed = parts.len() % 2 == 1;
    let mut codes = vec![];
    let mut text = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i % 2 == 1 && (closed || i + 1 < parts.len()) {
            text.push_str(&format!("\u{1}{}\u{1}", codes.len()));
            codes.push(format!("<code>{}</code>", esc(part)));
        } else {
            if i % 2 == 1 {
                text.push('`');
            }
            text.push_str(&esc(part));
        }
    }
    let mut out = strong(&text);
    for (i, c) in codes.iter().enumerate() {
        out = out.replacen(&format!("\u{1}{i}\u{1}"), c, 1);
    }
    out
}

fn ordered_item(t: &str) -> Option<&str> {
    let d = t.find(|c: char| !c.is_ascii_digit())?;
    if d == 0 {
        return None;
    }
    t[d..].strip_prefix(". ").or_else(|| t[d..].strip_prefix(") "))
}

struct Blocks {
    out: String,
    para: Vec<String>,
    list: Vec<String>,
    ordered: bool,
}

impl Blocks {
    fn flush(&mut self) {
        if !self.para.is_empty() {
            self.out.push_str(&format!("<p>{}</p>", self.para.join("<br>")));
            self.para.clear();
        }
        if !self.list.is_empty() {
            let tag = if self.ordered { "ol" } else { "ul" };
            self.out.push_str(&format!("<{tag}>"));
            for li in self.list.drain(..) {
                self.out.push_str(&format!("<li>{li}</li>"));
            }
            self.out.push_str(&format!("</{tag}>"));
        }
    }
}

/// Small markdown subset for descriptions, prompts and replies:
/// paragraphs, headings, bullet and numbered lists, fenced code, `code`, **bold**.
pub fn text(s: &str) -> String {
    let mut b = Blocks { out: String::from("<div class=\"text\">"), para: vec![], list: vec![], ordered: false };
    let mut code: Option<String> = None;
    for line in s.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(c) => b.out.push_str(&format!("<pre>{}</pre>", esc(c.trim_end_matches('\n')))),
                None => {
                    b.flush();
                    code = Some(String::new());
                }
            }
            continue;
        }
        if let Some(c) = code.as_mut() {
            c.push_str(line);
            c.push('\n');
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            b.flush();
            continue;
        }
        if t.starts_with('#') {
            b.flush();
            b.out.push_str(&format!("<h4>{}</h4>", inline(t.trim_start_matches('#').trim())));
            continue;
        }
        let item = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .map(|i| (false, i))
            .or_else(|| ordered_item(t).map(|i| (true, i)));
        if let Some((ord, it)) = item {
            if !b.para.is_empty() || (!b.list.is_empty() && ord != b.ordered) {
                b.flush();
            }
            b.ordered = ord;
            b.list.push(inline(it));
            continue;
        }
        if !b.list.is_empty() && line.starts_with("  ") {
            if let Some(last) = b.list.last_mut() {
                last.push(' ');
                last.push_str(&inline(t));
            }
            continue;
        }
        if !b.list.is_empty() {
            b.flush();
        }
        b.para.push(inline(t));
    }
    if let Some(c) = code {
        b.out.push_str(&format!("<pre>{}</pre>", esc(&c)));
    }
    b.flush();
    b.out.push_str("</div>");
    b.out
}

pub fn json_block(v: &serde_json::Value) -> String {
    format!("<pre class=\"block\">{}</pre>", esc(&serde_json::to_string_pretty(v).unwrap_or_default()))
}

struct FileDiff {
    path: String,
    tags: Vec<String>,
    rows: String,
    lines: usize,
    add: usize,
    del: usize,
}

const MAX_DIFF: usize = 2_000_000;

/// Render `git diff` output as per-file tables with line numbers.
pub fn diff(raw: &str) -> String {
    if raw.trim().is_empty() {
        return "<div class=\"card\"><div class=\"note\">No changes.</div></div>".into();
    }
    let truncated = raw.len() > MAX_DIFF;
    let mut cut = raw.len().min(MAX_DIFF);
    while !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    let raw = &raw[..cut];
    let mut files: Vec<FileDiff> = vec![];
    let (mut old_n, mut new_n) = (0usize, 0usize);
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest.rsplit_once(" b/").map(|(_, b)| b).unwrap_or(rest).to_string();
            files.push(FileDiff { path, tags: vec![], rows: String::new(), lines: 0, add: 0, del: 0 });
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if line.starts_with("index ") || line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if line.starts_with("new file mode") {
            f.tags.push("new".into());
        } else if line.starts_with("deleted file mode") {
            f.tags.push("deleted".into());
        } else if let Some(from) = line.strip_prefix("rename from ") {
            f.tags.push(format!("renamed from {from}"));
        } else if line.starts_with("rename to ") || line.starts_with("similarity index") {
        } else if line.starts_with("Binary files") {
            f.tags.push("binary".into());
        } else if line.starts_with("old mode") || line.starts_with("new mode") {
            f.tags.push(line.to_string());
        } else if line.starts_with("@@") {
            let nums: Vec<usize> = line
                .split(' ')
                .skip(1)
                .take(2)
                .map(|p| p[1..].split(',').next().and_then(|n| n.parse().ok()).unwrap_or(0))
                .collect();
            old_n = nums.first().copied().unwrap_or(0);
            new_n = nums.get(1).copied().unwrap_or(0);
            f.rows.push_str(&format!(
                "<tr class=\"hunk\"><td class=\"n\"></td><td class=\"n\"></td><td class=\"c\">{}</td></tr>",
                esc(line)
            ));
        } else if let Some(t) = line.strip_prefix('+') {
            f.rows.push_str(&format!(
                "<tr class=\"add\"><td class=\"n\"></td><td class=\"n\">{new_n}</td><td class=\"c\">{}</td></tr>",
                esc(t)
            ));
            new_n += 1;
            f.add += 1;
            f.lines += 1;
        } else if let Some(t) = line.strip_prefix('-') {
            f.rows.push_str(&format!(
                "<tr class=\"del\"><td class=\"n\">{old_n}</td><td class=\"n\"></td><td class=\"c\">{}</td></tr>",
                esc(t)
            ));
            old_n += 1;
            f.del += 1;
            f.lines += 1;
        } else if let Some(t) = line.strip_prefix(' ') {
            f.rows.push_str(&format!(
                "<tr><td class=\"n\">{old_n}</td><td class=\"n\">{new_n}</td><td class=\"c\">{}</td></tr>",
                esc(t)
            ));
            old_n += 1;
            new_n += 1;
            f.lines += 1;
        } else if line.starts_with('\\') {
            f.rows.push_str(&format!(
                "<tr class=\"meta\"><td class=\"n\"></td><td class=\"n\"></td><td class=\"c\">{}</td></tr>",
                esc(line)
            ));
        }
    }
    let mut out = String::from("<div class=\"files\">");
    for f in &files {
        let tags: String = f.tags.iter().map(|t| pill("plain", t)).collect::<Vec<_>>().join(" ");
        let open = if f.lines > 600 { "" } else { " open" };
        out.push_str(&format!(
            "<details class=\"file\"{open}><summary><span><span class=\"path\">{}</span><span class=\"tag\">{tags}</span></span>\
             <span class=\"diffstat\"><span class=\"a\">+{}</span><span class=\"d\">−{}</span></span></summary>",
            esc(&f.path),
            f.add,
            f.del
        ));
        if f.rows.is_empty() {
            out.push_str("<div class=\"note\">No textual changes.</div>");
        } else {
            out.push_str(&format!("<div class=\"diff-scroll\"><table class=\"diff\">{}</table></div>", f.rows));
        }
        out.push_str("</details>");
    }
    if truncated {
        out.push_str("<div class=\"card\"><div class=\"note\">Diff truncated: too large to show here.</div></div>");
    }
    out.push_str("</div>");
    out
}

#[cfg(test)]
mod tests {
    use super::inline;

    #[test]
    fn bold_around_code() {
        assert_eq!(inline("** `main` only**"), "<strong> <code>main</code> only</strong>");
        assert_eq!(inline("a `x<y` b"), "a <code>x&lt;y</code> b");
        assert_eq!(inline("odd ` tick"), "odd ` tick");
    }
}
