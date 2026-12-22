//! What safe mode recognises in contents: secrets in text and file formats by their first bytes. Pure functions: no
//! files, no git, no policy.
//!
//! Text rules are the built-in ones of `redact.rs` (the assignment rule is judged here with its key and quotes, so
//! that ordinary code such as `token = next_token` passes) and the ones below, for forms masking does not cover:
//! quoted and multi-line values, connection strings, more providers.

use regex::Regex;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::OnceLock;

/// Goes into the policy version: raise it whenever a rule, a check or a format here (or in `redact.rs`) changes, so
/// that contents checked by an older detector are checked again.
pub const DETECTOR_VERSION: u32 = 2;

/// The rule of a picture whose compressed text cannot be read: nobody knows what it holds, so no exception covers it.
pub(super) const UNREADABLE: &str = "format/unreadable-image-text";

/// A forbidden thing in a content.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Found {
    /// 1-based line, when the content is text.
    pub line: Option<usize>,
    pub rule: String,
}

/// A file format safe mode knows by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Format {
    Elf,
    MachO,
    Pe,
    Zip,
    Tar,
    Gzip,
    SevenZip,
    Rar,
    Png,
    Jpeg,
    Gif,
    WebP,
}

impl Format {
    pub(super) const ALL: [Format; 12] = [
        Format::Elf,
        Format::MachO,
        Format::Pe,
        Format::Zip,
        Format::Tar,
        Format::Gzip,
        Format::SevenZip,
        Format::Rar,
        Format::Png,
        Format::Jpeg,
        Format::Gif,
        Format::WebP,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Format::Elf => "elf",
            Format::MachO => "macho",
            Format::Pe => "pe",
            Format::Zip => "zip",
            Format::Tar => "tar",
            Format::Gzip => "gzip",
            Format::SevenZip => "7z",
            Format::Rar => "rar",
            Format::Png => "png",
            Format::Jpeg => "jpeg",
            Format::Gif => "gif",
            Format::WebP => "webp",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.name() == s)
    }

    /// Pictures are the only binary contents allowed (unless `blocked_formats` names them).
    pub(super) fn is_image(self) -> bool {
        matches!(self, Format::Png | Format::Jpeg | Format::Gif | Format::WebP)
    }

    /// The formats a file name claims, by its extension.
    pub(super) fn of_name(name: &str) -> Vec<Format> {
        let name = name.to_ascii_lowercase();
        let mut found = vec![];
        let ends = |list: &[&str]| list.iter().any(|x| name.ends_with(x) && name.len() > x.len());
        if ends(&[".so", ".elf", ".o", ".ko", ".axf"]) || so_version().is_match(&name) {
            found.push(Format::Elf);
        }
        if ends(&[".dylib", ".macho"]) {
            found.push(Format::MachO);
        }
        if ends(&[".exe", ".dll", ".sys", ".scr", ".efi"]) {
            found.push(Format::Pe);
        }
        if ends(&[".zip", ".jar", ".war", ".ear", ".apk", ".ipa", ".aar", ".whl", ".nupkg", ".docx", ".xlsx", ".pptx"])
        {
            found.push(Format::Zip);
        }
        if ends(&[".tar", ".tgz", ".tbz", ".tbz2", ".txz", ".tzst"]) || name.contains(".tar.") {
            found.push(Format::Tar);
        }
        if ends(&[".gz", ".tgz", ".gzip"]) {
            found.push(Format::Gzip);
        }
        if ends(&[".7z"]) {
            found.push(Format::SevenZip);
        }
        if ends(&[".rar"]) {
            found.push(Format::Rar);
        }
        if ends(&[".png"]) {
            found.push(Format::Png);
        }
        if ends(&[".jpg", ".jpeg", ".jpe"]) {
            found.push(Format::Jpeg);
        }
        if ends(&[".gif"]) {
            found.push(Format::Gif);
        }
        if ends(&[".webp"]) {
            found.push(Format::WebP);
        }
        found
    }

    fn of_bytes(b: &[u8]) -> Option<Format> {
        let mz = || {
            let at = b.get(0x3c..0x40).map(|o| u32::from_le_bytes(o.try_into().expect("4 bytes")) as usize);
            at.is_some_and(|at| b.get(at..at.saturating_add(4)) == Some(b"PE\0\0".as_slice())) || b.contains(&0)
        };
        Some(match b {
            [0x7f, b'E', b'L', b'F', ..] => Format::Elf,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf, ..]
            | [0xce | 0xcf, 0xfa, 0xed, 0xfe, ..]
            | [0xca, 0xfe, 0xba, 0xbe | 0xbf, ..] => Format::MachO,
            [b'M', b'Z', ..] if mz() => Format::Pe,
            [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] | [b'P', b'K', 7, 8, ..] => Format::Zip,
            [0x1f, 0x8b, ..] => Format::Gzip,
            [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c, ..] => Format::SevenZip,
            [b'R', b'a', b'r', b'!', 0x1a, 7, ..] => Format::Rar,
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Format::Png,
            [0xff, 0xd8, 0xff, ..] => Format::Jpeg,
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Format::Gif,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Format::WebP,
            _ if b.get(257..262) == Some(b"ustar".as_slice()) => Format::Tar,
            _ => return None,
        })
    }
}

fn so_version() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\.so(?:\.\d+)+$").expect("valid regex"))
}

/// Everything forbidden in `bytes`: the format, then secrets in its text. `blocked`: formats the policy refuses.
pub(super) fn scan(bytes: &[u8], blocked: &BTreeSet<Format>, extra: &[(String, Regex)]) -> Vec<Found> {
    let mut found: BTreeSet<Found> = BTreeSet::new();
    let whole = |rule: &str| Found { line: None, rule: rule.to_string() };
    let format = Format::of_bytes(bytes);
    if let Some(f) = format.filter(|f| blocked.contains(f)) {
        found.insert(whole(&format!("format/{}", f.name())));
    }
    if format.is_some_and(Format::is_image) {
        if let Some(f) = appended(bytes) {
            found.insert(whole(&format!("format/{}", f.name())));
        }
        // the text a reader of the file sees: as it lies there, and the compressed text chunks of a PNG
        for rule in secrets(&String::from_utf8_lossy(bytes), extra) {
            found.insert(whole(&rule.1));
        }
        if format == Some(Format::Png) {
            match png_text(bytes) {
                Some(texts) => {
                    for t in texts {
                        found.extend(secrets(&String::from_utf8_lossy(&t), extra).into_iter().map(|(_, r)| whole(&r)));
                    }
                }
                None => {
                    found.insert(whole(UNREADABLE));
                }
            }
        }
        return found.into_iter().collect();
    }
    let text = match text_of(bytes) {
        Some(t) => t,
        None => {
            if format.is_none() {
                found.insert(whole("format/unknown-binary"));
            }
            // refused already; a secret readable inside is named too
            String::from_utf8_lossy(bytes)
        }
    };
    found.extend(at_lines(&text, secrets(&text, extra)));
    if let Cow::Owned(plain) = unescaped(&text) {
        found.extend(at_lines(&plain, secrets(&plain, extra)));
    }
    found.into_iter().collect()
}

/// `text` with the characters it gives by number in their place: `\u0070` is a `p` in JSON, TOML, YAML and most
/// languages, in a name as in a value. Control characters stay as they are, and so the lines too.
pub(super) fn unescaped(text: &str) -> Cow<'_, str> {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"\\(?:u([0-9A-Fa-f]{4})|U([0-9A-Fa-f]{8}))").expect("valid regex"));
    re.replace_all(text, |c: &regex::Captures| {
        let code = c.get(1).or(c.get(2)).map_or("", |m| m.as_str());
        let named = u32::from_str_radix(code, 16).ok().and_then(char::from_u32).filter(|c| !c.is_control());
        named.map_or_else(|| c[0].to_string(), String::from)
    })
}

fn at_lines(text: &str, mut hits: Vec<(usize, String)>) -> Vec<Found> {
    hits.sort();
    let (mut line, mut from) = (1, 0);
    hits.into_iter()
        .map(|(at, rule)| {
            line += text.as_bytes()[from..at].iter().filter(|&&b| b == b'\n').count();
            from = at;
            Found { line: Some(line), rule }
        })
        .collect()
}

/// Another file put after (or into) a picture: an archive's directory or header. Eight bytes of signature or more, so
/// that compressed pixels do not match by chance.
fn appended(b: &[u8]) -> Option<Format> {
    let has = |sig: &[u8]| find(b, sig).is_some();
    if has(b"PK\x03\x04") && has(b"PK\x05\x06") {
        return Some(Format::Zip);
    }
    if has(b"Rar!\x1a\x07") {
        return Some(Format::Rar);
    }
    if has(b"7z\xbc\xaf\x27\x1c") {
        return Some(Format::SevenZip);
    }
    // what follows the last chunk of a PNG is no picture
    let end = find(b, b"\0\0\0\0IEND")? + 12;
    Format::of_bytes(b.get(end..)?).filter(|f| !f.is_image())
}

fn find(b: &[u8], what: &[u8]) -> Option<usize> {
    let first = what[0];
    let mut from = 0;
    while let Some(i) = b.get(from..)?.iter().position(|&x| x == first) {
        if b[from + i..].starts_with(what) {
            return Some(from + i);
        }
        from += i + 1;
    }
    None
}

/// Most text a compressed chunk may hold; more is not read (and refused).
const CHUNK_TEXT_MAX: usize = 1 << 20;

/// The compressed text chunks (`zTXt`, compressed `iTXt`) of a PNG, inflated. `None`: one cannot be read whole.
fn png_text(b: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut texts = vec![];
    let mut at = 8;
    while let Some(head) = b.get(at..at + 8) {
        let len = u32::from_be_bytes(head[..4].try_into().expect("4 bytes")) as usize;
        let Some(data) = at.checked_add(8).and_then(|s| b.get(s..s.checked_add(len)?)) else { break };
        let after = |d: &[u8], n: usize| -> Option<usize> {
            d.iter().enumerate().filter(|(_, c)| **c == 0).nth(n).map(|(i, _)| i + 1)
        };
        let packed = match &head[4..] {
            b"zTXt" => Some(data.get(after(data, 0)? + 1..)?),
            b"iTXt" => {
                let k = after(data, 0)?;
                if data.get(k) == Some(&1) {
                    let rest = data.get(k + 2..)?;
                    Some(rest.get(after(rest, 1)?..)?)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(p) = packed {
            texts.push(miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(p, CHUNK_TEXT_MAX).ok()?);
        }
        if &head[4..] == b"IEND" {
            break;
        }
        at += 12 + len;
    }
    Some(texts)
}

/// `bytes` as text: UTF-8, UTF-16 and UTF-32 with a byte order mark, an old 8-bit encoding. `None`: a binary file.
fn text_of(bytes: &[u8]) -> Option<Cow<'_, str>> {
    let control = |b: u8| b == 0x7f || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b | 0x08));
    let wide = |s: String| (!s.chars().any(|c| c == '\0')).then_some(Cow::Owned(s));
    match bytes {
        [0xff, 0xfe, 0, 0, rest @ ..] => return wide(utf32(rest, u32::from_le_bytes)?),
        [0, 0, 0xfe, 0xff, rest @ ..] => return wide(utf32(rest, u32::from_be_bytes)?),
        [0xff, 0xfe, rest @ ..] => return wide(utf16(rest, u16::from_le_bytes)?),
        [0xfe, 0xff, rest @ ..] => return wide(utf16(rest, u16::from_be_bytes)?),
        _ if bytes.starts_with(b"%PDF-") => return None,
        _ => {}
    }
    if bytes.contains(&0) {
        return None;
    }
    let odd = bytes.iter().filter(|&&b| control(b)).count();
    match std::str::from_utf8(bytes) {
        Ok(s) => (odd * 10 <= bytes.len()).then_some(Cow::Borrowed(s)),
        // no NUL, no control bytes: a legacy encoding (cp1251, latin-1); a few bytes with no space are more likely a
        // raw key
        Err(_) if odd == 0 && (bytes.len() >= 64 || bytes.iter().any(|b| b.is_ascii_whitespace())) => {
            Some(String::from_utf8_lossy(bytes))
        }
        Err(_) => None,
    }
}

/// `bytes` in UTF-16 or UTF-32 (by its byte order mark) as UTF-8: what git stores for a `working-tree-encoding`.
pub(super) fn utf8_of(bytes: &[u8]) -> Option<Vec<u8>> {
    let wide = matches!(bytes, [0xff, 0xfe, ..] | [0xfe, 0xff, ..] | [0, 0, 0xfe, 0xff, ..]);
    wide.then(|| text_of(bytes)).flatten().map(|t| t.into_owned().into_bytes())
}

fn utf16(b: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (units, rest) = b.as_chunks::<2>();
    rest.is_empty()
        .then(|| char::decode_utf16(units.iter().map(|&u| unit(u))).map(|r| r.unwrap_or('\u{fffd}')).collect())
}

fn utf32(b: &[u8], unit: fn([u8; 4]) -> u32) -> Option<String> {
    let (units, rest) = b.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    units.iter().map(|&u| char::from_u32(unit(u))).collect()
}

/// Secrets in a text: (byte offset, rule id).
pub(super) fn secrets(s: &str, extra: &[(String, Regex)]) -> Vec<(usize, String)> {
    ranges(s, extra).into_iter().map(|(r, rule)| (r.start, rule)).collect()
}

/// Secrets in a text: where each lies, and its rule.
pub(super) fn ranges(s: &str, extra: &[(String, Regex)]) -> Vec<(Range<usize>, String)> {
    let mut found: Vec<(Range<usize>, String)> = vec![];
    for h in crate::redact::hits(s) {
        // a header alone (`starts_with("-----BEGIN PRIVATE KEY-----")`) is code, not a key
        if h.rule == "private-key" && !key_body(&s[h.range.start..]) {
            continue;
        }
        found.push((h.range, format!("secret/{}", h.rule)));
    }
    for r in addresses(s) {
        if !placeholder(&s[r.clone()]) && !s[r.clone()].contains(['<', '>', '{', '}']) {
            found.push((r, "secret/url-credentials".to_string()));
        }
    }
    for r in more().iter().filter(|r| r.needles.is_empty() || r.needles.iter().any(|n| s.contains(n))) {
        for c in r.re.captures_iter(s) {
            let whole = c.get(0).expect("whole match");
            let m = c.name("secret").unwrap_or(whole);
            if r.literal && (m.len() < 6 || placeholder(m.as_str()) || m.as_str().contains(['<', '>', '{', '}'])) {
                continue;
            }
            found.push((m.range(), format!("secret/{}", r.id)));
        }
    }
    // a value another rule names already is one finding, not two
    let mut named: Vec<Range<usize>> = found.iter().map(|(r, _)| r.clone()).collect();
    named.sort_by_key(|r| r.start);
    let mut end = 0;
    for r in &mut named {
        end = end.max(r.end);
        r.end = end; // as far as any that starts before it reaches
    }
    let covered = |r: &Range<usize>| {
        let i = named.partition_point(|n| n.start <= r.start);
        i > 0 && named[i - 1].end >= r.end
    };
    let assigned = assignments(s).into_iter().filter(|r| !covered(r));
    found.extend(assigned.map(|r| (r, "secret/assignment".to_string())));
    for (rule, re) in extra {
        found.extend(re.find_iter(s).filter(|m| !m.is_empty()).map(|m| (m.range(), rule.clone())));
    }
    found
}

/// The passwords of `scheme://user:password@host`, also those masking takes for a word and those with no user
/// (redis). Looked for around each `://`: a search for any scheme reads every word of the text.
fn addresses(s: &str) -> Vec<Range<usize>> {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| {
        Regex::new(r#"^://[^/\s:@'"`<>]*:(?P<secret>[^@\s/'"`]{3,})@[A-Za-z0-9\[$<{%]"#).expect("valid regex")
    });
    let mut found = vec![];
    for (i, _) in s.match_indices("://") {
        if s[..i].ends_with(|c: char| c.is_ascii_alphanumeric())
            && let Some(m) = re.captures(&s[i..]).and_then(|c| c.name("secret"))
        {
            found.push(i + m.start()..i + m.end());
        }
    }
    found
}

/// The text after a private key header is a key: base64 or PEM headers right after it (quotes, escaped line breaks
/// and `+` of a string literal between them do not hide it).
fn key_body(s: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"^-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----(?:[\s"'`+,.\\]|\\[nr]){0,64}(?:[A-Za-z0-9+/=]{8,}|(?:Proc-Type|DEK-Info|Version|Comment|Hash)\s*:)"#,
        )
        .expect("valid regex")
    })
    .is_match(s)
}

struct More {
    id: &'static str,
    re: Regex,
    /// The value counts unless it is a placeholder.
    literal: bool,
    /// The rule can match only a text that has one of these (a cheap look before a slow expression).
    needles: &'static [&'static str],
}

/// Rules masking does not have. Every id here and in `redact.rs` is stable: exceptions name them.
fn more() -> &'static [More] {
    static RULES: OnceLock<Vec<More>> = OnceLock::new();
    RULES.get_or_init(|| {
        let rules: Vec<(&'static str, &str, bool)> = vec![
            ("private-key", r"PuTTY-User-Key-File-\d+:|---- BEGIN SSH2 ENCRYPTED PRIVATE KEY ----|\bAGE-SECRET-KEY-1[0-9A-Z]{20,}", false),
            (
                "aws-secret-key",
                r#"(?i)aws[a-z0-9_.\-]{0,24}(?:secret|\bsk\b)[a-z0-9_.\-]{0,24}\\?["']?\s*(?:=>|[:=])\s*\\?["']?(?P<secret>[A-Za-z0-9/+]{40})(?:[^A-Za-z0-9/+]|$)"#,
                false,
            ),
            // Azure storage and service bus connection strings, SAS signatures
            ("azure-key", r"(?i)\b(?:AccountKey|SharedAccessKey|SharedSecretValue)\s*=\s*(?P<secret>[A-Za-z0-9+/]{32,}={0,2})", false),
            ("azure-key", r"(?i)[?&;]sig=(?P<secret>(?:[A-Za-z0-9+/]|%[0-9a-f]{2}){40,}=*)", false),
            ("google-oauth", r"\bya29\.[A-Za-z0-9_\-]{20,}|\bGOCSPX-[A-Za-z0-9_\-]{20,}", false),
            ("digitalocean-token", r"\bdo[opr]_v1_[a-f0-9]{64}\b", false),
            ("huggingface-token", r"\bhf_[A-Za-z0-9]{30,}\b", false),
            ("sendgrid-key", r"\bSG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{30,}", false),
            ("pypi-token", r"\bpypi-AgE[A-Za-z0-9_\-]{40,}", false),
            ("docker-token", r"\bdckr_(?:pat|oat)_[A-Za-z0-9_\-]{20,}", false),
            ("vault-token", r"\bhv[sbr]\.[A-Za-z0-9_\-]{20,}", false),
            ("telegram-token", r"\b\d{8,10}:AA[A-Za-z0-9_\-]{32,}", false),
            ("databricks-token", r"\bdapi[0-9a-f]{32}\b", false),
            // .netrc, command lines
            ("assignment", r#"(?i)\bmachine\s+\S+\s+login\s+\S+\s+password\s+(?P<secret>[^\s"']{4,})"#, true),
            (
                "assignment",
                r#"(?i)--?[a-z0-9\-]*(?:password|passwd|passphrase|secret|token|api-?key)[ \t]+["']?(?P<secret>[^\s"'\-$][^\s"']*[0-9!@#%^&*][^\s"']*)"#,
                true,
            ),
            (
                "assignment",
                r#"(?i)<[a-z0-9_.:\-]*(?:password|passwd|passphrase|secret|token|api_?-?key)(?:\s[^<>]*)?>\s*(?P<secret>[^<>\s]*[0-9!@#%^&*][^<>\s]*)\s*</"#,
                true,
            ),
        ];
        rules
            .into_iter()
            .map(|(id, p, literal)| More {
                id,
                re: Regex::new(p).expect("valid regex"),
                literal,
                needles: match id {
                    "digitalocean-token" => &["_v1_"],
                    "sendgrid-key" => &["SG."],
                    "telegram-token" => &[":AA"],
                    _ => &[],
                },
            })
            .collect()
    })
}

/// Values given to a name that means a password or a key. The keywords are found first (one fast search), the name
/// and the value around each are read by hand.
fn assignments(s: &str) -> Vec<Range<usize>> {
    static R: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (keyword, assign) = R.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("valid regex");
        (
            re(r"(?i-u:passwo?r?d|passphrase|passcode|pwd|secret|token|key|credential|dsn)"),
            re(r#"^\\{0,2}["'`]?\]?[ \t]*(?::=|=>|=|:)(?P<gap>[ \t]*(?:\\?\r?\n[ \t]*){0,3})"#),
        )
    });
    let mut found = vec![];
    let mut from = 0;
    while let Some(k) = keyword.find_at(s, from) {
        // `a == b`, `password: password: x`: go on right after this keyword
        from = k.end();
        let name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-');
        let after = &s.as_bytes()[k.end()..];
        let tail = &s[k.end()..k.end() + after.iter().take(64).take_while(|b| name(b)).count()];
        let Some(c) = assign.captures(&s[k.end() + tail.len()..]) else { continue };
        let Some(key) = key_kind(&s[..k.start()], k.as_str()) else { continue };
        if !names_a_secret(k.as_str(), tail) || is_public(&s[..k.start()]) {
            continue;
        }
        let start = k.end() + tail.len() + c.get(0).expect("whole match").end();
        let rest = &s[start..];
        if rest.starts_with(['=', '~', ':']) {
            continue;
        }
        let Some(v) = value(rest, c["gap"].contains('\n')) else { continue };
        let range = start + v.range.start..start + v.range.end;
        let text = &s[range.clone()];
        if is_literal(key, tail, text, v.quoted) && (v.quoted || !is_code(text, &s[range.end..])) {
            from = range.end;
            found.push(range);
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    /// `password` and its like.
    Password,
    /// `secret`, `token`, `api_key`, `private-key`, ...
    Secret,
    /// Another key (`cache_key`): only what looks random is a secret.
    Any,
}

fn key_kind(before: &str, keyword: &str) -> Option<Key> {
    let b = before.as_bytes();
    let left = b[b.len().saturating_sub(16)..].to_ascii_lowercase();
    match keyword.to_ascii_lowercase().as_str() {
        "key" => {
            let sep = left.ends_with(b"_") || left.ends_with(b"-");
            let word = &left[..left.len() - usize::from(sep)];
            let named = [&b"api"[..], b"access", b"private", b"secret", b"encryption", b"signing"];
            if named.iter().any(|w| word.ends_with(w)) { Some(Key::Secret) } else { sep.then_some(Key::Any) }
        }
        "dsn" => (!left.last().is_some_and(|c| c.is_ascii_alphanumeric())).then_some(Key::Secret),
        k if k.starts_with('p') => Some(Key::Password),
        _ => Some(Key::Secret),
    }
}

/// `public_key`, `publicKeyToken`.
fn is_public(before: &str) -> bool {
    let b = before.as_bytes();
    let tail = b[b.len().saturating_sub(10)..].to_ascii_lowercase();
    [&b"public"[..], b"public_", b"public-", b"publickey", b"public_key", b"pub", b"pub_"]
        .iter()
        .any(|p| tail.ends_with(p))
}

/// An unquoted `v` followed by `after` is an expression or a type of a program: `Colon2,`, `MAX_TOKENS_2`,
/// `n_token+1`, `quote_spanned!`.
fn is_code(v: &str, after: &str) -> bool {
    static R: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (expression, name) = R.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("valid regex");
        (
            re(concat!(
                r"^(?:[A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+|[A-Za-z_]+[!|]|\d*\*.*|[A-Za-z_]\w*[+\-*/%]\d{1,3}|",
                r"[A-Za-z_]\w*_\w*[+*/%^&|\-]{1,2}\w*_\w*|\d[\d_.]*(?:[iuf](?:8|16|32|64|128|size)|[uUlLfF]{1,3}))$",
            )),
            re(r"^(?:[A-Z]\w*|[A-Za-z]\w*_\w*)$"),
        )
    });
    expression.is_match(v) || (name.is_match(v) && (after.starts_with([',', ')', '|', ';']) || after.starts_with(" =")))
}

/// The name around the keyword still means a secret: `tokenizer`, `password_url` and `token_count` do not.
fn names_a_secret(key: &str, tail: &str) -> bool {
    let tail = match tail.strip_prefix(['s', 'S']) {
        Some(t) if !t.starts_with(|c: char| c.is_ascii_lowercase()) => t,
        _ => tail,
    };
    let last = key.chars().next_back().unwrap_or(' ');
    if tail.starts_with(|c: char| c.is_ascii_alphabetic() && (c.is_ascii_lowercase() || last.is_ascii_uppercase())) {
        return false;
    }
    static R: OnceLock<Regex> = OnceLock::new();
    let about = R.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)^(?:urls?|uri|endpoint|expir\w*|expires|at|ttl|name|names|id|ids|type|types|length|len|count|",
            r"limit|limits|path|file|filename|dir|ref|env|field|header|prefix|suffix|size|version|format|algorithm|alg|policy|",
            r"label|provider|class|store|status|usage|budget|kind|index|regex|pattern|rules?|placeholder|hint|min|max|",
            r"input|output|required|enabled|test|tests|scope|scopes|audience|issuer|lifetime|age|rotation|description)$",
        ))
        .expect("valid regex")
    });
    // a word of the tail, not the end of one: split where the case or a separator changes
    let word = tail.rsplit(['_', '-', '.']).next().unwrap_or("");
    let camel = word.rfind(|c: char| c.is_ascii_uppercase()).filter(|_| word.chars().any(|c| c.is_ascii_lowercase()));
    !about.is_match(&word[camel.unwrap_or(0)..]) || word.is_empty()
}

struct ValueAt {
    range: Range<usize>,
    quoted: bool,
}

/// The value at the start of `rest`; `next_line`: it stands on a line after its name.
fn value(rest: &str, next_line: bool) -> Option<ValueAt> {
    let b = rest.as_bytes();
    // a string literal: Python's prefixes, quotes escaped inside another string
    let mut at = b.iter().take(2).take_while(|c| matches!(c, b'b' | b'r' | b'f' | b'u' | b'B' | b'R' | b'F')).count();
    if !matches!(b.get(at), Some(b'"' | b'\'')) {
        at = 0;
    }
    let escaped = b.get(at) == Some(&b'\\') && matches!(b.get(at + 1), Some(b'"' | b'\''));
    let q = at + usize::from(escaped);
    if let Some(&quote @ (b'"' | b'\'' | b'`')) = b.get(q) {
        let mark = [quote; 3];
        if b[q..].starts_with(&mark) {
            let start = q + 3;
            let end = find(&b[start..], &mark).map_or(rest.len(), |e| start + e);
            return Some(trimmed(rest, start, end));
        }
        let start = q + 1;
        let mut end = start;
        while end < b.len() && b[end] != quote {
            // `\"` ends a string that is itself inside a string, else it is part of the value
            if b[end] == b'\\' && !(escaped && b.get(end + 1) == Some(&quote)) {
                end += 1;
            } else if b[end] == b'\\' {
                break;
            }
            end += 1;
        }
        let mut end = end.min(b.len());
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        return Some(trimmed(rest, start, end));
    }
    // a YAML block: `|`, `>-` and the lines under it
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    let block =
        BLOCK.get_or_init(|| Regex::new(r"^[|>][+\-0-9]{0,2}[ \t]*(?:#[^\n]*)?\r?\n[ \t]+").expect("valid regex"));
    if let Some(m) = block.find(rest) {
        let end = rest[m.end()..].find('\n').map_or(rest.len(), |e| m.end() + e);
        return Some(trimmed(rest, m.end(), end));
    }
    let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ';')).unwrap_or(rest.len());
    // `\n` of a string that holds several lines ends the value
    let end = rest[..end].find("\\n").unwrap_or(end);
    // a name on the next line (`secret:\n  name: x`, `- item`) is no value
    if next_line && (rest[..end].ends_with(':') || rest[..end].contains('=') || rest.starts_with('-')) {
        return None;
    }
    Some(ValueAt { range: 0..end, quoted: false })
}

fn trimmed(s: &str, start: usize, end: usize) -> ValueAt {
    let v = &s[start..end];
    let from = start + (v.len() - v.trim_start().len());
    ValueAt { range: from..from.max(start + v.trim_end().len()), quoted: true }
}

/// A placeholder or a reference to a value kept elsewhere: `$DB_PASS`, `${DB_PASS}`, `{{ secret }}`, `<token>`,
/// `%PASS%`, `xxxx`, `changeme`.
fn placeholder(v: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let whole = R.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)^(?:\$\{?\{?\s*[A-Za-z_][\w.\-]*\s*\}?\}?|\$\(.*\)|\{\{.*\}\}|<[^<>]*>|%[A-Za-z_]\w*%|%\(?\w*\)?s|#\{.*\}|",
            r"\{[^{}]*\}|\[[^\[\]]*\]|@@?[\w.]+@@?|__\w+__|\$\{[A-Za-z_]\w*:?\?[^}]*\}|[x*.\-_•…#?0]+|",
            r"your[ _\-][a-z _\-]*|my[_\-][a-z_\-]*|(?:the|some|an?)[_\-][a-z_\-]*|",
            r"(?:change|replace|fill|insert)[_\-]?(?:me|this|it|in|here)[a-z_\-]*|",
            r"pass|password|passwd|pw|pwd|secret|token|key|user|username|example|sample|placeholder|dummy|redacted|\[redacted\]|",
            r"true|false|null|nil|none|undefined|required|optional|string|str|boolean|bool|integer|int|number|object|hidden|",
            r"text|bytes|any|auto|default|disabled|enabled|empty|unset|todo|tbd|n/a)$",
        ))
        .expect("valid regex")
    });
    whole.is_match(v)
}

/// `v` is a secret itself, not code, a reference or a word about one.
fn is_literal(key: Key, tail: &str, v: &str, quoted: bool) -> bool {
    struct Res {
        default: Regex,
        inner: Regex,
        dotted: Regex,
        algorithm: Regex,
        path: Regex,
        prose: Regex,
        word: Regex,
        hex: Regex,
    }
    static R: OnceLock<Res> = OnceLock::new();
    let re = R.get_or_init(|| {
        let re = |p: &str| Regex::new(p).expect("valid regex");
        Res {
            default: re(r"^\$\{[A-Za-z_]\w*:?[-=](?P<v>[^}]*)\}?$"),
            inner: re(r"\$\{[^}]*\}|\$\([^)]*\)|\$[A-Za-z_]\w*|\{\{[^}]*\}\}|\{[\w.\[\]():!]*\}|%\(?\w*\)?[sdv]|#\{[^}]*\}"),
            dotted: re(r"^[&*!]?[A-Za-z_][\w\-]*(?:(?:\.|::|->|\?\.)[A-Za-z_]\w*)+(?:::|[?!])?$"),
            algorithm: re(r"(?i)^(?:sha256:|md5:).*|^(?:sha|hs|rs|es|ps|aes|utf|u?int|float|base|md|ed|curve|x|secp|gpt|v)[_\-]?\d{1,5}(?:[_\-]?\w{0,12})?$"),
            path: re(r"^(?:[A-Za-z]:\\|~?/|\.{1,2}/)[^\s]*$|^[\w.\-]+(?:/[\w.\-]+)*\.[a-z]{2,5}$"),
            prose: re(r"(?i)\b(?:must|least|characters?|your|the|enter|is|are|for|and|or|password|with|please|should|not|to|of|in)\b"),
            word: re(r"(?i)password|passwd|passphrase|secret|token|credential|key"),
            hex: re(r"^0[xX][0-9a-fA-F_]+$"),
        }
    });
    let v = v.trim();
    if let Some(d) = re.default.captures(v) {
        return is_literal(key, tail, &d["v"], quoted);
    }
    if placeholder(v) || re.algorithm.is_match(v) || v.contains(crate::redact::MASK) {
        return false;
    }
    let password = tail.is_empty() && key == Key::Password;
    let digits = v.chars().filter(|c| c.is_ascii_digit()).count();
    if digits > 0 && v.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | ':' | '+')) {
        return password && digits >= 6;
    }
    let strong = |v: &str| v.contains(['!', '@', '#', '$', '%', '^', '&', '*', '+', '=', '~', '|']);
    if v.contains("://") || re.hex.is_match(v) {
        return false; // an address (credentials in it have their own rule), a number
    }
    // `cache_key`, `sort-key`: any key; only what looks random is a secret
    if key == Key::Any && (v.len() < 16 || digits == 0 || v.contains([':', '/', '.', ' '])) {
        return false;
    }
    if quoted {
        let own = re.inner.replace_all(v, "");
        if own.chars().filter(|c| c.is_alphanumeric()).count() < 5 && own.len() < 6 {
            return false;
        }
        if own.contains(char::is_whitespace) {
            // a sentence shown to a person, or several values
            return digits > 0 && !re.prose.is_match(&own) && own.split_whitespace().count() <= 8;
        }
        if re.path.is_match(&own) && !own.contains(['+', '=']) && own.len() < 200 {
            return false;
        }
        let has_digit = own.chars().any(|c| c.is_ascii_digit());
        if re.word.is_match(&own) && own.chars().filter(|c| c.is_ascii_digit()).count() <= 1 && !strong(&own) {
            return false; // `"refresh-token"`, `"api_key_2"`: a name
        }
        let mixed = own.chars().any(char::is_uppercase) && own.chars().any(char::is_lowercase);
        // `password = "hunter-two"`: a password key with a value no sentence or name explains
        let odd = password && own.len() >= 8 && own.contains(['-', '_', '.', ':', '/', '?', '(', ')']);
        return has_digit || strong(&own) || (own.len() >= 24 && mixed) || odd;
    }
    if v.chars().count() < 6
        || v.starts_with(['&', '*', '!', '@', '-', '|', '>'])
        || v.contains(['(', ')', '[', ']', '{', '}', '<', '>'])
        || re.dotted.is_match(v)
        || (re.path.is_match(v) && !v.contains(['+', '=']))
    {
        return false;
    }
    if re.word.is_match(v) && digits <= 1 && !strong(v) {
        return false;
    }
    digits > 0 || strong(v)
}

#[cfg(test)]
mod tests;
