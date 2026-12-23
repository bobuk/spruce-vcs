Simplify structural merge registration and add Java, Kotlin, Swift, C, C++, C# and PHP

Extend the existing structural merge driver in one Ticket. Refactor registration first so the seven languages share the existing merge algorithm.

- Refactor Lang and Role in crates/spruce-vcs-merge/src/lang.rs. Give each language one description of grammar, file patterns, declarations, identity, imports, nested bodies, comments and attributes. Keep traversal, matching and merging shared. Allow small syntax-specific helpers. Migrate JavaScript, TypeScript including TSX, Python, Rust, Go, Lua, Ruby, JSON and TOML without changing behavior. Derive lockmerge.rs CODE_FILES and language recognition from the same pattern source. Preserve lock-file handling, including package-lock.json. Test registration consistency and existing behavior.
- Add Java (.java) classes, interfaces, enums, records, methods, constructors and imports. Add Kotlin (.kt, .kts) functions, classes, interfaces, objects, extension functions and imports. Add Swift (.swift) functions, methods, initializers, types, protocols, extensions and imports. Add C (.c, .h) functions, prototypes, named types and includes. Add C++ (.cc, .cpp, .cxx, .hpp, .hh, .hxx and C++ .h) functions, methods, constructors, destructors, classes, namespaces, templates and includes. Add C# (.cs) namespaces, types, methods, constructors, properties and using directives. Add PHP (.php) functions, classes, interfaces, traits, methods, namespaces and use declarations.
- For .h choose one enabled grammar valid for all three inputs. Fall back if competing interpretations change declaration boundaries or identity. Test C, C++, ambiguous and mixed inputs.
- Match by scope, kind and overload-significant signature parts. Keep nested names and overloads distinct. Preserve documentation, comments, annotations, attributes and template parameters with their declarations. Retain independent additions in the existing order, deduplicate identical additions and merge compatible edits. Localize conflicts for incompatible edits, delete versus edit and competing implementations of the same new declaration. Merge independent imports with aliases, scope, order and deletion semantics intact. Never reorder executable statements across declarations.
- For C and C++ treat a multiline macro definition as one declaration. Merge independently inside corresponding branches of unchanged nested #if, #ifdef, #ifndef, #elif, #else and #endif structures. Preserve directive, #include, #define and #undef order. Test repeated names across branches, changed conditions and ordering dependencies. Refuse unsafe merges or ambiguous boundaries. Do not expand macros or evaluate conditions.
- Keep line_merge first and return clean text merges unchanged. For the seven languages reject structural merging on any input parse failure, ERROR or missing node, ambiguous matching, unsafe content or ordering, or an invalid clean result. Check preservation separately from parsing. On rejection reproduce the original line_merge bytes, markers and status. Keep existing merge.structural modes, external mergiraf and text rules unchanged. Add no compiler, project-wide type resolution or formatter.
- Add exact three-way text and How assertions per language for the listed constructs, additions at the same location, imports, identical additions, compatible and incompatible edits, delete versus edit, trivia and order. Include applicable overloads, nested types and attributes. Assert that positive structural examples first conflict in line_merge. For each language corrupt base, ours and theirs separately and compare fallback bytes and status with line_merge for corruption, ambiguity and unsafe results. Test clean text bypass.
- Add reproducible seeded property tests for each language covering equal sides, one unchanged side, independent additions, deletions and permutations. Use an independent edit model to detect lost, duplicated or illegally moved code and comments. Reject false clean resolutions of incompatible edits. Reparse clean structural results without errors. Print the seed and failing inputs on failure.
- Extend examples/replay.rs and add offline regression fixtures from at least three distinct real line-conflicting merges per new language, at least 21 total. Record public repository URL, base, both parents, merge revision, path and reproduction commands. Compare both algorithms on exactly the same cases. Report per-language totals, remaining conflicts, clean results, commit matches, differences and parse failures. The Worker reads every clean difference against the committed resolution and records a case-specific verdict before counting it. Require at least one correct structural resolution per language and zero incorrect automatic resolutions. Add offline tests that verify provenance completeness, baseline conflicts, reviewed expected results, verdict coverage and report counts. No network in automated checks.
- Exercise actual driver installation, conflict explain and collide warnings in temporary repositories for all seven languages. Assert declaration names travel through markers and Outcome.conflicts, distinguish overloads where applicable and preserve existing JSON fields. Cover lock-file priority.
- Add independent default-enabled java, kotlin, swift, c, cpp, csharp and php features to spruce-vcs-merge and spruce-vcs. Preserve default-features = false on the workspace dependency. Add a reproducible feature matrix script for both packages covering defaults, no grammars, each new feature alone, the previous nine features together and mixed subsets. Verify builds, resolved dependencies and runtime recognition, including disabled grammars and .h. Run the full matrix in the Worker Run and record results. Add fast automated checks of feature wiring and the active build's recognition.
- Before changes and after completion measure clean release builds of spruce-vcs on the same machine with identical tools, profile and cache conditions, using separate empty target directories. Record baseline revision, exact commands, environment, elapsed times, binary bytes and both deltas in a checked-in report alongside replay results. No performance threshold. Keep the long builds and feature matrix out of landing check lines. Add a fast report check for required evidence, complete matrix results and consistent arithmetic.
- Update root README.md with a table of previous and new languages, patterns, constructs, features and limitations. Document selective builds, .h selection, preprocessor handling and fallback. Test table coverage against registration. Preserve CM-facing public interfaces or document required changes under CHANGELOG.md Unreleased.
- Keep the existing merge crate and structural_merge integration tests passing. Create the new langs1, langs1_properties, langs1_replay and langs1_contract test targets and the CLI langs1_driver target named in checks. The contract tests cover registration, feature wiring, documentation and recorded evidence.

## Files

- `Cargo.toml`
- `Cargo.lock`
- `README.md`
- `crates/spruce-vcs-merge/Cargo.toml`
- `crates/spruce-vcs-merge/src/lang.rs`
- `crates/spruce-vcs-merge/src/lib.rs`
- `crates/spruce-vcs-merge/src/tests.rs`
- `crates/spruce-vcs-merge/examples/replay.rs`
- `crates/spruce-vcs-merge/tests/fixtures.rs`
- `crates/spruce-vcs-merge/tests/langs1.rs`
- `crates/spruce-vcs-merge/tests/langs1_properties.rs`
- `crates/spruce-vcs-merge/tests/langs1_replay.rs`
- `crates/spruce-vcs-merge/tests/langs1_contract.rs`
- `crates/spruce-vcs-merge/tests/fixtures/langs1/manifest.json`
- `crates/spruce-vcs-core/Cargo.toml`
- `crates/spruce-vcs-core/src/lockmerge.rs`
- `crates/spruce-vcs/Cargo.toml`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/explain.rs`
- `crates/spruce-vcs/src/collide.rs`
- `crates/spruce-vcs/tests/structural_merge.rs`
- `crates/spruce-vcs/tests/conflict_explain.rs`
- `crates/spruce-vcs/tests/langs1_driver.rs`
- `scripts/langs1_features.sh`
- `docs/langs1-report.md`