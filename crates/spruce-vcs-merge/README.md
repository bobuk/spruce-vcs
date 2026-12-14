# spruce-vcs-merge

Structural three-way merge of source files, used by [spruce](https://github.com/bobuk/spruce-vcs)'s git merge
driver. When a plain line merge conflicts, the file is parsed with tree-sitter and merged declaration by
declaration, so two changes that only touch the same lines of text stop conflicting:

- functions, methods, classes and imports added, changed or deleted on different sides;
- members of order-free lists (enum variants, match arms, struct fields, object and dict keys) added at the same spot;
- a declaration's signature changed on one side and its body on the other;
- a declaration renamed or moved on one side and changed on the other;
- JSON objects and TOML tables merged key by key.

What both sides changed stays a conflict, with markers that name the declaration and carry the base. A result is
refused, and the line merge kept, when it does not parse, keeps a line a wrong number of times, or would leave more
lines to settle than the line merge.

Languages, one cargo feature each (all on by default): `javascript` (and JSX), `typescript` (and TSX), `python`,
`rust`, `go`, `lua`, `ruby`, `json`, `toml`.

```rust
use spruce_vcs_merge::{merge, How, Mode};

// base, ours, theirs: &[u8], the three versions of the file
let r = merge("src/lib.rs", base, ours, theirs, Mode::Builtin);
match r.how {
    How::Text | How::Structural => { /* r.text: merged, no conflicts */ }
    How::Partial => { /* r.text: markers only in r.conflicts */ }
    _ => { /* the line merge's result */ }
}
```

`cargo run --release -p spruce-vcs-merge --example replay -- <repo>` replays the merges of a repository's history and
reports how many conflicts the structural merge resolves.

License: MIT.
