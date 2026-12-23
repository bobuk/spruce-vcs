# Adding a language to the merge by declarations

What it takes, in order, with HCL (Terraform) as the example: it is in the tree, so every step can be looked at and run.
All the code below is copied from the sources and `tests/langs2_contract.rs` checks that it still is.

Everything about a language is one row of `SPECS` in `crates/spruce-vcs-merge/src/lang.rs`. The file patterns, the
`.gitattributes` lines, the merge driver, the names in conflict markers and in `spruce conflict explain`, and the warning
an agent gets while it edits all come from there. There is no second list to keep.

## 1. Is it worth it, and is it safe?

Answer these before any code, and write the answers into the table and a section of
[langs2-report.md](langs2-report.md), also when the answer is no. The contract test reads both.

- **Does the language have declarations with names?** The merge matches them by name. CSS rules and HTML elements have no
  names.
- **Does the order of two declarations matter?** If it always does (SQL statements), taking both sides' additions is a
  guess, and the language stays with the line merge. If it sometimes does, the rules must be able to tell when.
- **Is there a grammar we may ship?** It has to be on crates.io, work with the `tree-sitter` version of the workspace, and
  have an MIT or Apache-2.0 license (or another as permissive) that you have read in its repository, not only in the
  metadata of the crate. Look at the last release and the last commit too.
- **Does it read real files?** A strict language falls back to git when one of the three versions has a syntax error. Parse
  the files of some projects; when many of them fail, nobody gains anything.

For HCL: blocks and arguments have names and Terraform reads them in any order; `tree-sitter-hcl` 1.1.0 is
Apache-2.0 and maintained; of the Terraform files we took from current projects it read all. One rule was needed: `source` and `version` of
a module belong together.

## 2. The dependency and the feature

Each grammar is an optional dependency behind a cargo feature of its own, on by default. In
`crates/spruce-vcs-merge/Cargo.toml`, also add the name to `default`:

```toml
hcl = ["dep:tree-sitter-hcl"]
tree-sitter-hcl = { version = "1.1", optional = true }
```

and in `crates/spruce-vcs/Cargo.toml` the same name, passed on:

```toml
hcl = ["spruce-vcs-merge/hcl"]
```

## 3. The row

Add a variant to `Lang` and a row to `SPECS`, in the same place of both lists. The file patterns of HCL are `*.tf`,
`*.tfvars` and `*.hcl`; `not` names a file they catch that is something else, here a lock file:

```rust
    Spec {
        lang: Lang::Hcl,
        name: "hcl",
        feature: "hcl",
        patterns: &["*.tf", "*.tfvars", "*.hcl"],
        names: &[],
        not: &[".terraform.lock.hcl"],
        grammar: grammar!("hcl", tree_sitter_hcl::LANGUAGE),
        rules: HCL,
        import_key: whole,
        order_free: &[],
        header: |body, child| body.kind() == "block" && (before(body, child, &[]) || child.kind() == "block_start"),
        strict: Some(Strict {
            free: &["resource", "data", "variable", "output", "module", "provider", "attribute"],
            flat: &["body"],
            // what a module or provider is and its version are one thing
            cluster: |n, src| {
                let name = kid(n, &["identifier"]).filter(|_| n.kind() == "attribute").map(|x| text(x, src))?;
                matches!(name, "source" | "version").then(|| "attribute source".to_string())
            },
            ..STRICT
        }),
    },
```

`strict: Some(..)` is what every new language gets. It makes the merge fall back to git's exact result when anything is in
doubt. The fields of `Strict` are described where it is defined; most languages need two or three:

- `free`: the first words of the keys whose order among each other means nothing. Leave out what is evaluated from top to
  bottom.
- `slot`: names that must not be given twice by the two sides, such as a class and a record of one name.
- `cluster`: neighbours that are one declaration, such as the clauses of a function.
- `apart`: whether what both sides add at one place may stand in either order. When it is not known: `false`.

## 4. The rules

`Rules` say what each kind of node is: a comment, an import, a declaration with a name, or a scope with members. The key
is what the declaration is found by in the other versions, and what people see in the conflict markers:

```rust
const HCL: Rules =
    Rules { trivia: &["comment"], decls: &[(&["block"], Is::By(hcl_block)), (&["attribute"], Is::By(hcl_attribute))] };

/// `resource "type" "name" { ... }`: known by all of its labels.
fn hcl_block<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let labels = kids(n).take_while(|c| c.kind() != "block_start").filter(|c| c.kind() != "comment");
    let key = labels.map(|c| text(c, src)).collect::<Vec<_>>().join(" ");
    open(key, Some(n))
}

fn hcl_attribute<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    kid(n, &["identifier"]).map_or(Role::Anon, |x| Role::Entity(format!("attribute {}", text(x, src))))
}
```

To see the nodes of a file, use the playground of tree-sitter or print `root_node().to_sexp()`. Look at the text of the
nodes as well: in Scala a method without braces ends, for the grammar, behind the comment of the next one, and
that has to be put right.

Overloads get their parameter types into the key. A thing with no safe name is `Role::Anon`: a statement, kept in its order.

## 5. The tests

- `tests/langs2/hcl.txt` has the exact cases: three versions, the result and how it came about. Add the language to
  `LANGS2` in `tests/support/cases.rs` and say in `tests/langs2.rs` which kinds of case it has to have. One of HCL, in which
  both changes would be fine alone:

```text
## a module's source and version are one thing: each side changing one of them is a conflict
covers: pinned, incompatible, unsafe
how: partial
conflicts: attribute source
@@ base
module "vpc" {
  source  = "a/vpc"
  version = "1.0"
  name    = "main"
}
@@ ours
module "vpc" {
  source  = "b/vpc"
  version = "1.0"
  name    = "main"
}
@@ theirs
module "vpc" {
  source  = "a/vpc"
  version = "2.0"
  name    = "other"
}
@@ expected
module "vpc" {
<<<<<<< ours (attribute source)
  source  = "b/vpc"
  version = "1.0"
||||||| base
  source  = "a/vpc"
  version = "1.0"
=======
  source  = "a/vpc"
  version = "2.0"
>>>>>>> theirs
  name    = "other"
}
```

- `tests/support/model.rs` writes random files of the language and edits them; add how a function, a scope and a comment
  look, and the name to the `properties!` line of `tests/langs2_properties.rs`. Nearly every wrong rule showed up here first.
- `tests/fixtures/hcl/` is a small merge that git cannot do, `tests/support/samples.rs` one for every file pattern.
- `crates/spruce-vcs/tests/langs2_driver.rs` goes the whole way: `spruce init`, two tasks, a conflict, its explanation.

```sh
cargo nextest run -p spruce-vcs-merge --test langs2 --test langs2_properties --test fixtures
LANGS2_CASES=1000 cargo nextest run -p spruce-vcs-merge --test langs2_properties
cargo nextest run -p spruce-vcs --test langs2_driver
```

A failure of the random merges prints its seed; `LANGS2_SEED=<seed>` runs that one again.

## 6. Real merges

This finds what nobody thinks of. Clone some projects (`git clone --bare`) and merge again every file that conflicted there:

```sh
cargo run --release -p spruce-vcs-merge --example replay -- <repo>.git --lang hcl --dump <folder>
```

Read every clean result that differs from what was committed, against both sides. Lost, doubled or moved text is a wrong
rule: fix it and keep the case as a test. Then record at least three merges from different commits, one of them clean and
correct, in `tests/fixtures/langs2/hcl/` and `manifest.json`: the repository, the four revisions, the path, the project's
license, the commands that fetch the files, and for each clean result what you found when you read it.

```sh
cargo run --release -p spruce-vcs-merge --example replay -- --recorded crates/spruce-vcs-merge/tests/fixtures/langs2/manifest.json
cargo nextest run -p spruce-vcs-merge --test langs2_replay
```

## 7. Builds without it

Add the feature to `scripts/langs1_features.sh`: alone, in a set with others, and to the defaults. Each build has to compile
without warnings, link exactly its grammars, and leave the files of the others to git:

```sh
bash scripts/langs1_features.sh --list
bash scripts/langs1_features.sh --package spruce-vcs-merge hcl none previous-sixteen
cargo build -p spruce-vcs --no-default-features --features hcl
```

The whole matrix is run by hand before a language lands, and its output goes into the report.

## 8. The documents

A row in the table of the [configuration reference](configuration.md#code-merges-by-declarations), the feature in the README of the crate, a note
in `CHANGELOG.md` (`Lang` has a new variant), and in the report the candidate, the recorded merges and the size of the
grammar. The contract tests compare all of these with the code:

```sh
cargo nextest run -p spruce-vcs-merge --test langs1_contract --test langs2_contract
```
