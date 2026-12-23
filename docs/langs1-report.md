# Seven strict languages: what was measured

The evidence for the merge by declarations of Java, Kotlin, Swift, C, C++, C# and PHP (`crates/spruce-vcs-merge`):
builds before and after, builds with grammars left out, and recorded real merges. Rules and limits are in the
[configuration reference](configuration.md#code-merges-by-declarations). `crates/spruce-vcs-merge/tests/langs1_contract.rs` and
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
| cpp | 6 | 6 | 2 | 0 | 4 | 1 | 3 | 1 | 0 |
| csharp | 4 | 4 | 1 | 0 | 3 | 1 | 2 | 1 | 0 |
| java | 4 | 4 | 1 | 0 | 3 | 0 | 2 | 1 | 0 |
| kotlin | 6 | 6 | 2 | 0 | 4 | 1 | 3 | 1 | 0 |
| php | 6 | 9 | 4 | 0 | 4 | 1 | 3 | 1 | 0 |
| swift | 5 | 5 | 1 | 0 | 4 | 1 | 3 | 1 | 0 |

"Conflicts" counts the conflicts left in all files together. "Partial" is merged with conflict markers around single
declarations only; "Same as committed" and "Different" divide the clean results. One case per language was picked
because it does not merge clean, and three (`cpp/catch2-impl-reporters`, `kotlin/exposed-vendor-default`,
`php/symfony-rate-limit-listener`) because earlier rules merged them clean and wrong: they have to stay conflicts. The cases are examples chosen from the histories below, not a sample: they do not say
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
| `kotlin/exposed-vendor-default` | [4809aa61f1](https://github.com/JetBrains/Exposed/commit/4809aa61f1dd66306208d70cd19ab0d9313ad4f7) | `src/main/kotlin/org/jetbrains/exposed/sql/vendors/Default.kt` | conflict | not clean: nothing to judge |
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
| `cpp/h2o-h2olog-json-header` | [8af0238efb](https://github.com/h2o/h2o/commit/8af0238efb46a6748516e2176622c89d45f6caac) | `src/h2olog/json.h` | structural | Correct, and a `.h` file that only the C++ grammar reads. Ours renames the type of one overload to quicly_address_t, theirs adds an overload for const void * on the line below it. The result has both; the commit kept the old type name, which ours had replaced. |
| `cpp/catch2-impl-reporters` | [cf2678dce6](https://github.com/catchorg/Catch2/commit/cf2678dce6256a4d89d9912e541fde1968f4ebdd) | `include/internal/catch_impl.hpp` | conflict | not clean: nothing to judge |
| `csharp/serilog-assembly-info` | [86e709ca49](https://github.com/serilog/serilog/commit/86e709ca49faa1d2400c59967cc53718dc2b424c) | `src/Serilog.FullNetFx/Properties/AssemblyInfo.cs` | structural | Ours removes two version attributes, theirs puts the attribute after them under a condition. The result has the condition and not the two attributes. |
| `csharp/automapper-ctor-param` | [b7077aaefb](https://github.com/AutoMapper/AutoMapper/commit/b7077aaefb2af77f69ba2d8a864d269a8509b9fd) | `src/UnitTests/IMappingExpression/ForCtorParam.cs` | structural | Ours adds one test and theirs two at the end of the same class, theirs also a nested class and one using less. All are kept, ours first. |
| `csharp/serilog-some` | [8a57c07538](https://github.com/serilog/serilog/commit/8a57c075382d2cc67c5279f3a938de2f011afc91) | `test/Serilog.PerformanceTests/Support/Some.cs` | structural | Correct. Ours removes three using directives, theirs those and two more, and rewrites the method. The result has what theirs leaves; the commit differs only in having lost the byte order mark all three versions start with. |
| `csharp/dapper-benchmark-soma` | [01c6a13967](https://github.com/DapperLib/Dapper/commit/01c6a1396759084a2d413a4ba426dc81edca6eb9) | `Dapper.Tests.Performance/Benchmarks.Soma.cs` | partial | not clean: nothing to judge |
| `php/symfony-null-style` | [3540f0686b](https://github.com/symfony/console/commit/3540f0686ba584a29871407a5d464ae42d1f142f) | `Formatter/NullOutputFormatterStyle.php` | structural | Ours removes the comments and adds a deprecation to two methods whose signatures theirs changes. The result has the new signatures with the new bodies and no comments. |
| `php/composer-rule-set-iterator-test` | [45ecbae8f5](https://github.com/composer/composer/commit/45ecbae8f59e43046d40b4ac7b519f3ba25c277c) | `tests/Composer/Test/DependencyResolver/RuleSetIteratorTest.php` | structural | Ours adds one use declaration next to the one theirs replaces, and renames constants. The result has both use declarations and the new names. |
| `php/twig-profiler-visitor` | [63b3ddd11a](https://github.com/twigphp/Twig/commit/63b3ddd11a81001500d1809004553173af1540e9) | `src/Profiler/NodeVisitor/ProfilerNodeVisitor.php` | structural | Ours changes the interface and the signatures, theirs the bodies, a property and a method it removes. The result has both, and ours' removal of the class alias. |
| `php/symfony-port-matcher-test` | [fd087d43a4](https://github.com/symfony/http-foundation/commit/fd087d43a4f723090e3675bb20bed43bd0e9c702) | `Tests/RequestMatcher/PortRequestMatcherTest.php` | structural | Correct. Ours turns the annotation of the first test into an attribute, theirs adds a second test with an annotation. The result keeps the new test as theirs wrote it; the person who merged also turned its annotation into an attribute by hand. |
| `php/symfony-emoji-output` | [2759090bb3](https://github.com/symfony/console/commit/2759090bb3cb2b0b6d855b1ca8c88001936a5396) | `Tests/Fixtures/Style/SymfonyStyle/command/command_21.php` | partial | not clean: nothing to judge |
| `php/symfony-rate-limit-listener` | [2a0ef3b7ed](https://github.com/symfony/http-kernel/commit/2a0ef3b7edf105dd2f859dcd5e89ac1294acd3ae) | `EventListener/RateLimitAttributeListener.php` | conflict | not clean: nothing to judge |

## Histories searched

`examples/replay.rs` merged every conflicted file of these languages again in 40 public repositories: for C and C++ in all
merges of each history, for the other five in the newest 200 merges of each. `tests/fixtures/langs1/survey.json` has the
commit each history was read from, the counts and every verdict, and `langs1_replay.rs` checks them against this section.
This is the state of the rules after the ticket `langs1#03`, which is later than the builds measured above. (It changed a
rule of C and C++ only; their files were merged again, the others are as after `langs1#02`.)

| Language | Files | of these `.h` | Clean, by declarations | Same as committed | Different | Partial | Line merge kept | of these, a version does not parse |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| c | 542 | 133 | 16 | 7 | 9 | 139 | 387 | 320 |
| cpp | 286 | 60 | 11 | 4 | 7 | 69 | 206 | 131 |
| csharp | 103 | 0 | 14 | 6 | 8 | 33 | 56 | 32 |
| java | 36 | 0 | 12 | 7 | 5 | 10 | 14 | 0 |
| kotlin | 131 | 0 | 22 | 12 | 10 | 65 | 44 | 20 |
| php | 389 | 0 | 91 | 50 | 41 | 220 | 78 | 9 |
| swift | 195 | 0 | 11 | 4 | 7 | 67 | 117 | 48 |
| all | 1682 | 193 | 177 | 90 | 87 | 603 | 902 | 560 |

- The repositories, all on github.com: Alamofire/Alamofire, App-vNext/Polly, AutoMapper/AutoMapper, catchorg/Catch2,
  composer/composer, DapperLib/Dapper, fmtlib/fmt, gabime/spdlog, google/gson, h2o/h2o, Humanizr/Humanizer,
  JetBrains/Exposed, jqlang/jq, junit-team/junit-framework, Kotlin/kotlinx.coroutines, ktorio/ktor, libuv/libuv,
  micropython/micropython, mockito/mockito, NLog/NLog, onevcat/Kingfisher, Quick/Nimble, raysan5/raylib,
  ReactiveX/RxJava, ReactiveX/RxSwift, realm/SwiftLint, sebastianbergmann/phpunit, serilog/serilog, SFML/SFML,
  spring-projects/spring-security, square/kotlinpoet, square/okio, square/retrofit, symfony/console,
  symfony/http-foundation, symfony/http-kernel, Tencent/rapidjson, twigphp/Twig, vapor/vapor, yhirose/cpp-httplib.
- To repeat it for one of them: `git clone --bare https://github.com/<repository> <clone>`, then
  `cargo run --release -p spruce-vcs-merge --example replay -- <clone> 200 --at <head> --lang <language> --dump <folder>`, with
  `100000` in place of `200` for `c` and `cpp`.
- A `.h` file counts for the language the merge reads it as; when it reads it as neither, for the one of the two
  grammars that finds fewer errors in it, and for C when they find as many.
- All 87 clean results that differ from the commit were read against it and both sides, and each has its verdict below. In
  addition a script counted the lines of all 87: each occurs as often as the changes of the two sides say. No
  project was built and none of their tests was run.
- In 20 of them the person who merged also adapted what one side had added to what the other side had changed, often in other
  files (`adapted_by_hand` in the file): a renamed field, attributes for annotations. The result has both sides as they were
  written; a merge of one file cannot know the rest, and git's line merge of a file does not either.
- The reading found five clean results that were wrong, all of them by names and not by lines. Each is now a rule, and
  the file is a conflict as git leaves it: destructors edited on one side and removed on the other
  ([Catch2 cf2678dce6](https://github.com/catchorg/Catch2/commit/cf2678dce6)); a field or an import removed on one side and used
  by what the other adds ([junit-framework bfdad83184](https://github.com/junit-team/junit-framework/commit/bfdad83184),
  [phpunit 698d1ab678](https://github.com/sebastianbergmann/phpunit/commit/698d1ab678)); a property declared by one side in
  the constructor and by the other in the class
  ([http-kernel 2a0ef3b7ed](https://github.com/symfony/http-kernel/commit/2a0ef3b7ed)); `import java.util.*` split up on one side while
  the other uses one more type of it ([Exposed 4809aa61f1](https://github.com/JetBrains/Exposed/commit/4809aa61f1)).
- A sixth was outside these merges, in the whole history of phpunit
  ([4027b7c244](https://github.com/sebastianbergmann/phpunit/commit/4027b7c244), `Generator.php`): ours writes a PHP class in full and
  drops its `use`, theirs uses the short name once more. It is a rule and a conflict too. Names are compared as words of
  one file: this finds such cases, but it is no proof that there are no others.
- One more was counted as correct after `langs1#02` and was not
  ([SFML d9f8df9ca0](https://github.com/SFML/SFML/commit/d9f8df9ca0c43540327a2cdde4e18aaaaee6cbfc), `Keyboard.cpp`): ours swaps two
  `#include`s and theirs adds a third behind both, and the result had it between them, in front of one that theirs has before
  it. The order of `#include`s and using declarations is now kept as that of all other directives is, and the file is
  a conflict as git leaves it.

The clean results that differ from the commit, all judged correct:

| Language | Merge | File | Verdict |
|---|---|---|---|
| c | [catchorg/Catch2 2e87f8e328](https://github.com/catchorg/Catch2/commit/2e87f8e3287dd9ee61257554898027c64d1727cc) | `include/internal/catch_platform.h` | Ours adds an `#elif` for Linux after the Windows branch, theirs indents that branch and adds defines to it. Both are kept; the commit moved the Linux branch to the front and indented it by hand. |
| c | [h2o/h2o 89951ea239](https://github.com/h2o/h2o/commit/89951ea2394b8472551b0dbc6bbad34ecf66ffa5) | `include/h2o/socket/evloop.h` | Each side adds a field to the same struct at the same place. Ours stands first here, theirs in the commit. |
| c | [h2o/h2o b8300313b3](https://github.com/h2o/h2o/commit/b8300313b35ea41db277a8b3a2722b1338512c5d) | `lib/common/url.c` | Ours adds h2o_url_copy and theirs another function next to it. Both are there once; the commit has the two in the other order. |
| c | [h2o/h2o 0bac7c45f9](https://github.com/h2o/h2o/commit/0bac7c45f90bbf77eab762b139a27aa0f3248830) | `lib/handler/mruby/http_request.c` | Ours sends the chunks in two places, once under a condition on `bytes_inflight`; the result has that. theirs renames that field to `inflight` in other files, so the commit had to change the condition by hand, which no merge of one file can know. |
| c | [jqlang/jq fe33150b7f](https://github.com/jqlang/jq/commit/fe33150b7f2950b90d710937ecb72522ca202dca) | `c/builtin.c` | Ours makes function_list static, theirs adds functions to it. The result has both; the commit dropped `static`. |
| c | [jqlang/jq c7725a8d4d](https://github.com/jqlang/jq/commit/c7725a8d4d905ff105b576fe351c245edd47d66f) | `execute.c` | Ours includes jq_parser.h instead of parser.h, theirs changes other parts. The result has the new header; the commit kept the old one. |
| c | [micropython/micropython c53b408f28](https://github.com/micropython/micropython/commit/c53b408f28942bfc5b64fee86ac89a339dc06e3f) | `py/argcheck.c` | Theirs adds a function, written without NORETURN; ours adds NORETURN to the others. The result has the function as theirs wrote it; the commit put NORETURN there by hand. |
| c | [micropython/micropython 97209d38e1](https://github.com/micropython/micropython/commit/97209d38e17a0f3cb2a2d3f03d726fd322b4808f) | `py/objcomplex.c` | Ours moves complex_type up, theirs changes its last field. The result has it once, moved and changed; the commit rewrote it with designated initialisers. |
| c | [micropython/micropython d71cd86dc1](https://github.com/micropython/micropython/commit/d71cd86dc1b1a95ab1cbe82e4b205407a5fa1199) | `stm/usb.h` | Each side adds one prototype between the same two. The commit has them in the other order, which means nothing for prototypes. |
| cpp | [SFML/SFML a5dbe59f07](https://github.com/SFML/SFML/commit/a5dbe59f07a9f168c9c3c10b0aee49f082247fab) | `include/SFML/Window/Vulkan.hpp` | Theirs adds `#include <cstddef>` and ours changes the class. The result has the include; the commit left it out. |
| cpp | [SFML/SFML dc9d794722](https://github.com/SFML/SFML/commit/dc9d794722b76dff5818e035f11bfee6ee4ca65c) | `src/SFML/Window/DRM/DRMContext.hpp` | Theirs adds members that use Uint32, ours changes the ones that were there. The result has them as theirs wrote them; the commit renamed the type to std::uint32_t and formatted them anew. |
| cpp | [SFML/SFML a5dbe59f07](https://github.com/SFML/SFML/commit/a5dbe59f07a9f168c9c3c10b0aee49f082247fab) | `src/SFML/Window/EglContext.hpp` | Only the indentation of one `#include` inside a condition is different from the commit. |
| cpp | [fmtlib/fmt b3cc9c0567](https://github.com/fmtlib/fmt/commit/b3cc9c056754926425916bd03aee913582d4b4a2) | `test/chrono-test.cc` | Only a blank line is different from the commit. |
| cpp | [fmtlib/fmt b00053247c](https://github.com/fmtlib/fmt/commit/b00053247ceb7fc3d95bbdc9b250ddaa4436313d) | `test/format-impl-test.cc` | Ours adds a comment and the include of printf.cc, theirs the include of printf.h. The result has both; the commit left out ours'. |
| cpp | [fmtlib/fmt 3f4839ce3d](https://github.com/fmtlib/fmt/commit/3f4839ce3d72f197cca62a43df3e92080524cf31) | `test/ostream-test.cc` | Both sides remove a macro and add one include and one test alike, ours changes other tests. All of it is there once; the only difference is that the file ends without a line break, as theirs has it. |
| cpp | [h2o/h2o 8af0238efb](https://github.com/h2o/h2o/commit/8af0238efb46a6748516e2176622c89d45f6caac) | `src/h2olog/json.h` | Ours renames the type of one overload, theirs adds an overload below it. The result has both; the commit kept the old type name. |
| csharp | [AutoMapper/AutoMapper 75b8a0becc](https://github.com/AutoMapper/AutoMapper/commit/75b8a0beccc0f99d49e3a5a4bcf7136e4aa935be) | `src/AutoMapper/Mappers/FromStringDictionaryMapper.cs` | Ours corrects the name MapDynamicMehod to MapDynamicMethod where it is declared and used. The result has it corrected in all places; the commit went back to the misspelled one. |
| csharp | [DapperLib/Dapper bbbe18d5c1](https://github.com/DapperLib/Dapper/commit/bbbe18d5c112d075469ee73699ead9bfdc5327bf) | `DapperTests NET45/Tests.cs` | The same tokens of both sides; the commit in addition formatted some lines by hand. |
| csharp | [DapperLib/Dapper 5db1de6566](https://github.com/DapperLib/Dapper/commit/5db1de6566633a8ac63c98f95e18733b11049d82) | `tests/Dapper.Tests/Providers/SqliteTests.cs` | All three versions end their lines with CR LF and so does the result; the commit has LF only. |
| csharp | [Humanizr/Humanizer 73c504304e](https://github.com/Humanizr/Humanizer/commit/73c504304e36edb88f00bd2a442adb34f04e772b) | `src/Humanizer.Tests/TruncatorTests.cs` | Both sides add test data. The result keeps the display names as they were written; the commit numbered them anew by hand. |
| csharp | [Humanizr/Humanizer 314bf35dbe](https://github.com/Humanizr/Humanizer/commit/314bf35dbea8f08c547159566d57675c7e8154b0) | `src/Humanizer/InflectorExtensions.cs` | Ours adds ToPossessive with the `using Humanizer;` it needs, theirs changes other methods. The result has both; the commit wrote the method anew. |
| csharp | [NLog/NLog 27b190e629](https://github.com/NLog/NLog/commit/27b190e6299d8fcc985cc2d04f00563e63dae04e) | `src/NLog/MessageTemplates/ValueFormatter.cs` | Only a blank line is different from the commit. |
| csharp | [NLog/NLog 1b15d59f3e](https://github.com/NLog/NLog/commit/1b15d59f3e7812b49302d382181b2af0396dc067) | `tests/NLog.UnitTests/Layouts/JsonLayoutTests.cs` | Theirs adds tests that set IncludeAllProperties, ours changes other places. All are kept as written; the commit in addition renamed the property in them, marked two as obsolete and shortened a message by hand. |
| csharp | [NLog/NLog f3a8d5c86d](https://github.com/NLog/NLog/commit/f3a8d5c86ddd33b8e394a8e8210da5170482eef6) | `tests/NLog.UnitTests/Targets/AsyncTaskTargetTest.cs` | Each side adds tests at the same place. The commit has AsyncTaskTarget_FlushWhenBlocked at another place among them. |
| java | [junit-team/junit-framework b70debfb8d](https://github.com/junit-team/junit-framework/commit/b70debfb8d209166eb995b006e8e12a63e045873) | `junit-commons/src/main/java/org/junit/gen5/commons/util/ReflectionUtils.java` | Ours adds findInnerClasses and imports java.util.*, theirs adds findMethod with its checks. Both are there once; the commit placed them elsewhere. |
| java | [junit-team/junit-framework bfdad83184](https://github.com/junit-team/junit-framework/commit/bfdad831842f3e839ee64e3103434b87316cbd2c) | `junit-engine-api/src/main/java/org/junit/gen5/engine/AbstractTestDescriptor.java` | Ours adds getChildren, theirs setSource and getSource. All three are there; the commit in addition made getChildren return an unmodifiable set. |
| java | [junit-team/junit-framework c1cf372662](https://github.com/junit-team/junit-framework/commit/c1cf37266268ce655b0c46b68e8f4bd25d6cbd98) | `junit5-engine/src/main/java/org/junit/gen5/engine/junit5/descriptor/MethodTestDescriptor.java` | Ours removes a static import together with the only call that used it. The result is without both; the commit kept the import, unused. |
| java | [mockito/mockito 8bc21ed691](https://github.com/mockito/mockito/commit/8bc21ed691955e3a6c11a2758a5efe86f2af4a9c) | `src/main/java/org/mockito/internal/creation/bytebuddy/MockMethodAdvice.java` | Theirs removes the import of Modifier, whose last use it removes too. The result is without it; the commit kept it and sorted the imports. |
| java | [mockito/mockito 6965164a7c](https://github.com/mockito/mockito/commit/6965164a7c8392c2020343b0cb6f5a585d7e8935) | `src/main/java/org/mockito/internal/handler/MockHandlerImpl.java` | The same lines; one static import and a blank line stand at another place than in the commit. |
| kotlin | [JetBrains/Exposed a93cb8443c](https://github.com/JetBrains/Exposed/commit/a93cb8443cada0dab8f6d389c600c35a3d2de8ec) | `exposed/src/main/kotlin/org/jetbrains/exposed/sql/Database.kt` | Theirs adds useNestedTransactions and the import of the transactions package. Both are kept; the commit has the import at another line. |
| kotlin | [JetBrains/Exposed 9c38f237c5](https://github.com/JetBrains/Exposed/commit/9c38f237c5700bcaa8549be41a3a41b81cba8363) | `src/main/kotlin/org/jetbrains/exposed/sql/Database.kt` | Only the blanks on an empty line, which both sides have, are different from the commit. |
| kotlin | [JetBrains/Exposed 4809aa61f1](https://github.com/JetBrains/Exposed/commit/4809aa61f1dd66306208d70cd19ab0d9313ad4f7) | `src/test/kotlin/org/jetbrains/exposed/sql/tests/DatabaseTestsBase.kt` | Theirs replaces star imports by single ones, ours changes functions that use nothing else of those packages. The result has the single imports; the commit kept the stars. |
| kotlin | [Kotlin/kotlinx.coroutines 1e0a2f0ad3](https://github.com/Kotlin/kotlinx.coroutines/commit/1e0a2f0ad358c49d97602ee01ecf76602721fa4f) | `common/kotlinx-coroutines-core-common/src/JobSupport.kt` | Theirs adds cancel() next to what ours changes. The result has it as theirs wrote it; the commit gave it a new comment by hand. |
| kotlin | [Kotlin/kotlinx.coroutines 1e0a2f0ad3](https://github.com/Kotlin/kotlinx.coroutines/commit/1e0a2f0ad358c49d97602ee01ecf76602721fa4f) | `common/kotlinx-coroutines-core-common/src/channels/Broadcast.kt` | Theirs adds an override of cancel(), ours changes other members. The result keeps it; the commit dropped it. |
| kotlin | [Kotlin/kotlinx.coroutines 4df1d61ef7](https://github.com/Kotlin/kotlinx.coroutines/commit/4df1d61ef7bf43042ef5748c2a74032844b845bc) | `core/kotlinx-coroutines-core/test/guide/test/TestUtil.kt` | Only a blank line is different from the commit. |
| kotlin | [ktorio/ktor bb73cb1d50](https://github.com/ktorio/ktor/commit/bb73cb1d5040d0d96a6ac2873833de4102ed8e17) | `ktor-client/ktor-client-webrtc/js/src/io/ktor/client/webrtc/browser/LibDom.kt` | Ours makes a property a `val` and adds a companion object, theirs changes other lines. The result has ours' form; the commit went back to `var`. |
| kotlin | [ktorio/ktor 39c7ae0769](https://github.com/ktorio/ktor/commit/39c7ae0769b5a1fc8008cc0f2ec0a5573d0d2902) | `ktor-server/ktor-server-core/jvm/src/io/ktor/server/engine/DefaultTransformJvm.kt` | The result keeps three imports that both sides have; the commit removed them, for nothing uses them. |
| kotlin | [ktorio/ktor 69ed967bbf](https://github.com/ktorio/ktor/commit/69ed967bbfa4cb1369b99e5348a46a463648eac9) | `ktor-server/ktor-server-netty/jvm/test/io/ktor/tests/server/netty/NettySpecificTest.kt` | Theirs imports NettyHttp1Handler alone instead of the whole package. The result has that import; the commit kept the star and sorted the lines. |
| kotlin | [ktorio/ktor 39c7ae0769](https://github.com/ktorio/ktor/commit/39c7ae0769b5a1fc8008cc0f2ec0a5573d0d2902) | `ktor-server/ktor-server-plugins/ktor-server-openapi/jvm/test/io/ktor/server/plugins/openapi/OpenAPITest.kt` | Theirs' star imports stand next to single ones of ours. A name imported both ways is the same name; the commit sorted the imports and removed the single ones. |
| php | [composer/composer 928e19e637](https://github.com/composer/composer/commit/928e19e63720947dc4189d587f6b20a47ac64a00) | `tests/Composer/Test/Util/AuthHelperTest.php` | Theirs adds tests with the declarations as they were at its time, ours modernises the others. All are kept; the commit adapted the new tests by hand. |
| php | [sebastianbergmann/phpunit 021daf0782](https://github.com/sebastianbergmann/phpunit/commit/021daf07829264ab920250b1e6d6fa34df58a9b2) | `src/Framework/Assert/Functions.php` | The same `use` lines; the one of the event facade stands at another line than in the commit. |
| php | [sebastianbergmann/phpunit cf04db9b1e](https://github.com/sebastianbergmann/phpunit/commit/cf04db9b1edf06c9a501e6f5f9d10d92c33dd415) | `src/Runner/Phpt/TestCase.php` | The same `use` lines; the one of NestedTestRunGuard stands at another line than in the commit. |
| php | [sebastianbergmann/phpunit 258d49179b](https://github.com/sebastianbergmann/phpunit/commit/258d49179b99d38f3113caa75e2a5c1f91307b89) | `src/Runner/ShutdownHandler.php` | Each side adds a static property to the class. Both are there; the commit has $details at the other place. |
| php | [sebastianbergmann/phpunit 9ceafcbdfe](https://github.com/sebastianbergmann/phpunit/commit/9ceafcbdfeaf951fd2eda39327600dfc29ede154) | `tests/_files/TestWithHookMethodsPrioritizedTest.php` | Ours writes the attribute with the named argument `priority:`, theirs adds a method. The result has both; the commit dropped the name of the argument. |
| php | [sebastianbergmann/phpunit 69de467eda](https://github.com/sebastianbergmann/phpunit/commit/69de467eda3032f2fe773c97dd77ab14c333b7e7) | `tests/unit/Metadata/Parser/AttributeParserTestCase.php` | The same `use` lines; the one of CounterexampleFormatterTest stands at another line than in the commit. |
| php | [sebastianbergmann/phpunit 258d49179b](https://github.com/sebastianbergmann/phpunit/commit/258d49179b99d38f3113caa75e2a5c1f91307b89) | `tests/unit/TextUI/Command/Commands/ShowEffectiveConfigurationCommandTest.php` | Theirs' expected lines about the PHAR and its test name are kept next to ours' new test; the commit left them out and named the test otherwise by hand. |
| php | [sebastianbergmann/phpunit 258d49179b](https://github.com/sebastianbergmann/phpunit/commit/258d49179b99d38f3113caa75e2a5c1f91307b89) | `tests/unit/TextUI/Configuration/Cli/BuilderTest.php` | The same `use` lines; the one of CpuCoreCounter stands at another line than in the commit. |
| php | [sebastianbergmann/phpunit 25a7fd01c9](https://github.com/sebastianbergmann/phpunit/commit/25a7fd01c9238b8b96b02e54bc9aa78cba59aaa7) | `tests/unit/Util/PHP/JobRunnerTest.php` | Ours adds tests of the server variables, theirs others. All are there as written; the commit left out testDoesNotForwardServerVariablesThatAreNotEnvironmentVariables and adapted others by hand. |
| php | [symfony/console e69f154b4e](https://github.com/symfony/console/commit/e69f154b4e11df2e4b70a8549f53e17791af0f74) | `Command/CompleteCommand.php` | Theirs adds setApplication with a default of null, ours changes other lines. The result has it as written; the commit took the default and func_get_args() out by hand. |
| php | [symfony/console ce04862843](https://github.com/symfony/console/commit/ce04862843e1c242910263891befb6427b25f0c2) | `Formatter/OutputFormatter.php` | Only a blank line is different from the commit. |
| php | [symfony/console ac3d93e8c4](https://github.com/symfony/console/commit/ac3d93e8c4afb9f7dd14bd3223977621ed15b18a) | `Tests/ApplicationTest.php` | Theirs adds a test with an annotation, ours turns the annotations it knows into attributes. The new test keeps its annotation; the commit turned it into an attribute by hand. |
| php | [symfony/console d20ac71e24](https://github.com/symfony/console/commit/d20ac71e245ed88473658ad2d401662143515e51) | `Tests/ApplicationTest.php` | Theirs' new tests are kept as written, with annotations; the commit turned these into attributes and added one more test by hand. |
| php | [symfony/console aba6f6101c](https://github.com/symfony/console/commit/aba6f6101ccba61033d2938490931278ab91508b) | `Tests/Command/InvokableCommandTest.php` | Each side adds tests for map input at the end of the class. All are there once; the commit has the three of one side after the others. |
| php | [symfony/console c590bff72b](https://github.com/symfony/console/commit/c590bff72b3b2bc90c9ff9bbe76e663cf6dc34ee) | `Tests/Command/InvokableCommandTest.php` | The same `use` lines; the one of ServiceLocator stands at another line than in the commit. |
| php | [symfony/console 1a0df7e4e6](https://github.com/symfony/console/commit/1a0df7e4e6aebdfc543d84b57b2f25ff9f7be348) | `Tests/Helper/OutputWrapperTest.php` | Each side adds a test at the same place; testWrapReplacesMalformedUtf8 stands before the other here and after it in the commit. |
| php | [symfony/console 40406d8983](https://github.com/symfony/console/commit/40406d898380eacb7f1aa485597ee63cdaa4e50a) | `Tests/Helper/OutputWrapperTest.php` | Each side adds a test; testWrapReplacesMalformedUtf8 has another neighbour than in the commit, with the same lines. |
| php | [symfony/console 5f4a8b57d4](https://github.com/symfony/console/commit/5f4a8b57d4d7d7febb8ce20f3633d2b5d68061c7) | `Tests/Helper/OutputWrapperTest.php` | Each side adds a test; testWrapKeepsTheWholeMessageOfMalformedUtf8 stands at another place than in the commit, with the same lines. |
| php | [symfony/console 224fcc742f](https://github.com/symfony/console/commit/224fcc742f6f9ad0e33bf3d524779131849722ec) | `Tests/Style/SymfonyStyleTest.php` | The same `use` lines; the one of TreeHelper stands at another line than in the commit. |
| php | [symfony/console c155fbd5b7](https://github.com/symfony/console/commit/c155fbd5b7e80b896f8ce628f9da614a0c0d8588) | `Tests/Tester/CommandTesterTest.php` | Two `use` lines and the helper createDisplayConfigurationCommand stand at another place than in the commit; the lines are the same. |
| php | [symfony/http-foundation 0e3459b9f9](https://github.com/symfony/http-foundation/commit/0e3459b9f9a1b8b90dfebe23f6ca066018750a5c) | `RequestMatcher.php` | Ours adds a trigger_deprecation call, theirs a `use` line below it, which PHP allows. Both are kept; the commit in addition wrote a backslash before sprintf. |
| php | [symfony/http-foundation 5848722989](https://github.com/symfony/http-foundation/commit/5848722989ba263dd9c35b93bd79c902d58eda69) | `Tests/BinaryFileResponseTest.php` | Theirs adds a test with an annotation where ours has attributes. It is kept as written; the commit turned the annotation into an attribute by hand. |
| php | [symfony/http-foundation 7969fd9580](https://github.com/symfony/http-foundation/commit/7969fd958021f695104e9990e41fced8f3bfac6e) | `Tests/File/UploadedFileTest.php` | Ours turns annotations into attributes, theirs adds a test for uploaded files. The new test keeps its annotation, which the commit turned into an attribute by hand. |
| php | [symfony/http-foundation 09f049a290](https://github.com/symfony/http-foundation/commit/09f049a29042f1b4f369926fdff7da38a9ecce19) | `Tests/FileBagTest.php` | Ours turns the annotations of the class into attributes, theirs adds a test for the file bag. The new one keeps its annotation; the commit turned it into an attribute. |
| php | [symfony/http-foundation fd087d43a4](https://github.com/symfony/http-foundation/commit/fd087d43a4f723090e3675bb20bed43bd0e9c702) | `Tests/RequestMatcher/PortRequestMatcherTest.php` | Ours turns the annotation of the first test into an attribute, theirs adds a second test. It keeps its annotation; the commit turned it into an attribute by hand. |
| php | [symfony/http-kernel ca370cd45c](https://github.com/symfony/http-kernel/commit/ca370cd45cd51506d41a51ebacd12430f58a4f3a) | `HttpCache/ResponseCacheStrategy.php` | Theirs adds the property $vary without a type, ours gives the others types. Both are there; the commit gave the new one the type `array` by hand. |
| php | [symfony/http-kernel a3d9721827](https://github.com/symfony/http-kernel/commit/a3d97218274bec062a02272d759aee873618b1e6) | `Tests/Controller/ArgumentResolver/RequestPayloadValueResolverTest.php` | The same `use` lines; the one of DecoderInterface stands at another line than in the commit. |
| php | [symfony/http-kernel ade4d2fbd1](https://github.com/symfony/http-kernel/commit/ade4d2fbd1c4c21d70bd455a075c5b83069dd5ea) | `Tests/Controller/ArgumentResolver/RequestPayloadValueResolverTest.php` | The same `use` lines; the one of ExtraAttributesException stands at another line than in the commit. |
| php | [symfony/http-kernel a45b8eb860](https://github.com/symfony/http-kernel/commit/a45b8eb8601843db1251242d312a86f855af2a92) | `Tests/DataCollector/EventDataCollectorTest.php` | Each side adds a test; testResetAndLateCollectReleaseCurrentRequest stands at another place than in the commit, with the same lines. |
| php | [symfony/http-kernel 1ef3d56e70](https://github.com/symfony/http-kernel/commit/1ef3d56e7090b86eb33fafac120bcc6e0688d6af) | `Tests/DependencyInjection/ControllerArgumentValueResolverPassTest.php` | The same `use` lines; the one of the query parameter resolver stands at another line than in the commit. |
| php | [symfony/http-kernel 5f6400c86b](https://github.com/symfony/http-kernel/commit/5f6400c86b8110cb60a5b75a84efcc6c4ba10bd1) | `Tests/Event/ControllerEventTest.php` | Each side adds a test; the one of the lazy controller's attributes stands at another place than in the commit, with the same lines. |
| php | [symfony/http-kernel b10679782c](https://github.com/symfony/http-kernel/commit/b10679782c1a6d4ae43903b000b6e45a6e05dcfe) | `Tests/EventListener/CacheAttributeListenerTest.php` | Theirs adds tests with annotations where ours has attributes. They are kept as written; the commit turned the annotations into attributes by hand. |
| php | [symfony/http-kernel c8441a0055](https://github.com/symfony/http-kernel/commit/c8441a0055c09e10117714b6583dbf91a9300ecc) | `Tests/EventListener/CacheAttributeListenerTest.php` | Both sides' tests are kept as written; the commit rewrote some and added others for IsSignatureValid by hand, which neither side has. |
| php | [symfony/http-kernel e50f8b17c5](https://github.com/symfony/http-kernel/commit/e50f8b17c5be53b9c041621cc5af0b30d6b937de) | `Tests/EventListener/CacheAttributeListenerTest.php` | The same `use` lines; the one of EventDispatcher stands at another line than in the commit. |
| php | [symfony/http-kernel 4beb2295f1](https://github.com/symfony/http-kernel/commit/4beb2295f179eee65018468bd96f1bfc7aeab082) | `Tests/EventListener/ProfilerListenerTest.php` | The same `use` lines; two of the data collectors stand at another line than in the commit. |
| php | [symfony/http-kernel 2a0ef3b7ed](https://github.com/symfony/http-kernel/commit/2a0ef3b7edf105dd2f859dcd5e89ac1294acd3ae) | `Tests/EventListener/RateLimitAttributeListenerTest.php` | The tests of both sides are there once; the commit has one more, written while merging. |
| php | [symfony/http-kernel b6c93be698](https://github.com/symfony/http-kernel/commit/b6c93be69829b2e67adb0f2c5c7af713085452e9) | `Tests/HttpCache/HttpCacheTest.php` | Theirs' new cache test keeps its annotation where ours has attributes; the commit turned it into an attribute by hand. |
| php | [symfony/http-kernel 08a484058c](https://github.com/symfony/http-kernel/commit/08a484058ce4b7a809b43ca451a58b1168b65b1a) | `Tests/KernelTest.php` | Both sides' changes are there; the commit in addition took the last arguments of one HttpCache definition out by hand. |
| php | [symfony/http-kernel 8b22062de9](https://github.com/symfony/http-kernel/commit/8b22062de9c989638a5729b567f795aaa919eacd) | `Tests/KernelTest.php` | Theirs adds a test and the class it uses. The result keeps both; the commit left them out. |
| php | [symfony/http-kernel ad829c205a](https://github.com/symfony/http-kernel/commit/ad829c205a285db2c40c81ee43ac687252b783d1) | `Tests/KernelTest.php` | Each side adds classes at the end of the file; DuplicateNameBundleA and B stand before the others here and after them in the commit. |
| php | [symfony/http-kernel d2578f32ad](https://github.com/symfony/http-kernel/commit/d2578f32ad42681fbdaec1ca79877bbb0efaad2f) | `Tests/UriSignerTest.php` | Theirs adds eleven tests for the branch 5.4. The result keeps them; the commit left them out. |
| swift | [ReactiveX/RxSwift 7fbdb02610](https://github.com/ReactiveX/RxSwift/commit/7fbdb0261059ba0029801a39ac9638406dbd9f89) | `RxCocoa/Common/Observable+Bind.swift` | Only blank space is different from the commit. |
| swift | [ReactiveX/RxSwift c21fbada8b](https://github.com/ReactiveX/RxSwift/commit/c21fbada8b93a884097dba712bdafe2ce2c68989) | `RxCocoa/Deprecated.swift` | The same functions; assignedProxyFor and currentDelegateFor stand at another place than in the commit. |
| swift | [ReactiveX/RxSwift cfb8b1558a](https://github.com/ReactiveX/RxSwift/commit/cfb8b1558ae5fa117521f1c0cb1a110479d395c1) | `Tests/RxCocoaTests/UICollectionView+RxTests.swift` | Theirs adds tests in the Swift syntax of its time, ours translates the ones it knows. The result has the new tests as written; the commit translated them to Swift 3 by hand. |
| swift | [onevcat/Kingfisher d260ed0d9c](https://github.com/onevcat/Kingfisher/commit/d260ed0d9cfd08288cd95953e628e86cfb1bfaa3) | `Tests/KingfisherTests/ImageBinderTests.swift` | Only blank space is different from the commit. |
| swift | [onevcat/Kingfisher 67fbcddf52](https://github.com/onevcat/Kingfisher/commit/67fbcddf5266d3dd9402d8c1bd33875cf4ba678f) | `Tests/KingfisherTests/KingfisherOptionsInfoTests.swift` | Each side adds a test; testBorderOptionSetter stands at another place than in the commit, with the same lines. |
| swift | [vapor/vapor 498018846f](https://github.com/vapor/vapor/commit/498018846f98fdf2154de6da0a7824e8de7729fd) | `Sources/Vapor/Deprecated.swift` | Only blank space is different from the commit. |
| swift | [vapor/vapor 394ec9ea72](https://github.com/vapor/vapor/commit/394ec9ea7214a96745509b855b576ce28af54d61) | `Sources/Vapor/Engine/Client.swift` | Only blank space is different from the commit. |

The earlier languages, with the build measured above:

- The nine earlier languages: 682 conflicted files from 12 histories, merged in 4 combinations of their sides with the
  crate of the baseline and with this one: 2,726 merges, 0 different (the text, the outcome and the names of the
  conflicts; one Lua file made the old crate crash and now merges).
