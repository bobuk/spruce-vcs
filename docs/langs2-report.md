# Nine more strict languages: candidates, evidence and measurements

Which languages were looked at for the merge by declarations after those of [langs1-report.md](langs1-report.md), which
came in and which did not, and what was measured: Scala, Dart, Elixir, Zig, Bash, Markdown, HCL, Haskell and R are in. Rules and
limits are in the [configuration reference](configuration.md#code-merges-by-declarations), the way to add another one in
[adding-a-language.md](adding-a-language.md). `crates/spruce-vcs-merge/tests/langs2_contract.rs` and `langs2_replay.rs` check that
this file is complete and agrees with the code and the recorded merges.

## The ranking

Which languages are popular was taken from one published ranking, whole down to its cutoff:

- Ranking: [The RedMonk Programming Language Rankings: January 2026](https://redmonk.com/sogrady/2026/04/14/language-rankings-1-26/)
- Published: 2026-04-14
- Read: 2026-12-23
- Cutoff: the first 20 languages, with ties as the ranking has them

| Place | Language | In spruce |
|--:|---|---|
| 1 | JavaScript | `javascript` |
| 2 | Python | `python` |
| 3 | Java | `java` |
| 4 | PHP | `php` |
| 4 | C# | `csharp` |
| 6 | TypeScript | `typescript` |
| 7 | CSS | candidate CSS |
| 7 | C++ | `cpp` |
| 9 | Ruby | `ruby` |
| 10 | C | `c` |
| 11 | Swift | `swift` |
| 12 | Go | `go` |
| 13 | R | `r` |
| 14 | Shell | `bash` |
| 14 | Kotlin | `kotlin` |
| 14 | Scala | `scala` |
| 17 | PowerShell | candidate PowerShell |
| 18 | Dart | `dart` |
| 18 | Objective-C | candidate Objective-C |
| 20 | Rust | `rust` |

Lua, Elixir, Zig, Haskell, OCaml, Julia, Perl, HCL, Markdown, HTML, SQL and YAML are below the cutoff or not in the ranking;
those not there before were candidates by request.

## Candidates

- **Grammar** is the source repository at the revision that was looked at on 2026-12-22 and 23, **License** the text of the license
  there, read, not only the name in the metadata of the crate. Some crates (HTML, Julia, Markdown, Objective-C, Perl, Zig) come
  without the file; it is in their repository.
- **Released** is the date of the version named, on crates.io.
- **Code and data** is what the compiled grammar takes in a release build (`size`).
- **Not read**: versions of files with a syntax error for the grammar, in the conflicted merges found (base, ours, theirs) / in the
  files at HEAD of the same projects. A strict language leaves a file with such a version to git.

| Candidate | Files | Crate | Grammar | License | Released | Last commit | Code and data, bytes | Not read | Decision |
|---|---|---|---|---|---|---|--:|---|---|
| Scala | `*.scala` `*.sbt` | `tree-sitter-scala 0.26.15` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-scala/tree/f1a92e8da826ef8125bc20bd89cecd284d467195) | [MIT](https://github.com/tree-sitter/tree-sitter-scala/blob/f1a92e8da826ef8125bc20bd89cecd284d467195/LICENSE) | 2026-12-13 | 2026-12-15 | 4,670,855 | 0.3 / 0.0 % (`*.sbt` 4.6 / 0.0 %) | enabled |
| Dart | `*.dart` | `tree-sitter-dart 0.3.0` | [nielsenko](https://github.com/nielsenko/tree-sitter-dart/tree/cc75f92b34037bcdbc05b12b0db7fe20677306c1) | [MIT](https://github.com/nielsenko/tree-sitter-dart/blob/cc75f92b34037bcdbc05b12b0db7fe20677306c1/LICENSE) | 2026-10-25 | 2026-10-25 | 1,461,026 | 0.3 / 0.5 % | enabled |
| Elixir | `*.ex` `*.exs` | `tree-sitter-elixir 0.3.5` | [elixir-lang](https://github.com/elixir-lang/tree-sitter-elixir/tree/8361af680e6a25bd0cf2467f9134e452592fe841) | [Apache-2.0](https://github.com/elixir-lang/tree-sitter-elixir/blob/8361af680e6a25bd0cf2467f9134e452592fe841/LICENSE) | 2026-03-02 | 2026-12-21 | 1,407,254 | 15.5 / 0.1 % (`*.exs` 13.1 / 0.1 %) | enabled |
| Zig | `*.zig` | `tree-sitter-zig 1.1.2` | [tree-sitter-grammars](https://github.com/tree-sitter-grammars/tree-sitter-zig/tree/6479aa13f32f701c383083d8b28360ebd682fb7d) | [MIT](https://github.com/tree-sitter-grammars/tree-sitter-zig/blob/6479aa13f32f701c383083d8b28360ebd682fb7d/LICENSE) | 2024-12-22 | 2025-09-10 | 691,723 | 13.8 / 4.1 % | enabled |
| Bash | `*.sh` `*.bash` | `tree-sitter-bash 0.25.1` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-bash/tree/a06c2e4415e9bc0346c6b86d401879ffb44058f7) | [MIT](https://github.com/tree-sitter/tree-sitter-bash/blob/a06c2e4415e9bc0346c6b86d401879ffb44058f7/LICENSE) | 2025-12-02 | 2025-12-02 | 1,336,937 | 2.6 / 1.5 % (`*.sh` 1.9 / 1.3 %) | enabled |
| Markdown | `*.md` `*.markdown` | `tree-sitter-md 0.5.4` | [tree-sitter-grammars](https://github.com/tree-sitter-grammars/tree-sitter-markdown/tree/41ff24a6c775492c543b09228aeb98d1cd2b3a0f) | [MIT](https://github.com/tree-sitter-grammars/tree-sitter-markdown/blob/41ff24a6c775492c543b09228aeb98d1cd2b3a0f/LICENSE) | 2026-10-24 | 2026-10-24 | 689,670 | 0.3 / 0.1 % | enabled |
| HCL | `*.tf` `*.tfvars` `*.hcl` | `tree-sitter-hcl 1.1.0` | [tree-sitter-grammars](https://github.com/tree-sitter-grammars/tree-sitter-hcl/tree/64ad62785d442eb4d45df3a1764962dafd5bc98b) | [Apache-2.0](https://github.com/tree-sitter-grammars/tree-sitter-hcl/blob/64ad62785d442eb4d45df3a1764962dafd5bc98b/LICENSE) | 2025-05-16 | 2026-01-17 | 93,155 | 1.5 / 0.0 % | enabled |
| Haskell | `*.hs` | `tree-sitter-haskell 0.24.1` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-haskell/tree/97288e585b0bd44199720280d067fa35bacd81ff) | [MIT](https://github.com/tree-sitter/tree-sitter-haskell/blob/97288e585b0bd44199720280d067fa35bacd81ff/LICENSE) | 2026-09-30 | 2026-09-30 | 3,855,136 | 2.8 / 0.4 % | enabled |
| R | `*.R` `*.r` | `tree-sitter-r 1.3.0` | [r-lib](https://github.com/r-lib/tree-sitter-r/tree/58a22794466c0fc15b0d3b40531db751593721e8) | [MIT](https://github.com/r-lib/tree-sitter-r/blob/58a22794466c0fc15b0d3b40531db751593721e8/LICENSE) | 2026-06-19 | 2026-06-22 | 485,043 | 0.0 / 0.0 % | enabled |
| OCaml | `*.ml` `*.mli` | `tree-sitter-ocaml 0.26.0` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-ocaml/tree/a1c562e73ab787dcc69fdc2e5510c53bbce5364f) | [MIT](https://github.com/tree-sitter/tree-sitter-ocaml/blob/a1c562e73ab787dcc69fdc2e5510c53bbce5364f/LICENSE) | 2026-09-13 | 2026-11-07 | 12,797,162 | 0.0 / 0.3 % | rejected |
| Julia | `*.jl` | `tree-sitter-julia 0.23.1` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-julia/tree/e0f9dcd180fdcfcfa8d79a3531e11d99e79321d3) | [MIT](https://github.com/tree-sitter/tree-sitter-julia/blob/e0f9dcd180fdcfcfa8d79a3531e11d99e79321d3/LICENSE) | 2024-11-11 | 2025-11-08 | 6,205,938 | 22.1 / 4.6 % | rejected |
| Perl | `*.pl` `*.pm` `*.t` | `ts-parser-perl 2.1.4` | [tree-sitter-perl](https://github.com/tree-sitter-perl/tree-sitter-perl/tree/5298c166808f680500070244d50df47c7d6144da) | [MIT](https://github.com/tree-sitter-perl/tree-sitter-perl/blob/5298c166808f680500070244d50df47c7d6144da/LICENSE) | 2026-12-18 | 2026-12-20 | 1,660,445 | 0.0 / 0.7 % (`*.t` 39.3 %) | rejected |
| HTML | `*.html` `*.htm` | `tree-sitter-html 0.23.2` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-html/tree/73a3947324f6efddf9e17c0ea58d454843590cc0) | [MIT](https://github.com/tree-sitter/tree-sitter-html/blob/73a3947324f6efddf9e17c0ea58d454843590cc0/LICENSE) | 2024-11-11 | 2025-09-15 | 20,303 | 5.7 / 20.3 % | rejected |
| CSS | `*.css` | `tree-sitter-css 0.25.0` | [tree-sitter](https://github.com/tree-sitter/tree-sitter-css/tree/dda5cfc5722c429eaba1c910ca32c2c0c5bb1a3f) | [MIT](https://github.com/tree-sitter/tree-sitter-css/blob/dda5cfc5722c429eaba1c910ca32c2c0c5bb1a3f/LICENSE) | 2025-09-28 | 2025-09-28 | 115,221 | 94.0 / 11.5 % | rejected |
| SQL | `*.sql` | `tree-sitter-sequel 0.3.13` | [derekstride](https://github.com/derekstride/tree-sitter-sql/tree/6d4b4c1d6000050a2dc6c3fb33b30cfdd8ae6a97) | [MIT](https://github.com/derekstride/tree-sitter-sql/blob/6d4b4c1d6000050a2dc6c3fb33b30cfdd8ae6a97/LICENSE) | 2026-11-10 | 2026-12-16 | 13,368,447 | — / 88.4 % | rejected |
| YAML | `*.yml` `*.yaml` | `tree-sitter-yaml 0.7.2` | [tree-sitter-grammars](https://github.com/tree-sitter-grammars/tree-sitter-yaml/tree/a1c4812a73ec5e089de8e441fdea3a921e8d5079) | [MIT](https://github.com/tree-sitter-grammars/tree-sitter-yaml/blob/a1c4812a73ec5e089de8e441fdea3a921e8d5079/LICENSE) | 2025-10-07 | 2026-05-22 | 190,616 | 2.4 / 1.1 % (`*.yaml` 0.0 / 4.4 %) | rejected |
| PowerShell | `*.ps1` `*.psm1` `*.psd1` | `tree-sitter-powershell 0.26.6` | [airbus-cert](https://github.com/airbus-cert/tree-sitter-powershell/tree/65ea6919e816a7ac142acec7ee72757f89db8439) | [MIT](https://github.com/airbus-cert/tree-sitter-powershell/blob/65ea6919e816a7ac142acec7ee72757f89db8439/LICENSE) | 2026-10-28 | 2026-10-28 | 947,644 | 42.3 / 17.1 % (`*.psm1` 23.9 / 20.0 %) | rejected |
| Objective-C | `*.m` `*.mm` | `tree-sitter-objc 3.0.2` | [tree-sitter-grammars](https://github.com/tree-sitter-grammars/tree-sitter-objc/tree/181a81b8f23a2d593e7ab4259981f50122909fda) | [MIT](https://github.com/tree-sitter-grammars/tree-sitter-objc/blob/181a81b8f23a2d593e7ab4259981f50122909fda/LICENSE) | 2024-12-16 | 2025-01-31 | 5,308,254 | 24.4 / 6.1 % | rejected |

**Licenses and distribution.** spruce is MIT. MIT and Apache-2.0 both allow to link the grammar into a binary under another
license and to hand it on; they ask to keep their notice, as every other crate spruce is built from does. No candidate had a
license that does not fit or that could not be read, so none was rejected for that. Nothing of a rejected grammar is in
the tree or in `Cargo.lock`.

**Maintenance.** Downloads of the enabled crates from crates.io in the 90 days before 2026-12-22: Scala 2.9 million, Dart 1.4 million, Elixir 2.2 million, Zig 1.7 million, Bash 20.6 million, Markdown 2.0 million, HCL 1.7 million, Haskell 1.5 million, R 1.4 million. All load
with tree-sitter 0.25 (language ABI 14 or 15).

### Scala

- **Merge unit:** classes, traits, objects, enums, methods with their parameter types, values, types, givens, extensions and imports, also in a body by indentation (Scala 3).
- **Benefit:** the most conflicted files of all candidates: of 2,460 in 6 projects, 278 merge clean and 1,631 are left with markers in single declarations only.
- **Risks:** values are computed in their order, imports can start from names other imports bring, implicits and givens are found by type. Values, givens and statements added at one place are therefore a conflict, `lazy val` is not. The grammar counts the comments below an indented body to that body; the merge gives them to the next declaration. The biggest grammar of those enabled.
- **Decision:** enabled, with `*.sbt`: the settings of a build file are statements and merge as runs in their order.

### Dart

- **Merge unit:** classes, mixins, extensions, enums, typedefs, functions, and in them methods, getters, setters, operators, constructors and fields; imports without their `show` and `hide` lists.
- **Benefit:** of 147 conflicted files in 4 projects 43 merge clean and 80 partly; Flutter code is one class per widget with many small methods.
- **Risks:** no overloads, so names are enough; a getter and a field share a name and the merge knows that. The grammar has one maintainer. The other one, `tree-sitter-dart-orchard` 0.7.1 (MIT), left 2.7 % of the same files unread, this one 0.3 %.
- **Decision:** enabled with the grammar of the two that reads more.

### Elixir

- **Merge unit:** modules, protocols, implementations, `def` and `defmacro` by name and number of arguments with all their clauses, tests and `describe` blocks, `alias`, `import`, `require`.
- **Benefit:** of 181 conflicted files 21 merge clean and 98 partly; kept by the Elixir project itself.
- **Risks:** the clauses of a function are tried from top to bottom, so they are one declaration, and two clauses added at one place are a conflict; so are module attributes, which code below them reads. What the grammar does not read is syntax from before Elixir 1.0 in old commits.
- **Decision:** enabled; everything whose order Elixir gives a meaning stays with git.

### Zig

- **Merge unit:** functions, constants, variables, tests, and the fields and functions inside structs, enums, unions and opaques, at any depth.
- **Benefit:** declarations of a container are found by name in any order, so additions of both sides are safe; of 63 conflicted files 6 merge clean and 31 partly.
- **Risks:** Zig still changes its syntax and the last release of the grammar is two years old: newer files may not parse, and those stay git's. The fields of `packed` and `extern` containers are a layout in memory, so two at one place are a conflict there.
- **Decision:** enabled: it had to be, and what the grammar cannot read costs nothing but the benefit.

### Bash

- **Merge unit:** functions; the commands between two functions are one run, merged as a text in its place.
- **Benefit:** of 115 conflicted files 3 merge clean and 74 partly: most are libraries of functions such as nvm, asdf and rvm.
- **Risks:** a script does what it says from top to bottom, and a function counts from where it is defined. Runs of commands never mix with functions, commands added by both sides at one place are a conflict, a function defined twice is git's. Heredocs are text of the command they belong to.
- **Decision:** enabled for files with these two endings; a script without one is not asked for.

### Markdown

- **Merge unit:** a section: a heading, `#` or underlined, up to the next of the same or a higher rank, with the lower ones as its members; the text before the first heading is a piece of its own.
- **Benefit:** of 973 conflicted files 33 merge clean and 657 partly: the conflict is then in the one section both sides wrote in, not across versions of a changelog.
- **Risks:** order is what a text is made of. Two sections added at one place are never put in an order, nor are two entries of one list; a heading there twice in one parent is git's when both sides touch it; nothing is sorted.
- **Decision:** enabled with these limits; headings are taken from the grammar, not its own sections, which overlook underlined ones.

### HCL

- **Merge unit:** blocks known by all of their labels (`resource "aws_instance" "web"`), blocks in them, and arguments by name.
- **Benefit:** Terraform reads blocks and arguments in any order, so additions of both sides are safe; it is the smallest grammar as well. Of 17 conflicted files 5 merge clean and 8 partly.
- **Risks:** repeated blocks without labels (`ingress`, `provisioner`) have no name of their own: when both sides change them git's result stands. `source` and `version` of a module are one thing. `.terraform.lock.hcl` is a lock file and not merged.
- **Decision:** enabled, although no ranking has it: infrastructure lives in the repositories agents work in.

### Haskell

- **Merge unit:** a function with its signature and all its equations, data types, newtypes, classes, instances and their methods, imports by module, pragmas.
- **Benefit:** top-level bindings mean the same in any order, names are unique, and import lists conflict all the time: of 290 conflicted files 29 merge clean and 190 partly.
- **Risks:** equations are tried from top to bottom and are one declaration; a splice of Template Haskell sees only what stands above it and is not merged with an addition of the other side. Files that need CPP to parse stay git's. Second biggest grammar here.
- **Decision:** enabled: the order rules are few and can be read from the tree.

### R

- **Merge unit:** functions assigned to a name with their roxygen comments, other assignments, `test_that` blocks; other commands stay in their runs.
- **Benefit:** every file parsed; packages are files of functions and tests. Of 130 conflicted files 27 merge clean and 85 partly; place 13 of the ranking.
- **Risks:** a file runs from top to bottom: values and commands of both sides at one place are a conflict, and a function assigned twice is git's.
- **Decision:** enabled: functions can be told from what runs, as in Bash.

### OCaml

- **Merge unit:** top-level `let`, `type`, `module` and `val` items would be the unit.
- **Benefit:** 112 conflicted files in 3 projects; not in the ranking.
- **Risks:** a binding sees only what stands above it and a later one hides an earlier one of its name; `open` and `include` change what all names below them mean; every top-level binding is evaluated in its order. Whether two additions may stand in one order cannot be read from the syntax.
- **Decision:** rejected: every addition would have to be proven independent, which needs the names each one uses and what `open` brings, that is, the compiler. Merging only edits inside items would remain, for 12.8 MB, more than any grammar we ship.

### Julia

- **Merge unit:** functions with the types of their arguments would be the unit.
- **Benefit:** 190 conflicted files in 4 projects, most of them packages of small functions.
- **Risks:** a function has many methods, told apart by types that are expressions the program evaluates; two spellings can be one method, and the later one replaces the earlier. `include`, macros and constants run from top to bottom.
- **Decision:** rejected: that two methods are different cannot be told from their text, so the key of the most common declaration would be a guess; and more than a fifth of the conflicted versions do not parse with a release from 2024.

### Perl

- **Merge unit:** each `sub` by its name inside its `package` would be the unit.
- **Benefit:** 114 conflicted files in 4 projects; not in the ranking.
- **Risks:** `use` and `BEGIN` run while the file is still being read and change how the rest of it is read; prototypes above a call decide how the call parses; a package lasts until the next `package` line. Another grammar, `tree-sitter-perl` 1.1.2 (MIT, github.com/ganezdragon/tree-sitter-perl), needs tree-sitter 0.26, which the workspace does not have.
- **Decision:** rejected: what a line means depends on code above it that has already run, so a moved or added `sub` can change its neighbours without a syntax error, and the check of the result would not see it.

### HTML

- **Merge unit:** elements; only those with an `id` would have a name.
- **Benefit:** 342 conflicted files in 9 projects; the grammar is tiny.
- **Risks:** elements have no names, their order is what the reader sees, and blanks between them can matter. A fifth of the current files do not parse, templates (Liquid) among them, which no HTML grammar reads.
- **Decision:** rejected: without names there is nothing to match by, and two elements added at one place always have an order that only the author knows. That is the case the line merge already reports.

### CSS

- **Merge unit:** each rule by its selector, inside its `@media` block, would be the unit.
- **Benefit:** 234 conflicted files in 5 projects; place 7 of the ranking.
- **Risks:** of two rules with the same weight the later one wins, whatever their selectors are: which elements both meet is not in the file. The same selector often stands in a file many times. Conflicted versions are full of hacks for old browsers the grammar takes for errors.
- **Decision:** rejected: the order of rules is their meaning, so rules added by both sides at one place, the case this merge is for, can never be put in an order safely.

### SQL

- **Merge unit:** statements; only `CREATE` and `ALTER` have a name to match by.
- **Benefit:** no conflicted file in the histories searched; migrations are new files, as a rule.
- **Risks:** statements run in their order, each on the state the one before left: see below. Every database has a dialect of its own, and 38 of 43 files did not parse.
- **Decision:** rejected: a file of statements is a program in which every line depends on those above it. There is no subset to allow either: also two `CREATE TABLE` can depend on each other by a foreign key, a trigger or a transaction around them. And 13.4 MB for a grammar that reads one file in nine.

### YAML

- **Merge unit:** keys of mappings would be the unit, as in JSON.
- **Benefit:** 301 conflicted files in the histories searched, most of them CI files and lists of dependencies.
- **Risks:** where a key belongs is said by blanks alone, an anchor counts for the text below it, of two merge keys the first wins, entries of lists have an order and no name: see below. A wrong result parses as well as a right one, so the last check of the merge sees nothing.
- **Decision:** rejected: no subset was found that can be recognized from the file alone. Mappings of unique plain keys without anchors, tags and lists would come closest, but whether the order of keys counts (steps, rules, routes, overrides) is up to the program that reads the file.

### PowerShell

- **Merge unit:** functions, with runs of commands between them as in Bash.
- **Benefit:** 137 conflicted files in 4 projects; place 17 of the ranking.
- **Risks:** the rules of Bash would do. The grammar finds errors in one of six current files, and in more of the older ones.
- **Decision:** rejected for now: in 42 % of the conflicted versions the grammar finds a syntax error, so most files would be git's anyway. To be looked at again when the grammar reads nearly all current files.

### Objective-C

- **Merge unit:** methods inside `@implementation` and `@interface`, functions, as in C.
- **Benefit:** 208 conflicted files in 4 projects; place 18 of the ranking.
- **Risks:** all that holds for the preprocessor in C, and headers `*.h` that C, C++ and Objective-C share: a third grammar would have to agree on each. `*.m` is MATLAB too.
- **Decision:** rejected: a quarter of the conflicted versions do not parse, the grammar has had no release for two years, and a third language for `*.h` would take merges away from C and C++, where two grammars have to agree today.

## Why YAML and SQL stay line-based

An exception would need a subset that can be recognized from the file alone and in which keeping both sides' additions, ours
first, is always right. None was found, so there is none, for any file of the two: git gives them to its own merge (no
`.gitattributes` line), and `merge` and the driver return its bytes. These cases are merged in
`crates/spruce-vcs-merge/tests/langs2.rs` and compared with the line merge:

| Format | Unsafe case | Why both additions cannot just be kept |
|---|---|---|
| YAML | steps run in the order they stand in | A test before the migration or after it are two different pipelines; both files are valid |
| YAML | a key under another parent is another key, and only blanks say which | Put together line by line, the key of one side lands in the mapping of the other or ends it |
| YAML | an alias means the anchor above it | A second anchor of the same name between an anchor and its alias changes what the alias stands for |
| YAML | of two merge keys the first one wins | Both orders are valid YAML with different values, and some parsers refuse both |
| SQL | two migrations in one file run one after the other | After the rename the other statement alters a table that is gone, in the other order it works |
| SQL | an index needs the column another statement adds | Ours first gives an index on a column that is not there yet |
| SQL | columns of a table have an order, and INSERT without names goes by it | Which of the two new columns takes the second value depends on their order |

## Build time and binary size

- Baseline revision: `c0d101458ebc5ac42a2a4c58139120413236a6ab` (`main` before this work)
- Measured revision: `e29147f7ff1864aa5b5fb2aada814306270d87f9` (branch `cm/langs2-01`)
- What was measured is what landed as long as `git rev-parse <landing>:crates/spruce-vcs-merge/src` gives
  `cabeb92c718fe21d99219585c8e807390d022e1e`: later commits of the branch change documents and tests only.
  Afterwards `main` was merged into the branch: the code of other tickets it brought is in neither build

Each run is one clean release build in a target directory that did not exist before, from an export of the revision:

```sh
git archive <revision> | tar x -C src
cd src && CARGO_TARGET_DIR=<new, empty> CARGO_INCREMENTAL=0 \
  cargo build --release --locked --offline -p spruce-vcs
stat -c %s <target>/release/spruce
```

- CPU: AMD Ryzen 9 7950X3D, 32 threads
- OS: Linux 7.0.0-44-generic, target directories on tmpfs
- rustc: 1.100.1 (20ddd0171), LLVM 23.1.5
- cargo: 1.100.1
- C compiler: cc 15.2.0
- Linker: ld 2.46
- Profile: `release`, as the workspace has it (no settings of its own)
- Cache: no sccache or ccache; crates already downloaded, nothing compiled
- Other load: the machine is shared; load averages at the start were 13 to 29, so the two builds took turns

2026-12-23T10:49:36Z to 2026-12-23T10:56:18Z (UTC), one before and one after in turn:

| Pair | Build | Elapsed, s | User, s | System, s | Binary, bytes | Load at start |
|---|---|--:|--:|--:|--:|--:|
| 1 | before | 51.9 | 241.4 | 14.8 | 45,082,128 | 16.66 |
| 1 | after | 35.8 | 199.6 | 15.2 | 59,689,952 | 26.68 |
| 2 | before | 34.0 | 189.1 | 11.7 | 45,082,128 | 20.04 |
| 2 | after | 38.3 | 215.3 | 16.8 | 59,689,952 | 18.05 |
| 3 | before | 39.6 | 210.2 | 13.2 | 45,082,128 | 15.90 |
| 3 | after | 52.5 | 273.8 | 21.8 | 59,689,952 | 18.26 |
| 4 | before | 32.5 | 180.9 | 11.5 | 45,082,128 | 28.68 |
| 4 | after | 34.4 | 193.3 | 17.2 | 59,689,952 | 20.16 |
| 5 | before | 32.1 | 176.3 | 11.0 | 45,082,128 | 15.09 |
| 5 | after | 43.5 | 241.3 | 18.8 | 59,689,952 | 13.44 |

| | Before | After | Difference | |
|---|--:|--:|--:|--:|
| Elapsed, s (median) | 34.0 | 38.3 | +4.3 | +12.6 % |
| Processor time, s (median) | 200.8 | 232.1 | +31.3 | +15.6 % |
| Binary, bytes | 45,082,128 | 59,689,952 | +14,607,824 | +32.4 % |

The binary has the same bytes in every run of one revision. The times depend on what else the machine did; the processor
time is the steadier of the two.

Most of the difference is the parse tables of the grammars, compiled from C. Code and data of each grammar's library in a
release build (`size`), which is about what leaving out its feature saves:

| Grammar | Crate | Code and data, bytes |
|---|---|--:|
| Scala | tree-sitter-scala 0.26.15 | 4,670,855 |
| Dart | tree-sitter-dart 0.3.0 | 1,461,026 |
| Elixir | tree-sitter-elixir 0.3.5 | 1,407,254 |
| Zig | tree-sitter-zig 1.1.2 | 691,723 |
| Bash | tree-sitter-bash 0.25.1 | 1,336,937 |
| Markdown | tree-sitter-md 0.5.4 | 689,670 |
| HCL | tree-sitter-hcl 1.1.0 | 93,155 |
| Haskell | tree-sitter-haskell 0.24.1 | 3,855,136 |
| R | tree-sitter-r 1.3.0 | 485,043 |

## Builds with grammars left out

`scripts/langs1_features.sh`, run whole on the same machine at `921dbe62` with the same tools, one process per
package (`bash scripts/langs1_features.sh --offline --package spruce-vcs-merge`, and the same with `spruce-vcs`); both ended with
exit code 0. Each row is a build without warnings; the number of grammar crates `cargo tree` resolves, which must be exactly
those of the features; and tests that run in that very build (for `spruce-vcs-merge` the contract, exact, seeded and recorded
merges of `langs1` and `langs2`; for `spruce-vcs` `langs1_driver` and `langs2_driver` with the built binary): files of the features
merge by declarations, files of the others come out as git's line merge.

| Package | Set | Features | Build | Grammars resolved | Recognition |
|---|---|---|---|--:|---|
| spruce-vcs-merge | defaults | javascript,typescript,python,rust,go,lua,ruby,json,toml,java,kotlin,swift,c,cpp,csharp,php,scala,dart,elixir,zig,bash,markdown,hcl,haskell,r | ok | 25 | ok |
| spruce-vcs-merge | none | (none) | ok | 0 | ok |
| spruce-vcs-merge | java | java | ok | 1 | ok |
| spruce-vcs-merge | kotlin | kotlin | ok | 1 | ok |
| spruce-vcs-merge | swift | swift | ok | 1 | ok |
| spruce-vcs-merge | c | c | ok | 1 | ok |
| spruce-vcs-merge | cpp | cpp | ok | 1 | ok |
| spruce-vcs-merge | csharp | csharp | ok | 1 | ok |
| spruce-vcs-merge | php | php | ok | 1 | ok |
| spruce-vcs-merge | previous-nine | javascript,typescript,python,rust,go,lua,ruby,json,toml | ok | 9 | ok |
| spruce-vcs-merge | new-seven | java,kotlin,swift,c,cpp,csharp,php | ok | 7 | ok |
| spruce-vcs-merge | mixed-1 | python,json,java,cpp | ok | 4 | ok |
| spruce-vcs-merge | mixed-2 | rust,toml,c,csharp | ok | 4 | ok |
| spruce-vcs-merge | mixed-3 | typescript,go,kotlin,swift,php | ok | 5 | ok |
| spruce-vcs-merge | scala | scala | ok | 1 | ok |
| spruce-vcs-merge | dart | dart | ok | 1 | ok |
| spruce-vcs-merge | elixir | elixir | ok | 1 | ok |
| spruce-vcs-merge | zig | zig | ok | 1 | ok |
| spruce-vcs-merge | bash | bash | ok | 1 | ok |
| spruce-vcs-merge | markdown | markdown | ok | 1 | ok |
| spruce-vcs-merge | hcl | hcl | ok | 1 | ok |
| spruce-vcs-merge | haskell | haskell | ok | 1 | ok |
| spruce-vcs-merge | r | r | ok | 1 | ok |
| spruce-vcs-merge | previous-sixteen | javascript,typescript,python,rust,go,lua,ruby,json,toml,java,kotlin,swift,c,cpp,csharp,php | ok | 16 | ok |
| spruce-vcs-merge | new-nine | scala,dart,elixir,zig,bash,markdown,hcl,haskell,r | ok | 9 | ok |
| spruce-vcs-merge | mixed-4 | python,json,c,scala,bash,markdown | ok | 6 | ok |
| spruce-vcs-merge | mixed-5 | rust,java,elixir,zig,hcl,r | ok | 6 | ok |
| spruce-vcs | defaults | javascript,typescript,python,rust,go,lua,ruby,json,toml,java,kotlin,swift,c,cpp,csharp,php,scala,dart,elixir,zig,bash,markdown,hcl,haskell,r | ok | 25 | ok |
| spruce-vcs | none | (none) | ok | 0 | ok |
| spruce-vcs | java | java | ok | 1 | ok |
| spruce-vcs | kotlin | kotlin | ok | 1 | ok |
| spruce-vcs | swift | swift | ok | 1 | ok |
| spruce-vcs | c | c | ok | 1 | ok |
| spruce-vcs | cpp | cpp | ok | 1 | ok |
| spruce-vcs | csharp | csharp | ok | 1 | ok |
| spruce-vcs | php | php | ok | 1 | ok |
| spruce-vcs | previous-nine | javascript,typescript,python,rust,go,lua,ruby,json,toml | ok | 9 | ok |
| spruce-vcs | new-seven | java,kotlin,swift,c,cpp,csharp,php | ok | 7 | ok |
| spruce-vcs | mixed-1 | python,json,java,cpp | ok | 4 | ok |
| spruce-vcs | mixed-2 | rust,toml,c,csharp | ok | 4 | ok |
| spruce-vcs | mixed-3 | typescript,go,kotlin,swift,php | ok | 5 | ok |
| spruce-vcs | scala | scala | ok | 1 | ok |
| spruce-vcs | dart | dart | ok | 1 | ok |
| spruce-vcs | elixir | elixir | ok | 1 | ok |
| spruce-vcs | zig | zig | ok | 1 | ok |
| spruce-vcs | bash | bash | ok | 1 | ok |
| spruce-vcs | markdown | markdown | ok | 1 | ok |
| spruce-vcs | hcl | hcl | ok | 1 | ok |
| spruce-vcs | haskell | haskell | ok | 1 | ok |
| spruce-vcs | r | r | ok | 1 | ok |
| spruce-vcs | previous-sixteen | javascript,typescript,python,rust,go,lua,ruby,json,toml,java,kotlin,swift,c,cpp,csharp,php | ok | 16 | ok |
| spruce-vcs | new-nine | scala,dart,elixir,zig,bash,markdown,hcl,haskell,r | ok | 9 | ok |
| spruce-vcs | mixed-4 | python,json,c,scala,bash,markdown | ok | 6 | ok |
| spruce-vcs | mixed-5 | rust,java,elixir,zig,hcl,r | ok | 6 | ok |

## Recorded merges

Real merges from public repositories whose file conflicts in git's line merge. The versions are in
`crates/spruce-vcs-merge/tests/fixtures/langs2/`, with a `manifest.json` that has the repository, the four revisions, the
path, the license and the commands that fetch the files again. The folder is not in the published packages. Both algorithms run on
exactly these files, with no network:

```sh
cargo run --release -p spruce-vcs-merge --example replay -- --recorded crates/spruce-vcs-merge/tests/fixtures/langs2/manifest.json
```

| Language | Cases | Conflicts, line merge | Conflicts, by declarations | Clean, line merge | Clean, by declarations | Partial | Same as committed | Different | Parse failures |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| bash | 4 | 4 | 1 | 0 | 3 | 1 | 1 | 2 | 0 |
| dart | 4 | 5 | 1 | 0 | 3 | 1 | 1 | 2 | 0 |
| elixir | 4 | 4 | 1 | 0 | 3 | 1 | 1 | 2 | 0 |
| haskell | 4 | 4 | 1 | 0 | 3 | 1 | 2 | 1 | 0 |
| hcl | 4 | 4 | 1 | 0 | 3 | 1 | 2 | 1 | 0 |
| markdown | 6 | 6 | 1 | 0 | 5 | 1 | 3 | 2 | 0 |
| r | 4 | 4 | 1 | 0 | 3 | 1 | 1 | 2 | 0 |
| scala | 4 | 5 | 1 | 0 | 3 | 1 | 2 | 1 | 0 |
| zig | 4 | 5 | 2 | 0 | 3 | 1 | 1 | 2 | 0 |

"Conflicts" counts the conflicts left in all files together. "Partial" is merged with conflict markers around single
declarations only; "Same as committed" and "Different" divide the clean results. One case per language was picked
because it does not merge clean. The cases are examples chosen from the histories below, not a sample: they do not say
how often a merge is resolved.

Every clean result was read against both sides and against the commit before it was counted. All are correct; none is a
wrong resolution. The verdicts, case by case:

| Case | Merge | File | By declarations | Verdict |
|---|---|---|---|---|
| `scala/cats-flat-map` | [d0e0fcf3ab](https://github.com/typelevel/cats/commit/d0e0fcf3abba992f8a38b840acb507cfa97a762b) | `core/src/main/scala/cats/FlatMap.scala` | structural | Ours drops the @typeclass annotation from the trait and adds a companion object at the end, theirs writes a comment right above that annotation. The comment stands on the trait without the annotation, and the object is there. |
| `scala/cats-std-tests` | [17eee1759b](https://github.com/typelevel/cats/commit/17eee1759be7dfd70da6a9d98f2bcca7ee3ad76b) | `tests/src/test/scala/cats/tests/StdTests.scala` | structural | Correct. Ours adds two imports, a name to the import of the laws and four tests, theirs removes most imports and changes the parent of the class. The result has all of it; the person who merged left out the two imports of ours, which the new parent makes unnecessary. |
| `scala/sbt-unidoc-build` | [e3f99d39cb](https://github.com/sbt/sbt/commit/e3f99d39cbade477ade254ba08cdb317df4f4eba) | `sbt-app/src/sbt-test/plugins/unidoc/build.sbt` | structural | A build file: theirs changes the setting scalaVersion on the first line, ours the setting scalacOptions on the second. The result has both new values, each setting once and in its place. |
| `scala/cats-bifunctor-syntax` | [854ab9f0fd](https://github.com/typelevel/cats/commit/854ab9f0fdc26d833a79cd2c90a9fd6d5e766145) | `core/src/main/scala/cats/syntax/bifunctor.scala` | partial | not clean: nothing to judge |
| `dart/drift-test-utils` | [3744fa0601](https://github.com/simolus3/drift/commit/3744fa06011f00b1c563df7ee9e12385a857a7a5) | `drift/test/test_utils/test_utils.dart` | structural | Both sides add the import of drift, ours another one too, and each adds its own declarations at the end of the file: ours a function and two classes, theirs the class CustomTable. The shared import is there once, all declarations follow, ours first. |
| `dart/drift-dev-helper` | [b16b5ad2c2](https://github.com/simolus3/drift/commit/b16b5ad2c228ff706065c9bf0af0ea82d653d2d8) | `drift/lib/src/drift_dev_helper.dart` | structural | Correct. Theirs adds JsonTypeConverter2 to the names of the first export, ours adds two exports behind it. The result has the three exports with the three names; the commit in addition takes JsonTypeConverter out of the list, which neither side did. |
| `dart/flame-render-flip` | [8e9c16b619](https://github.com/flame-engine/flame/commit/8e9c16b61973057a728a184c59aee6814701e714) | `doc/examples/render_flip/lib/main.dart` | structural | Correct. Ours moves the method buildAnimation and the constructor below onLoad, theirs changes size.width to size.x in the one and the parameter type in the other. The changes went along to the new places; the commit has the old size.width again in the moved method, though size is a Vector2 there. |
| `dart/flame-sprites-example` | [0851efa7df](https://github.com/flame-engine/flame/commit/0851efa7dfc79caa2a2bfe55e99c793212f6d504) | `doc/examples/sprites/lib/main.dart` | partial | not clean: nothing to judge |
| `elixir/credo-unused-path-operation` | [d241c965d1](https://github.com/rrrene/credo/commit/d241c965d10469e38121f23f320ab4c45aea4c45) | `lib/credo/check/warning/unused_path_operation.ex` | structural | Theirs replaces the module attributes on top by options of `use` and moves the alias up, ours takes the default of the second parameter out of run/2 right below them. The result has the new top and the new head of the function. |
| `elixir/credo-parentheses-collector` | [857ec33094](https://github.com/rrrene/credo/commit/857ec33094b01789eb0ebcd5175d13c621ca9f22) | `test/credo/check/consistency/space_in_parentheses/collector_test.exs` | structural | Correct. Ours indents the samples in three module attributes, theirs adds a fourth attribute between them and extends two tests. The result has the indented samples, the new one as theirs wrote it, and the tests; the commit in addition renames the new attribute and indents its text. |
| `elixir/absinthe-lexer-test` | [2777667f99](https://github.com/absinthe-graphql/absinthe/commit/2777667f990e90a8b5c2d29447f2013289523f1f) | `test/absinthe/lexer_test.exs` | structural | Correct. Each side adds a test at the end of the module, ours with two private functions, theirs with a @tag and a comment that belong to its test. All are kept, ours first; the commit has theirs first. Tests do not depend on their order. |
| `elixir/phoenix-supervisor` | [dc6985a961](https://github.com/phoenixframework/phoenix/commit/dc6985a96139bcb36da410b4dc6fd01bb5bd25fa) | `lib/phoenix/supervisor.ex` | partial | not clean: nothing to judge |
| `zig/zls-root` | [2dffa9ef25](https://github.com/zigtools/zls/commit/2dffa9ef25c2cff53b7a7270014aef8e25cb71eb) | `src/zls.zig` | structural | Correct. Each side adds a public import at the end of the file, ours also a comptime block. All are kept, ours first; the commit has the import of theirs above. The order of declarations in a container means nothing in Zig. |
| `zig/std-fs` | [6f7968f165](https://github.com/ziglang/zig/commit/6f7968f1658ef92fb878f0284af7761aaaa3e71a) | `lib/std/fs.zig` | structural | Both sides remove the import of wasi, theirs also rewrites the three base64 constants right below it with new comments. The import is gone, the constants are those of theirs, and the blank lines too. |
| `zig/tigerbeetle-ci` | [6dffee2290](https://github.com/tigerbeetle/tigerbeetle/commit/6dffee2290c09d14d80bd4a885ad76c01aa12d03) | `src/scripts/ci.zig` | structural | Correct. Ours moves two of the imports and adds a language with its conditions, theirs changes what the constant Shell, one of the two, is. The result has the new Shell at the place ours gave it; the commit differs only in where the import of builtin stands. |
| `zig/tigerbeetle-bloom-filter` | [816eb759b2](https://github.com/tigerbeetle/tigerbeetle/commit/816eb759b2828e8217d34f5fc8301cc93d151808) | `src/lsm/bloom_filter.zig` | partial | not clean: nothing to judge |
| `bash/asdf-test-helpers` | [2a058af9eb](https://github.com/asdf-vm/asdf/commit/2a058af9eb784318e6bb43352e7d6147f22d361f) | `test/test_helpers.bash` | structural | Correct. Ours adds the function install_mock_legacy_plugin at the place where theirs adds install_mock_plugin_repo, and another one further down. All three are there whole, ours first; the commit differs in one more blank line. |
| `bash/dune-update-lmdb` | [ed7eebfb77](https://github.com/ocaml/dune/commit/ed7eebfb777015aab61b9a65c9226888c7ff61dd) | `vendor/update-ocaml-lmdb.sh` | structural | Two assignments on top of a script: both sides set the same new version, ours also changes lmdb_version on the next line. Only ours changed that run of commands beyond what both did, and the result is that run, in its order. |
| `bash/asdf-utils` | [18ed5c106a](https://github.com/asdf-vm/asdf/commit/18ed5c106af64f22428d1947bf569ee88c2efe05) | `lib/utils.sh` | structural | Correct. Each side adds functions at the end of the file, theirs one more in the middle, and each changes another place inside existing functions. All functions are there once and whole, ours first; the commit differs in two doubled blank lines. |
| `bash/asdf-version-command` | [ed3a029e86](https://github.com/asdf-vm/asdf/commit/ed3a029e867a4ec65f8a3234e216e430c37c647b) | `lib/commands/version_commands.sh` | partial | not clean: nothing to judge |
| `markdown/dokku-clients` | [5df1d77c04](https://github.com/dokku/dokku/commit/5df1d77c041497a297fe10a5706472f2a547925f) | `docs/community/clients.md` | structural | Ours removes the section about Dokkufy, theirs the one about DokkuClient right above it. Both sections are gone whole, with their code blocks, and the sections around them are as they were. |
| `markdown/dio-changelog` | [5e3eb797a4](https://github.com/cfug/dio/commit/5e3eb797a4202b9aca0acc74d325c10523b79584) | `dio/CHANGELOG.md` | structural | A changelog where both sides turn the first line, which was no heading for want of a blank, into the heading of 3.0.7, and ours puts the version 3.0.8 above it. The new version is on top, 3.0.7 is there once. |
| `markdown/flame-changelog` | [82b06e01e8](https://github.com/flame-engine/flame/commit/82b06e01e82c0b4a8931f47bda089e9e1bde7841) | `CHANGELOG.md` | structural | Both sides release 0.11.2 with the same entries and shorten one entry of 0.11.1, ours has 0.12.0 on top of that. The versions stand in the order 0.12.0, 0.11.2, 0.11.1, each once with its own entries. |
| `markdown/dplyr-news` | [5a4997b6f0](https://github.com/tidyverse/dplyr/commit/5a4997b6f08b2f9dc2f48c26fc0e50e2feba7970) | `NEWS.md` | structural | Correct. Theirs writes an entry directly under the heading of the version, ours opens a section Bug fixes there. The entry stays where theirs has it, above the new section, in the same version; the person who merged moved it into that section and reworded the other one. |
| `markdown/cats-effect-faq` | [c8fe101074](https://github.com/typelevel/cats-effect/commit/c8fe101074448cecb6c853477e0528fda12f3ac6) | `docs/faq.md` | structural | Correct. Theirs changes a code block and adds a section of level three below it, ours a section of level two at the end of the file. Both are whole and the first one stays below its parent; in the commit the closing fence of its code block slipped behind the note that follows it. |
| `markdown/dataframes-main-types` | [b293dd7268](https://github.com/JuliaData/DataFrames.jl/commit/b293dd7268da844c0b0d61bb409937a3f6bd2b86) | `docs/src/lib/maintypes.md` | partial | not clean: nothing to judge |
| `hcl/govuk-asset-master` | [e777f09e50](https://github.com/alphagov/govuk-aws/commit/e777f09e503ae951839d2f6f858dd731f6076669) | `terraform/projects/app-asset-master/main.tf` | structural | Ours adds two variables and a data source, theirs one variable at the same place, a new required_version and an instance type taken from that variable. All variables are there, ours first, and each resource has the change made to it. |
| `hcl/govuk-docker-management` | [6e3b5a56e1](https://github.com/alphagov/govuk-aws/commit/6e3b5a56e1c324bfabdf0a029b3c9d35dc04b922) | `terraform/projects/app-docker-management/main.tf` | structural | Ours adds two variables and a data source and points one DNS record at them, theirs adds the variable instance_type and uses it in the module. The variables stand together, ours first; record and module have their new values. |
| `hcl/govuk-draft-frontend` | [a0bf378480](https://github.com/alphagov/govuk-aws/commit/a0bf378480f599f161e06f45831ae228f7c1c9af) | `terraform/projects/app-draft-frontend/main.tf` | structural | Correct. Ours adds two variables and a data source and changes three resources, theirs adds the variable of a volume size and an argument that uses it. All are there; the commit has the variable of theirs above those of ours. Terraform reads variables in any order. |
| `hcl/modernisation-platform-ram` | [cbc38a4f7b](https://github.com/ministryofjustice/modernisation-platform/commit/cbc38a4f7bffb783ea9f58d29745e710166cb5a2) | `terraform/modules/ram-principal-association/main.tf` | partial | not clean: nothing to judge |
| `haskell/purescript-kinds` | [3c1ed14cdf](https://github.com/purescript/purescript/commit/3c1ed14cdffc8c6fff12da48c8cf460e158cf15b) | `src/Language/PureScript/Kinds.hs` | structural | Theirs drops the CPP pragma and an import under #if and adds the Prelude of compat, ours removes the import right behind that #if and changes a constructor. The result has neither of the two old imports and has the new constructor. |
| `haskell/yesod-core-handler` | [6830a9840c](https://github.com/yesodweb/yesod/commit/6830a9840ccf3ad4a3f55e8c929024379acdf99c) | `yesod-core/Yesod/Core/Class/Handler.hs` | structural | Correct. Ours rewrites the class and its instances and adds the import of MonadLogger, theirs takes liftIO and MonadIO from another module on the next line. Both imports are there; the person who merged removed the one of theirs, which the new code no longer uses. |
| `haskell/stack-runner` | [cfb96c251e](https://github.com/commercialhaskell/stack/commit/cfb96c251e5676bca01208ba19eb8cbe32812cb7) | `src/Stack/Types/Runner.hs` | structural | Ours removes a field of the record with its long comment, two imports and a line of a function, theirs adds a field, a lens, an import and a parameter. In the record, the import list and the function each side has its own change. |
| `haskell/stack-ide` | [a0d2857c28](https://github.com/commercialhaskell/stack/commit/a0d2857c28d40ae636446d0f82ae711c3db284b0) | `src/Stack/IDE.hs` | partial | not clean: nothing to judge |
| `r/ggplot2-scale-binned` | [77f6aaf7ad](https://github.com/tidyverse/ggplot2/commit/77f6aaf7adb5543ff3bc1f28e3f2299b9c40fa05) | `tests/testthat/test-scale-binned.R` | structural | Each side adds two calls of test_that at the end of the file. All four tests are there whole, ours first, each with a blank line in front of it. |
| `r/dplyr-mutate-windowed` | [5dfc539553](https://github.com/tidyverse/dplyr/commit/5dfc539553d703074eee61d6f929bc1dbeec3d37) | `inst/tests/test-mutate-windowed.R` | structural | Correct. Ours adds a test for row_number, theirs one for the cumulative functions at the same place and a column in the data frame on top. Both tests are there, ours first, and the new column; the commit has one more blank line inside a test. |
| `r/ggplot2-position` | [3e842332bb](https://github.com/tidyverse/ggplot2/commit/3e842332bb6d3e86c1bf95c2f0c195242499a4a2) | `R/position-.R` | structural | Correct. Ours adds the function is_position, theirs is.position at the same place and new methods in the object above. Both functions are there with their roxygen comments; the person who merged moved is.position to a file of deprecated functions. |
| `r/dplyr-order-by` | [57150cf0dc](https://github.com/tidyverse/dplyr/commit/57150cf0dc6305de84e7d29019b2d7450ac23a39) | `R/order-by.R` | partial | not clean: nothing to judge |

## Histories searched for these cases

While the rules were written, the merges of public repositories were run again, and the files whose line merge conflicts were
merged again after each change. With the measured revision:

| Language | Files | Clean, by declarations | Same as committed | Partial | Line merge kept | of these, a version does not parse |
|---|--:|--:|--:|--:|--:|--:|
| bash | 115 | 3 | 1 | 74 | 38 | 3 |
| dart | 147 | 43 | 15 | 80 | 24 | 1 |
| elixir | 181 | 21 | 13 | 98 | 62 | 35 |
| haskell | 290 | 29 | 19 | 190 | 71 | 13 |
| hcl | 17 | 5 | 2 | 8 | 4 | 0 |
| markdown | 973 | 33 | 20 | 657 | 283 | 3 |
| r | 130 | 27 | 11 | 85 | 18 | 0 |
| scala | 2460 | 278 | 148 | 1631 | 551 | 23 |
| zig | 63 | 6 | 2 | 31 | 26 | 9 |
| all | 4376 | 445 | 231 | 2854 | 1077 | 87 |

- The 64 repositories, all on github.com, those of the rejected candidates included: absinthe-graphql/absinthe,
  AFNetworking/AFNetworking, alphagov/govuk-aws, asdf-vm/asdf, Bash-it/bash-it, bats-core/bats-core, cfug/dio,
  chocolatey/choco, circe/circe, cloudposse/terraform-aws-components, CocoaLumberjack/CocoaLumberjack,
  commercialhaskell/stack, dahlbyk/posh-git, dokku/dokku, elixir-ecto/ecto, elixir-lang/elixir, felangel/bloc,
  flame-engine/flame, FluxML/Flux.jl, h5bp/html5-boilerplate, haskell/cabal, heartcombo/devise, hexpm/hexpm,
  http4s/http4s, jekyll/jekyll, JuliaData/DataFrames.jl, JuliaPlots/Plots.jl, JuliaStats/Distributions.jl,
  localsend/localsend, ministryofjustice/modernisation-platform, mirage/mirage, mitchellh/libxev, mojolicious/mojo,
  movabletype/movabletype, nvm-sh/nvm, ocaml/dune, ocaml/merlin, PerlDancer/Dancer2, pester/Pester,
  phoenixframework/phoenix, playframework/playframework, purescript/purescript, pyenv/pyenv, r-lib/devtools,
  ReactiveCocoa/ReactiveCocoa, rrousselGit/riverpod, rrrene/credo, rubocop/rubocop, rvm/rvm, sbt/sbt,
  ScoopInstaller/Scoop, SDWebImage/SDWebImage, simolus3/drift, terraform-aws-modules/terraform-aws-eks,
  terraform-aws-modules/terraform-aws-vpc, tidyverse/dplyr, tidyverse/ggplot2, tigerbeetle/tigerbeetle,
  twbs/bootstrap, typelevel/cats, typelevel/cats-effect, yesodweb/yesod, ziglang/zig, zigtools/zls. To repeat it:
  `cargo run --release -p spruce-vcs-merge --example replay -- <clone> --lang <language> --dump <folder>`; histories
  go on, so later clones hold more merges.
- Of the 173 clean results that differ from the commit by more than blanks, all were compared with it and both sides, but for Scala,
  where it was every third. The person who merged had added, sorted or reworded something, or placed additions in another order.
  Wrong ones found on the way became a rule and a test: a comment on top of a script kept twice, statements of one side behind a
  value the other side added. In the final state no lost, doubled or moved code was found; this is a reading of diffs,
  no build or test run of those projects.
- What such a reading does find, and no merge of text can: two sides that do not fit each other. In http4s ours removed an import and
  theirs added a line that needs it, each fine alone; git takes both without a conflict when they stand further apart.
- Not every case of this table has a verdict of its own; only the recorded ones above do, and only they are repeated by
  the tests.
- For the rejected candidates only the share of files their grammar reads was counted, on the same histories.

## The sixteen languages before these

2,682 conflicted files of theirs, from 22 public histories (14 of the list above, and fmtlib/fmt, gin-gonic/gin,
luarocks/luarocks, pallets/flask, psf/requests, trpc/trpc, twigphp/Twig and vuejs/core), were merged in 4
combinations of their versions with the crate of the baseline and with this one: 10,728 merges.

- JavaScript, TypeScript, Python, Rust, Go, Lua, Ruby, JSON, TOML: 3,036 merges, 0 different (the text, the outcome and the
  names of the conflicts).
- Java, Swift, C, C++, C#, PHP: 7,692 merges, 117 different, each in blank lines only: where one side took out or added the
  blank line in front of a declaration and the other side changed its text, the result now has the blank lines of the
  first one. Outcomes and names of conflicts are the same in all of them.
- These histories gave no conflicted Kotlin file; its exact, seeded and recorded merges of `langs1` pass unchanged.
