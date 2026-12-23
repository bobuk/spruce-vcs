Extend structural merge to Scala, Dart, Elixir, Zig, Bash, Markdown and qualified additional languages

Build on landed r401 (langs1#01). Extend SPECS in spruce-vcs-merge/src/lang.rs and the shared strict merge path. Keep one source of language definitions for recognition, file patterns, driver, conflict explain and warnings.

- Support Scala, Dart, Elixir, Zig, Bash and Markdown. Assess Haskell, OCaml, R, Julia, Perl, HTML, CSS, SQL, YAML and additional popular languages missing after langs1. Record the published ranking URL, date and cutoff. Include HCL. Make docs/langs2-report.md the complete candidate list. For each candidate record grammar URL and version, maintenance evidence, license and distribution compatibility, merge unit, benefit, risks and decision. Give a concrete reason for every rejection. Enable suitable candidates with demonstrated benefit. Never ship an incompatible grammar or one with an unverified license.
- Give each enabled grammar an individually selectable default Cargo feature in spruce-vcs-merge and spruce-vcs, following langs1. Preserve existing languages and arbitrary feature subsets. Extend the existing feature matrix script and registration contracts.
- Match named declarations and nested bodies within their scope. Handle overloads, repeated definitions, attached comments and imports conservatively. Cover Scala indentation, Dart methods, multiple Elixir clauses, Zig container declarations, Bash executable commands interleaved with functions and heredocs. Preserve significant order and original formatting. Do not sort declarations. Fall back to line_merge on input or output parse errors, ambiguous identity or uncertain ordering.
- Merge Markdown sections from a heading to the next heading of equal or higher rank. Match children within their parent. Preserve preamble, formatting and code blocks. Support ATX and Setext headings, ignore heading-like code and decline ambiguous repeated headings. Preserve CHANGELOG.md version and entry order. Merge independent sections and use line_merge for competing insertions whose order is unclear.
- Keep YAML and SQL migrations on line_merge by default. Allow only explicitly recognizable exceptions with proven preservation of order, nesting, indentation and dependencies. Document why a format stays line-based if no safe subset exists.
- Create the langs2, langs2_properties, langs2_replay and langs2_contract integration test targets in spruce-vcs-merge and langs2_driver in spruce-vcs. Reuse langs1 support and replay infrastructure. Derive coverage requirements from the candidate list and SPECS. Fail on missing mandatory languages, missing evidence or untested enabled languages.
- For each enabled language assert exact three-way output and How for independent same-position additions, identical additions, compatible and incompatible edits, deletions, comments, applicable imports and nesting, language-specific cases above and conservative fallback. Test driver selection, diagnostic names and warnings. Include Markdown nesting, duplicate headings, Setext, preamble and code blocks. Reproduce mixed CHANGELOG entries and assert exact section membership, ordering, no loss and no duplicates. Compare unsafe YAML and SQL migration cases directly with line_merge. Pair each allowed exception with a positive case and a nearby unsafe counterexample.
- For each enabled language use reproducible seeded edits covering equal sides, an unchanged side, independent additions, deletion, reordering and incompatible edits. An independent edit model detects missing, duplicated or illegally moved elements and comments and false clean resolutions. Reparse clean structural results. Print seed and inputs on failure.
- Store at least three distinct real public merges with line conflicts per enabled language under tests/fixtures/langs2. Record repository URL, base, both parents, merge revision, path, reproduction commands and fixture licensing. Follow langs1 package exclusions. Replay both algorithms offline on identical inputs. Report per-language conflict, clean, author-match, difference and parse-error counts. The Worker manually examines every clean difference and records its verdict and reasoning. Automated replay validates the counts, verdict coverage, at least one correct structural resolution per language and zero incorrect automatic resolutions.
- Update the README language table and add docs/adding-a-language.md using one new language as a reproducible example. Cover grammar selection and validation, dependency and file patterns, declaration rules and limitations, tests, real replay and disabled-feature checks. Contract tests compare the table with actual support, validate candidate evidence and report coverage, and check the guide example against the registered language and runnable commands.
- Run the extended enabled/disabled feature matrix for both crates, previous merge regressions and before/after clean release measurements using docs/langs1-report.md methodology during the Worker Run. Record commands, environment, binary sizes, build times and differences in docs/langs2-report.md. Validate the recorded matrix and measurements in langs2_contract. Keep lengthy builds and external history collection out of landing checks.

## Files

- `Cargo.toml`
- `Cargo.lock`
- `crates/spruce-vcs-merge/Cargo.toml`
- `crates/spruce-vcs-merge/src/lang.rs`
- `crates/spruce-vcs-merge/src/lib.rs`
- `crates/spruce-vcs-merge/src/strict.rs`
- `crates/spruce-vcs-merge/examples/replay.rs`
- `crates/spruce-vcs-merge/tests/support/cases.rs`
- `crates/spruce-vcs-merge/tests/support/samples.rs`
- `crates/spruce-vcs-merge/tests/support/replay_report.rs`
- `crates/spruce-vcs-merge/tests/langs1_contract.rs`
- `crates/spruce-vcs-merge/tests/langs2.rs`
- `crates/spruce-vcs-merge/tests/langs2_properties.rs`
- `crates/spruce-vcs-merge/tests/langs2_replay.rs`
- `crates/spruce-vcs-merge/tests/langs2_contract.rs`
- `crates/spruce-vcs-merge/tests/fixtures/langs2/`
- `crates/spruce-vcs/Cargo.toml`
- `crates/spruce-vcs/tests/langs2_driver.rs`
- `scripts/langs1_features.sh`
- `README.md`
- `docs/langs2-report.md`
- `docs/adding-a-language.md`