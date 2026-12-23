# Seven strict languages: what was measured

The evidence for the merge by declarations of Java, Kotlin, Swift, C, C++, C# and PHP (`crates/spruce-vcs-merge`):
builds before and after, builds with grammars left out, and recorded real merges. Rules and limits are in the
[README](../README.md#code-merges-by-declarations). `crates/spruce-vcs-merge/tests/langs1_contract.rs` and
`langs1_replay.rs` check that this file is complete and that its numbers agree.

## Build time and binary size

- Baseline revision: `f3248dca0b5dbfcc5715e9330fe1a09795cab819` (`main` before this work)
- Measured revision: `766b988db09ab9ace0b1a795aa91b956d6fcc707` (branch `cm/langs1-01`)
- What was measured is what landed as long as `git rev-parse <landing>:crates/spruce-vcs-merge/src` gives
  `b301c39731dc9f4a4bafae62f73790c662b6cb4b`: later commits of the branch change documents, tests and package metadata only.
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
- Other load: the machine is shared; load averages at the start were 10 to 35, so the two builds took turns

2026-12-23T07:11:38Z to 2026-12-23T07:16:09Z (UTC, when each build ended), one before and one after in turn:

| Pair | Build | Elapsed, s | User, s | System, s | Binary, bytes | Load at start |
|---|---|--:|--:|--:|--:|--:|
| 1 | before | 25.5 | 179.4 | 12.7 | 23,654,576 | 34.51 |
| 1 | after | 35.5 | 228.8 | 16.5 | 42,678,664 | 30.29 |
| 2 | before | 35.2 | 204.2 | 15.1 | 23,654,576 | 25.20 |
| 2 | after | 38.5 | 229.2 | 16.1 | 42,678,664 | 32.97 |
| 3 | before | 26.3 | 183.1 | 13.4 | 23,654,576 | 33.85 |
| 3 | after | 25.1 | 183.6 | 14.8 | 42,678,664 | 26.60 |
| 4 | before | 23.3 | 166.9 | 12.5 | 23,654,576 | 19.45 |
| 4 | after | 24.7 | 182.6 | 14.6 | 42,678,664 | 14.87 |
| 5 | before | 24.4 | 169.5 | 12.7 | 23,654,576 | 11.58 |
| 5 | after | 31.6 | 201.3 | 15.4 | 42,678,664 | 10.50 |

| | Before | After | Difference | |
|---|--:|--:|--:|--:|
| Elapsed, s (median) | 25.5 | 31.6 | +6.1 | +23.9 % |
| Processor time, s (median) | 192.1 | 216.7 | +24.6 | +12.8 % |
| Binary, bytes | 23,654,576 | 42,678,664 | +19,024,088 | +80.4 % |

The binary has the same bytes in every run of one revision. The times depend on what else the machine did: three more
baseline builds an hour earlier, under a load of about 70, took 55.2, 46.9, 42.6 s and are not in the medians. The processor
time is the steadier of the two.

Almost all of the difference is the parse tables of the grammars, compiled from C. Code and data of each grammar's
library in a release build (`size`), which is about what leaving out its feature saves:

| Grammar | Crate | Code and data, bytes |
|---|---|--:|
| Java | tree-sitter-java 0.23.5 | 414,438 |
| Kotlin | tree-sitter-kotlin-ng 1.1.0 | 3,427,374 |
| Swift | tree-sitter-swift 0.7.4 | 4,125,984 |
| C | tree-sitter-c 0.24.2 | 618,983 |
| C++ | tree-sitter-cpp 0.23.4 | 3,425,122 |
| C# | tree-sitter-c-sharp 0.23.5 | 5,318,369 |
| PHP | tree-sitter-php 0.25.2 | 2,073,458 |

## Builds with grammars left out

`scripts/langs1_features.sh`, run whole on the same machine at `32ce0089` with the same tools, one process per package
(`bash scripts/langs1_features.sh --offline --package spruce-vcs-merge`, and the same with `spruce-vcs`); both ended with
exit code 0. Each row is a build without warnings; the number of
grammar crates `cargo tree` resolves, which must be exactly those of the features; and tests that run in that very build
(`langs1_contract`, `langs1`, `langs1_properties` and `langs1_replay` for `spruce-vcs-merge`, `langs1_driver` with
the built binary for `spruce-vcs`): files of the features merge by declarations, files of the others come out as git's
line merge, and `.h` files are read by the grammars that are there.

| Package | Set | Features | Build | Grammars resolved | Recognition |
|---|---|---|---|--:|---|
| spruce-vcs-merge | defaults | javascript,typescript,python,rust,go,lua,ruby,json,toml,java,kotlin,swift,c,cpp,csharp,php | ok | 16 | ok |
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
| spruce-vcs | defaults | javascript,typescript,python,rust,go,lua,ruby,json,toml,java,kotlin,swift,c,cpp,csharp,php | ok | 16 | ok |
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

## Recorded merges

Real merges from public repositories whose file conflicts in git's line merge. The versions are in
`crates/spruce-vcs-merge/tests/fixtures/langs1/`, with a `manifest.json` that has the repository, the four revisions, the
path, the license and the commands that fetch the files again. Both algorithms run on exactly these files, with no
network:

```sh
cargo run --release -p spruce-vcs-merge --example replay -- --recorded crates/spruce-vcs-merge/tests/fixtures/langs1/manifest.json
```

| Language | Cases | Conflicts, line merge | Conflicts, by declarations | Clean, line merge | Clean, by declarations | Partial | Same as committed | Different | Parse failures |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| c | 4 | 4 | 1 | 0 | 3 | 1 | 1 | 2 | 0 |
| cpp | 4 | 4 | 1 | 0 | 3 | 1 | 3 | 0 | 0 |
| csharp | 4 | 4 | 1 | 0 | 3 | 1 | 2 | 1 | 0 |
| java | 4 | 4 | 1 | 0 | 3 | 0 | 2 | 1 | 0 |
| kotlin | 5 | 5 | 1 | 0 | 4 | 1 | 3 | 1 | 0 |
| php | 5 | 6 | 1 | 0 | 4 | 1 | 3 | 1 | 0 |
| swift | 5 | 5 | 1 | 0 | 4 | 1 | 3 | 1 | 0 |

"Conflicts" counts the conflicts left in all files together. "Partial" is merged with conflict markers around single
declarations only; "Same as committed" and "Different" divide the clean results. One case per language was picked
because it does not merge clean. The cases are examples chosen from the histories below, not a sample: they do not say
how often a merge is resolved.

Every clean result was read against both sides and against the commit before it was counted. All are correct; none is a
wrong resolution. The verdicts, case by case:

| Case | Merge | File | By declarations | Verdict |
|---|---|---|---|---|
| `java/mockito-runner-provider` | [98d83ecc13](https://github.com/mockito/mockito/commit/98d83ecc13f441265581cc3571f8035bf4cdf9a5) | `src/test/java/org/mockito/internal/runners/util/RunnerProviderTest.java` | structural | Ours adds an import, theirs drops a blank line at the same place; both rename the runner in the test. The result has the import and the rename once. |
| `java/spring-saml2-error-mixin` | [3f14445bd4](https://github.com/spring-projects/spring-security/commit/3f14445bd4c6c055f7050295b8ea098bec5eb038) | `saml2/saml2-service-provider/src/main/java/org/springframework/security/saml2/jackson2/Saml2ErrorMixin.java` | structural | Both sides shorten the annotations with the same two imports; ours also adds NullUnmarked and its import. The shared imports are there once, the annotation and its import are kept. |
| `java/rxjava-connectable-observable` | [60ad0cfa2a](https://github.com/ReactiveX/RxJava/commit/60ad0cfa2afddb110b02361a087bfe50b9ed56e7) | `rxjava-core/src/main/java/rx/observables/ConnectableObservable.java` | structural | Correct. Ours adds refCount() and its import, theirs removes the import of Func1. The result removes that import as theirs did; the person who merged left it in, unused, by hand. |
| `java/retrofit-response-header` | [8f5138693f](https://github.com/square/retrofit/commit/8f5138693fb8dba2635995edc236b0b168363f09) | `retrofit/src/main/java/retrofit/http/client/Response.java` | conflict | not clean: nothing to judge |
| `kotlin/ktor-case-insensitive-map-test` | [c1c60fee9a](https://github.com/ktorio/ktor/commit/c1c60fee9a8b5b0be05896f6ea1cca75ef9683fd) | `ktor-utils/common/test/io/ktor/util/CaseInsensitiveMapTest.kt` | structural | Both sides add the same three tests, theirs more after them. Each test is there once. |
| `kotlin/exposed-assert` | [9c38f237c5](https://github.com/JetBrains/Exposed/commit/9c38f237c5700bcaa8549be41a3a41b81cba8363) | `src/test/kotlin/org/jetbrains/exposed/sql/tests/shared/Assert.kt` | structural | Both sides make the same change in one function and add the same equalDateTime; ours rewrites assertEqualDateTime and adds imports. The shared changes are there once and the rewrite is kept, whose signature both write alike. |
| `kotlin/coroutines-run-blocking-test` | [a7e1014678](https://github.com/Kotlin/kotlinx.coroutines/commit/a7e10146781744f6df3865a1a33fa4e7cbc2c0b6) | `core/kotlinx-coroutines-core/test/RunBlockingTest.kt` | structural | Ours adds two tests and theirs one at the end of the class, and theirs renames the package. All three tests are kept, ours first. |
| `kotlin/exposed-database` | [9c38f237c5](https://github.com/JetBrains/Exposed/commit/9c38f237c5700bcaa8549be41a3a41b81cba8363) | `src/main/kotlin/org/jetbrains/exposed/sql/Database.kt` | structural | Correct. Both sides add the import and the version property alike, theirs also isVersionCovers, ours a dialect. The result keeps the four blanks both sides have on one empty line; the commit cleaned them. |
| `kotlin/exposed-id-table` | [e179d32bf1](https://github.com/JetBrains/Exposed/commit/e179d32bf14d4b019c56d3863725fb077c60a227) | `src/main/kotlin/org/jetbrains/exposed/dao/IdTable.kt` | partial | not clean: nothing to judge |
| `swift/swiftlint-regular-expression` | [7c12a63e8f](https://github.com/realm/SwiftLint/commit/7c12a63e8f97cb3fd87c4313d7e5d1d422556577) | `Source/SwiftLintFramework/Extensions/NSRegularExpression+SwiftLint.swift` | structural | Ours rewrites the signatures and options for Swift 3, theirs adds a blank line between the two functions. Both are kept. |
| `swift/nimble-environment` | [025d0e25fc](https://github.com/Quick/Nimble/commit/025d0e25fc043534ae24e645e6729cd15851e28d) | `Sources/Nimble/Adapters/NimbleEnvironment.swift` | structural | Both sides make the class an NSObject; ours also simplifies the queue in init() next to it. The result has the shared change once and the simplified queue. |
| `swift/rxswift-scroll-view-tests` | [22da0a6493](https://github.com/ReactiveX/RxSwift/commit/22da0a64939a2901affc26e22854881632b06654) | `Tests/RxCocoaTests/UIScrollView+RxTests.swift` | structural | Ours adds one test and theirs several at the end of the same extension, theirs also edits the tests before it. All are kept, ours first. |
| `swift/vapor-server-driver` | [25a8538528](https://github.com/vapor/vapor/commit/25a8538528eefe255125c07ce7216d63e1636a11) | `Sources/Vapor/Server/ServerDriver.swift` | structural | Correct. Ours empties both protocols and gives them parents, theirs only ends the file with a line break. The result has both; the commit left out the line break. |
| `swift/vapor-abort` | [9bfd5b8f9f](https://github.com/vapor/vapor/commit/9bfd5b8f9f53f6bb67951bfca2cea95f584f43bf) | `Sources/Vapor/Core/Abort.swift` | partial | not clean: nothing to judge |
| `c/libuv-win-util` | [71f6c0edb8](https://github.com/libuv/libuv/commit/71f6c0edb85b8de59fd8b2e6f2822ee430bc6d5b) | `src/win/util.c` | structural | Each side adds an include at its own place and functions at the end of the file. All are kept, ours first. |
| `c/micropython-usb-header` | [d71cd86dc1](https://github.com/micropython/micropython/commit/d71cd86dc1b1a95ab1cbe82e4b205407a5fa1199) | `stm/usb.h` | structural | Correct. Each side adds one prototype between the same two; ours also adds three macros. The result has both prototypes, ours first; the commit has theirs first. The order of two prototypes means nothing. |
| `c/micropython-objcomplex` | [97209d38e1](https://github.com/micropython/micropython/commit/97209d38e17a0f3cb2a2d3f03d726fd322b4808f) | `py/objcomplex.c` | structural | Correct. Ours moves complex_type up in the file, theirs changes its last field to .methods = NULL in place. The result has it once, at the new place, with the new field; the commit in addition rewrote it by hand with designated initialisers. |
| `c/micropython-objcell` | [270112f731](https://github.com/micropython/micropython/commit/270112f7312f724e46ae34649dfce3ec43b697e0) | `py/objcell.c` | partial | not clean: nothing to judge |
| `cpp/sfml-window-drm` | [dc9d794722](https://github.com/SFML/SFML/commit/dc9d794722b76dff5818e035f11bfee6ee4ca65c) | `src/SFML/Window/DRM/WindowImplDRM.cpp` | structural | Ours sorts the includes and changes signatures, theirs removes one include and rewrites the body of a function ours left alone. The result has the order of ours without that include, and the new body. |
| `cpp/sfml-sound-reader-mp3` | [a5dbe59f07](https://github.com/SFML/SFML/commit/a5dbe59f07a9f168c9c3c10b0aee49f082247fab) | `src/SFML/Audio/SoundFileReaderMp3.cpp` | structural | Theirs replaces one include in the block where ours removes another, ours reformats the rest. The result has theirs' include and ours' text. |
| `cpp/catch2-approx` | [aa42dd92d1](https://github.com/catchorg/Catch2/commit/aa42dd92d104e894e2b54d29a3defdf4b00eec21) | `include/internal/catch_approx.hpp` | structural | Ours moves bodies out of the class and drops a condition around the templates, theirs removes the copy constructor that ours had removed too. The result is ours' class without it. |
| `cpp/catch2-version` | [46066ede17](https://github.com/catchorg/Catch2/commit/46066ede17c8d91f8f38828e0f66394455548bfd) | `include/internal/catch_version.cpp` | partial | not clean: nothing to judge |
| `csharp/serilog-assembly-info` | [86e709ca49](https://github.com/serilog/serilog/commit/86e709ca49faa1d2400c59967cc53718dc2b424c) | `src/Serilog.FullNetFx/Properties/AssemblyInfo.cs` | structural | Ours removes two version attributes, theirs puts the attribute after them under a condition. The result has the condition and not the two attributes. |
| `csharp/automapper-ctor-param` | [b7077aaefb](https://github.com/AutoMapper/AutoMapper/commit/b7077aaefb2af77f69ba2d8a864d269a8509b9fd) | `src/UnitTests/IMappingExpression/ForCtorParam.cs` | structural | Ours adds one test and theirs two at the end of the same class, theirs also a nested class and one using less. All are kept, ours first. |
| `csharp/serilog-some` | [8a57c07538](https://github.com/serilog/serilog/commit/8a57c075382d2cc67c5279f3a938de2f011afc91) | `test/Serilog.PerformanceTests/Support/Some.cs` | structural | Correct. Ours removes three using directives, theirs those and two more, and rewrites the method. The result has what theirs leaves; the commit differs only in having lost the byte order mark all three versions start with. |
| `csharp/dapper-benchmark-soma` | [01c6a13967](https://github.com/DapperLib/Dapper/commit/01c6a1396759084a2d413a4ba426dc81edca6eb9) | `Dapper.Tests.Performance/Benchmarks.Soma.cs` | partial | not clean: nothing to judge |
| `php/symfony-null-style` | [3540f0686b](https://github.com/symfony/console/commit/3540f0686ba584a29871407a5d464ae42d1f142f) | `Formatter/NullOutputFormatterStyle.php` | structural | Ours removes the comments and adds a deprecation to two methods whose signatures theirs changes. The result has the new signatures with the new bodies and no comments. |
| `php/composer-rule-set-iterator-test` | [45ecbae8f5](https://github.com/composer/composer/commit/45ecbae8f59e43046d40b4ac7b519f3ba25c277c) | `tests/Composer/Test/DependencyResolver/RuleSetIteratorTest.php` | structural | Ours adds one use declaration next to the one theirs replaces, and renames constants. The result has both use declarations and the new names. |
| `php/twig-profiler-visitor` | [63b3ddd11a](https://github.com/twigphp/Twig/commit/63b3ddd11a81001500d1809004553173af1540e9) | `src/Profiler/NodeVisitor/ProfilerNodeVisitor.php` | structural | Ours changes the interface and the signatures, theirs the bodies, a property and a method it removes. The result has both, and ours' removal of the class alias. |
| `php/symfony-port-matcher-test` | [fd087d43a4](https://github.com/symfony/http-foundation/commit/fd087d43a4f723090e3675bb20bed43bd0e9c702) | `Tests/RequestMatcher/PortRequestMatcherTest.php` | structural | Correct. Ours turns the annotation of the first test into an attribute, theirs adds a second test with an annotation. The result keeps the new test as theirs wrote it; the person who merged also turned its annotation into an attribute by hand. |
| `php/symfony-emoji-output` | [2759090bb3](https://github.com/symfony/console/commit/2759090bb3cb2b0b6d855b1ca8c88001936a5396) | `Tests/Fixtures/Style/SymfonyStyle/command/command_21.php` | partial | not clean: nothing to judge |

## Histories searched for these cases

While the rules were written, `examples/replay.rs --dump` ran over 40 public repositories, and 4,482 files whose line merge
conflicts were merged again after each change. With the measured revision:

| Language | Files | Clean, by declarations | Same as committed | Partial | Line merge kept | of these, a version does not parse |
|---|--:|--:|--:|--:|--:|--:|
| c | 324 | 12 | 5 | 54 | 258 | 213 |
| cpp | 267 | 12 | 4 | 72 | 183 | 110 |
| csharp | 331 | 37 | 15 | 96 | 198 | 66 |
| java | 738 | 121 | 65 | 461 | 156 | 3 |
| kotlin | 127 | 22 | 11 | 66 | 39 | 25 |
| php | 2023 | 258 | 137 | 1318 | 447 | 55 |
| swift | 672 | 67 | 22 | 308 | 297 | 127 |
| all | 4482 | 529 | 259 | 2375 | 1578 | 599 |

- The repositories, all on github.com: Alamofire/Alamofire, App-vNext/Polly, AutoMapper/AutoMapper, catchorg/Catch2,
  composer/composer, DapperLib/Dapper, fmtlib/fmt, gabime/spdlog, google/gson, h2o/h2o, Humanizr/Humanizer,
  JetBrains/Exposed, jqlang/jq, junit-team/junit-framework, Kotlin/kotlinx.coroutines, ktorio/ktor, libuv/libuv,
  micropython/micropython, mockito/mockito, NLog/NLog, onevcat/Kingfisher, Quick/Nimble, raysan5/raylib,
  ReactiveX/RxJava, ReactiveX/RxSwift, realm/SwiftLint, sebastianbergmann/phpunit, serilog/serilog, SFML/SFML,
  spring-projects/spring-security, square/kotlinpoet, square/okio, square/retrofit, symfony/console,
  symfony/http-foundation, symfony/http-kernel, Tencent/rapidjson, twigphp/Twig, vapor/vapor, yhirose/cpp-httplib. To
  repeat it: `cargo run --release -p spruce-vcs-merge --example replay -- <clone> --lang <language> --dump <folder>`;
  histories go on, so later clones hold more merges.
- The 270 clean results that differ from the commit were compared with it and both sides in a diff that shows which side
  each line is from (of long ones, only the beginning). The person who merged had added, sorted or reworded
  something, or placed additions in another order. Wrong ones found on the way (an import edited on one side and removed on
  the other) became a rule and a test. In the final state no lost or doubled code was found; this is a reading of diffs,
  no build or test run of those projects.
- Not every case of this table has a verdict of its own; only the recorded ones above do, and only they are repeated by
  the tests.
- The nine earlier languages: 682 conflicted files from 12 histories, merged in 4 combinations of their sides with the
  crate of the baseline and with this one: 2,726 merges, 0 different (the text, the outcome and the names of the
  conflicts; one Lua file made the old crate crash and now merges).
