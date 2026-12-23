//! One small merge per kind of file: both sides add something at one place, so git's line merge conflicts and a
//! build merges it only with the grammar for it. The contract test of this crate asks the library, the driver test
//! of `spruce-vcs` the binary; `scripts/langs1_features.sh` runs both in builds with other features.

/// The cargo features of the grammars, in the order of the table of languages.
pub const FEATURES: [&str; 16] = [
    "javascript",
    "typescript",
    "python",
    "rust",
    "go",
    "lua",
    "ruby",
    "json",
    "toml",
    "java",
    "kotlin",
    "swift",
    "c",
    "cpp",
    "csharp",
    "php",
];

/// The features this build was asked for: `LANGS1_FEATURES` when the script says so (names with commas; empty: no
/// grammar), else those the test was compiled with. This file is the module `samples` there.
#[macro_export]
macro_rules! features_of_this_build {
    () => {{
        let compiled: Vec<&'static str> = [
            ("javascript", cfg!(feature = "javascript")),
            ("typescript", cfg!(feature = "typescript")),
            ("python", cfg!(feature = "python")),
            ("rust", cfg!(feature = "rust")),
            ("go", cfg!(feature = "go")),
            ("lua", cfg!(feature = "lua")),
            ("ruby", cfg!(feature = "ruby")),
            ("json", cfg!(feature = "json")),
            ("toml", cfg!(feature = "toml")),
            ("java", cfg!(feature = "java")),
            ("kotlin", cfg!(feature = "kotlin")),
            ("swift", cfg!(feature = "swift")),
            ("c", cfg!(feature = "c")),
            ("cpp", cfg!(feature = "cpp")),
            ("csharp", cfg!(feature = "csharp")),
            ("php", cfg!(feature = "php")),
        ]
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect();
        if let Ok(asked) = std::env::var("LANGS1_FEATURES") {
            let mut asked: Vec<&str> = asked.split(',').filter(|f| !f.is_empty()).collect();
            asked.sort_by_key(|f| samples::FEATURES.iter().position(|x| x == f));
            assert_eq!(compiled, asked, "the features compiled in are those asked for");
        }
        compiled
    }};
}

pub struct Sample {
    /// Any of these features is enough.
    pub features: &'static [&'static str],
    pub path: &'static str,
    /// The text around the place where both sides add a line.
    before: &'static str,
    after: &'static str,
    /// The line of each side, with `NAME` in it.
    line: &'static str,
}

impl Sample {
    pub fn base(&self) -> String {
        format!("{}{}", self.before, self.after)
    }
    pub fn side(&self, name: &str) -> String {
        format!("{}{}{}", self.before, self.line.replace("NAME", name), self.after)
    }
    pub fn merged(&self) -> String {
        format!("{}{}{}{}", self.before, self.line.replace("NAME", "one"), self.line.replace("NAME", "two"), self.after)
    }
}

const fn sample(
    features: &'static [&'static str],
    path: &'static str,
    before: &'static str,
    line: &'static str,
    after: &'static str,
) -> Sample {
    Sample { features, path, before, after, line }
}

/// Every language, every file pattern of the new ones, and the kinds of `.h` file.
pub const SAMPLES: &[Sample] = &[
    sample(&["javascript"], "a.js", "function a() {}\n", "function NAME() {}\n", ""),
    sample(&["typescript"], "a.ts", "function a(): void {}\n", "function NAME(): void {}\n", ""),
    sample(&["typescript"], "a.tsx", "function a() { return <b/>; }\n", "function NAME() { return <b/>; }\n", ""),
    sample(&["python"], "a.py", "def a(): pass\n", "def NAME(): pass\n", ""),
    sample(&["rust"], "a.rs", "fn a() {}\n", "fn NAME() {}\n", ""),
    sample(&["go"], "a.go", "package a\n\nfunc a() {}\n", "func NAME() {}\n", ""),
    sample(&["lua"], "a.lua", "function a() end\n", "function NAME() end\n", ""),
    sample(&["ruby"], "a.rb", "def a; end\n", "def NAME; end\n", ""),
    sample(&["json"], "a.json", "{\n  \"a\": 1,\n", "  \"NAME\": 2,\n", "  \"z\": 3\n}\n"),
    sample(&["toml"], "a.toml", "[a]\nx = 1\n", "[NAME]\nx = 1\n", ""),
    sample(&["java"], "A.java", "class A {\n    int a;\n", "    int NAME;\n", "}\n"),
    sample(&["kotlin"], "a.kt", "fun a() {}\n", "fun NAME() {}\n", ""),
    sample(&["kotlin"], "build.gradle.kts", "fun a() {}\n", "fun NAME() {}\n", ""),
    sample(&["swift"], "a.swift", "func a() {}\n", "func NAME() {}\n", ""),
    sample(&["c"], "a.c", "int a(void);\n", "int NAME(void);\n", ""),
    sample(&["cpp"], "a.cc", "int a();\n", "int NAME();\n", ""),
    sample(&["cpp"], "a.cpp", "int a();\n", "int NAME();\n", ""),
    sample(&["cpp"], "a.cxx", "int a();\n", "int NAME();\n", ""),
    sample(&["cpp"], "a.hpp", "int a();\n", "int NAME();\n", ""),
    sample(&["cpp"], "a.hh", "int a();\n", "int NAME();\n", ""),
    sample(&["cpp"], "a.hxx", "int a();\n", "int NAME();\n", ""),
    // a header both grammars read, one only C reads, one only C++ reads
    sample(&["c", "cpp"], "both.h", "int a(int x);\n", "int NAME(int x);\n", ""),
    sample(&["c"], "only_c.h", "static int a(int x) { int new = x; return new; }\n", "int NAME(int x);\n", ""),
    sample(&["cpp"], "only_cpp.h", "namespace n {\nint a();\n", "int NAME();\n", "}\n"),
    sample(&["csharp"], "A.cs", "class A\n{\n    int a;\n", "    int NAME;\n", "}\n"),
    sample(&["php"], "a.php", "<?php\nfunction a() {}\n", "function NAME() {}\n", ""),
];

/// Whether a build with `features` merges the sample by declarations.
pub fn known(s: &Sample, features: &[&str]) -> bool {
    s.features.iter().any(|f| features.contains(f))
}
