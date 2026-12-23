use std::hash::BuildHasher;

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn short(s: &str) -> &str {
    &s[..s.len().min(10)]
}

pub fn first_line(s: &str) -> &str {
    s.trim().lines().next().unwrap_or("")
}

/// One line, at most `max` chars.
pub fn one_line(s: &str, max: usize) -> String {
    let l = first_line(s);
    if l.chars().count() > max {
        let cut: String = l.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        l.to_string()
    }
}

pub fn rand_hex(n: usize) -> String {
    let h = std::collections::hash_map::RandomState::new().hash_one((std::time::SystemTime::now(), std::process::id()));
    format!("{h:016x}")[..n.min(16)].to_string()
}

fn translit(c: char) -> Option<&'static str> {
    Some(match c {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'д' => "d",
        'е' | 'ё' | 'э' => "e",
        'ж' => "zh",
        'з' => "z",
        'и' => "i",
        'й' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "h",
        'ц' => "ts",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "sch",
        'ы' => "y",
        'ю' => "yu",
        'я' => "ya",
        'ъ' | 'ь' => "",
        _ => return None,
    })
}

/// Branch-name slug: lowercase ascii, dashes, max 40 chars. Cyrillic is transliterated.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        if out.len() > 40 {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if let Some(t) = translit(c) {
            out.push_str(t);
            dash = false;
        } else if !out.is_empty() && !dash {
            out.push('-');
            dash = true;
        }
    }
    if out.len() > 40 {
        out.truncate(40);
        // don't leave half a word: cut back to the last dash if that keeps a reasonable length
        if let Some(i) = out.rfind('-').filter(|&i| i >= 16) {
            out.truncate(i);
        }
    }
    out.trim_matches('-').to_string()
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…[truncated {} bytes]", &s[..cut], s.len() - cut)
}

/// A word of a command as a POSIX shell needs it: as it is when nothing in it means anything to one.
pub fn sh_quote(w: &str) -> String {
    let plain = !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c));
    if plain { w.to_string() } else { format!("'{}'", w.replace('\'', "'\\''")) }
}

/// RFC 3339 time to milliseconds (0 if unparsable).
pub fn ts_ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.timestamp_millis()).unwrap_or(0)
}

/// Refuse data written in a format newer than this build understands.
pub fn check_format(what: &str, commit: &str, found: u32, known: u32) -> crate::error::Result<()> {
    if found > known {
        return Err(crate::error::Error::new(
            crate::error::INTEGRITY,
            "newer_format",
            format!("{what} in {commit} has format {found}; this spruce reads up to {known}: upgrade spruce"),
        ));
    }
    Ok(())
}

/// Call `step` now and then every `interval` until it returns something, or until `timeout` (if any) has passed
/// since the call (`None`). The last sleep is cut short so that the last step runs at the deadline.
/// Shared by the waiting commands (`mark watch`, `branch wait`).
pub fn poll<T>(
    timeout: Option<std::time::Duration>,
    interval: std::time::Duration,
    mut step: impl FnMut() -> crate::error::Result<Option<T>>,
) -> crate::error::Result<Option<T>> {
    let start = std::time::Instant::now();
    loop {
        if let Some(t) = step()? {
            return Ok(Some(t));
        }
        let left = timeout.map(|t| t.saturating_sub(start.elapsed()));
        if left == Some(std::time::Duration::ZERO) {
            return Ok(None);
        }
        std::thread::sleep(left.map_or(interval, |l| l.min(interval)));
    }
}

/// `f` over `items` on a few threads (as git's preload of the index): stat calls and folder listings are
/// most of a snapshot, and the file system serves them in parallel; safe mode looks at the name of every file.
/// Fewer than `min` items: on this thread (a thread costs ~20 µs to start).
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], min: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    // asked once: on Linux the answer reads the cgroup files, which costs more than the listing itself
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let threads = *THREADS.get_or_init(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(4));
    if threads < 2 || items.len() < min {
        return items.iter().map(&f).collect();
    }
    // small batches taken in turn from a shared counter, this thread working too: a thread the system leaves
    // waiting holds up one batch, not a fixed share of the work
    const BATCH: usize = 16;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut done = vec![];
        loop {
            let start = next.fetch_add(BATCH, std::sync::atomic::Ordering::Relaxed);
            if start >= items.len() {
                return done;
            }
            for (i, x) in items.iter().enumerate().skip(start).take(BATCH) {
                done.push((i, f(x)));
            }
        }
    };
    let parts: Vec<Vec<(usize, R)>> = std::thread::scope(|s| {
        let handles: Vec<_> = (1..threads).map(|_| s.spawn(work)).collect();
        let mut parts = vec![work()];
        parts.extend(handles.into_iter().map(|h| h.join().unwrap_or_default()));
        parts
    });
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for (i, r) in parts.into_iter().flatten() {
        out[i] = Some(r);
    }
    out.into_iter().map(|r| r.expect("every item mapped")).collect()
}
