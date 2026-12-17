//! The part of git's attribute rules the in-process snapshot (`snapshot.rs`) needs: whether an attributes file may
//! change what `git add` stores. The ignore rules (`.gitignore`, `info/exclude`, `core.excludesFile`) are parsed and
//! matched by gix-ignore and gix-glob in `snapshot.rs`; the cases where they differ from git go to git.

/// The attributes an attributes file may set that change what `git add` stores (a filter, end-of-line
/// conversion, `ident`, an encoding), or a macro that may hide them: any of these words anywhere in the file
/// sends the snapshot to git.
pub(crate) fn attributes_may_convert(text: &[u8]) -> bool {
    const WORDS: [&[u8]; 6] = [b"filter", b"text", b"eol", b"ident", b"encoding", b"crlf"];
    let lower = text.to_ascii_lowercase();
    WORDS.iter().any(|w| lower.windows(w.len()).any(|x| x == *w))
}
