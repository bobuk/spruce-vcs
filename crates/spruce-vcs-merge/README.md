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
`rust`, `go`, `lua`, `ruby`, `json`, `toml`, `java`, `kotlin`, `swift`, `c`, `cpp`, `csharp`, `php`, `scala`,
`dart`, `elixir`, `zig`, `bash`, `markdown` (sections by headings), `hcl` (Terraform), `haskell`, `r`. `PATTERNS` are the
file patterns of all of them; `Lang::all()` are those of this build. A `.h` file is read as C or as C++: with the one
grammar that reads all three versions.

All from `java` on are strict (`Lang::is_strict`): the line merge stands, byte for byte, when a
version does not parse without an error, when a declaration, an overload or an `#if` branch is ambiguous, when the order
of two additions could matter (a condition or code next to a `#define` it asks for), when one side uses a name the other
takes out, or when the parsed result lost, doubled or moved something. No macro is expanded, no
type looked up, nothing compiled. The [configuration reference of spruce](https://github.com/bobuk/spruce-vcs/blob/main/docs/configuration.md#code-merges-by-declarations)
has the constructs of each language and the limits.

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
reports how many conflicts the structural merge resolves. [How to add a
language](https://github.com/bobuk/spruce-vcs/blob/main/docs/adding-a-language.md).

License: MIT.
