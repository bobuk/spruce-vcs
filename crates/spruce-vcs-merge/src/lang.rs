//! Languages. Each one is a single description in [`SPECS`]: its grammar, its file patterns, what its nodes are
//! (declarations and what names them, imports, bodies with declarations of their own, comments and attributes), and
//! for the languages of [`Strict`] what the checks of `strict.rs` need. Recognising a file, the `.gitattributes`
//! patterns and `lockmerge::CODE_FILES` of spruce-vcs-core all come from that one table. Cutting a file into
//! declarations, matching and merging them is shared (`lib.rs`).

use tree_sitter::{Language, Node};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    JavaScript,
    TypeScript,
    Tsx,
    Python,
    Rust,
    Go,
    Lua,
    Ruby,
    Json,
    Toml,
    Java,
    Kotlin,
    Swift,
    C,
    Cpp,
    CSharp,
    Php,
    Scala,
    Dart,
    Elixir,
    Zig,
    Bash,
    Markdown,
    Hcl,
    Haskell,
    R,
}

/// What a node in a list of declarations is.
pub enum Role<'t> {
    /// Comments, attributes, decorators: they belong to the declaration that follows (or to the list's end).
    Trivia,
    /// A named declaration: merged by name.
    Entity(String),
    /// An import: kept when either side has it (union), dropped when one side removed it.
    Import,
    /// A named declaration with a body of declarations of its own (class, impl, module): merged member by member.
    Container(String, Node<'t>),
    /// Anything else (statements): kept in order; only one side may change these in one list.
    Anon,
}

/// How the nodes of some kinds are read.
enum Is {
    Import,
    /// `word name`, the name from this field; without one a statement.
    Named(&'static str, &'static str),
    /// `word name` with a body of declarations: the fields of the name and of the body.
    Scope(&'static str, &'static str, &'static str),
    /// [`Is::Scope`], also when the body is empty: the first members both sides give it are merged too.
    Open(&'static str, &'static str, &'static str),
    /// Syntax that needs a look of its own.
    By(for<'t> fn(Node<'t>, &[u8]) -> Role<'t>),
}

/// The node kinds of a grammar: comments and attributes that stand in front of declarations, and declarations.
/// Everything else is a statement.
struct Rules {
    trivia: &'static [&'static str],
    decls: &'static [(&'static [&'static str], Is)],
}

impl Rules {
    fn role<'t>(&self, n: Node<'t>, src: &[u8]) -> Role<'t> {
        let kind = n.kind();
        if self.trivia.contains(&kind) {
            return Role::Trivia;
        }
        match self.decls.iter().find(|(kinds, _)| kinds.contains(&kind)) {
            None => Role::Anon,
            Some((_, Is::Import)) => Role::Import,
            Some((_, Is::Named(word, name))) => named(n, name, word, src),
            Some((_, Is::Scope(word, name, body))) => {
                container(format!("{word} {}", field(n, name, src).unwrap_or("")), n.child_by_field_name(body))
            }
            Some((_, Is::Open(word, name, body))) => {
                open(format!("{word} {}", field(n, name, src).unwrap_or("")), n.child_by_field_name(body))
            }
            Some((_, Is::By(f))) => f(n, src),
        }
    }
}

/// The name of a declaration, by its key, its node and the text, and whether others may share it.
type Slot = fn(&str, Node, &[u8]) -> Option<(String, bool)>;

/// What the checks of `strict.rs` need to know of a language. A language with this gets a structural merge only when
/// all three versions parse without an error and nothing in them is ambiguous; the languages without it (the first
/// nine) merge as they always did.
pub(crate) struct Strict {
    /// The first words of the keys whose order among each other means nothing (functions, types, imports). Two
    /// declarations where one is not of these keep the order each side gives them.
    pub free: &'static [&'static str],
    /// The name a declaration takes in its scope, so that two sides adding the same name in two ways (a class and a
    /// record, two imports of one alias) is seen: (name, may others that say so too have it: overloads).
    pub slot: Slot,
    /// A node kind that ends a list of enumerators (what follows them in the same body).
    pub list_end: &'static [&'static str],
    /// A tree without errors that still is not this language (a C grammar reads `class A { }` as a function).
    pub misread: fn(Node) -> bool,
    /// Node kinds that only hold a part of a list: their children are elements of the list around them.
    pub flat: &'static [&'static str],
    /// The declaration a node is a part of, when one is written as several nodes in a row (the clauses of a function,
    /// a signature and its equations): neighbours of one name are one declaration, in the order they have.
    pub cluster: fn(Node, &[u8]) -> Option<String>,
    /// Whether what ours and theirs add at one place can stand in either order, beyond what holds for every language.
    pub apart: fn(&Added, &Added) -> bool,
    /// A preprocessor reads `#define`, `#undef` and `#include` wherever a line starts with them, inside a body too.
    pub macros: bool,
}

/// A declaration or statement one side adds.
pub(crate) struct Added {
    pub key: String,
    pub anon: bool,
    pub text: String,
}

/// What most strict languages leave as it is.
const STRICT: Strict = Strict {
    free: &[],
    slot: |_, _, _| None,
    list_end: &[],
    misread: |_| false,
    flat: &[],
    cluster: |_, _| None,
    apart: |_, _| true,
    macros: false,
};

/// One language, all of it.
struct Spec {
    lang: Lang,
    name: &'static str,
    /// The cargo feature that compiles its grammar in.
    feature: &'static str,
    /// File patterns, as in `.gitattributes`.
    patterns: &'static [&'static str],
    /// Whole file names that are this language too, but get no `.gitattributes` line.
    names: &'static [&'static str],
    /// Whole file names the patterns catch that are another thing (lock files).
    not: &'static [&'static str],
    grammar: fn() -> Option<Language>,
    rules: Rules,
    /// The module an import names, when it is not its whole text that identifies it.
    import_key: fn(Node, &[u8]) -> Option<String>,
    /// Lists whose elements do not depend on their order.
    order_free: &'static [&'static str],
    /// A child of a container's body that is part of its header.
    header: fn(Node, Node) -> bool,
    strict: Option<Strict>,
}

macro_rules! grammar {
    ($feature:literal, $lang:expr) => {{
        fn get() -> Option<Language> {
            #[cfg(feature = $feature)]
            return Some($lang.into());
            #[cfg(not(feature = $feature))]
            None
        }
        get
    }};
}

fn whole(_: Node, _: &[u8]) -> Option<String> {
    None
}

fn no_header(_: Node, _: Node) -> bool {
    false
}

const JS_ORDER_FREE: &[&str] = &[
    "object",
    "switch_body",
    "named_imports",
    "export_clause",
    "enum_body",
    "object_type",
    "interface_body",
    "class_body",
];

const SPECS: [Spec; 26] = [
    Spec {
        lang: Lang::JavaScript,
        name: "javascript",
        feature: "javascript",
        patterns: &["*.js", "*.mjs", "*.cjs", "*.jsx"],
        names: &[],
        not: &[],
        grammar: grammar!("javascript", tree_sitter_javascript::LANGUAGE),
        rules: JS,
        import_key: js_module,
        order_free: JS_ORDER_FREE,
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::TypeScript,
        name: "typescript",
        feature: "typescript",
        patterns: &["*.ts", "*.mts", "*.cts"],
        names: &[],
        not: &[],
        grammar: grammar!("typescript", tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
        rules: JS,
        import_key: js_module,
        order_free: JS_ORDER_FREE,
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Tsx,
        name: "tsx",
        feature: "typescript",
        patterns: &["*.tsx"],
        names: &[],
        not: &[],
        grammar: grammar!("typescript", tree_sitter_typescript::LANGUAGE_TSX),
        rules: JS,
        import_key: js_module,
        order_free: JS_ORDER_FREE,
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Python,
        name: "python",
        feature: "python",
        patterns: &["*.py", "*.pyi"],
        names: &[],
        not: &[],
        grammar: grammar!("python", tree_sitter_python::LANGUAGE),
        rules: PYTHON,
        import_key: |n, src| {
            let from = n.kind() == "import_from_statement";
            field(n, "module_name", src).filter(|_| from).map(|m| format!("from {m}"))
        },
        order_free: &["dictionary"],
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Rust,
        name: "rust",
        feature: "rust",
        patterns: &["*.rs"],
        names: &[],
        not: &[],
        grammar: grammar!("rust", tree_sitter_rust::LANGUAGE),
        rules: RUST,
        import_key: |n, src| text(n, src).split_once('{').map(|(head, _)| squash(head)),
        order_free: &[
            "enum_variant_list",
            "field_declaration_list",
            "field_initializer_list",
            "match_block",
            "declaration_list",
            "use_list",
        ],
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Go,
        name: "go",
        feature: "go",
        patterns: &["*.go"],
        names: &[],
        not: &[],
        grammar: grammar!("go", tree_sitter_go::LANGUAGE),
        rules: GO,
        import_key: whole,
        order_free: &["field_declaration_list", "import_spec_list", "literal_value"],
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Lua,
        name: "lua",
        feature: "lua",
        patterns: &["*.lua"],
        names: &[],
        not: &[],
        grammar: grammar!("lua", tree_sitter_lua::LANGUAGE),
        rules: LUA,
        import_key: whole,
        order_free: &["table_constructor"],
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Ruby,
        name: "ruby",
        feature: "ruby",
        patterns: &["*.rb", "*.rake", "*.gemspec"],
        names: &["Rakefile", "Gemfile"],
        not: &[],
        grammar: grammar!("ruby", tree_sitter_ruby::LANGUAGE),
        rules: RUBY,
        import_key: whole,
        order_free: &["hash"],
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Json,
        name: "json",
        feature: "json",
        patterns: &["*.json"],
        names: &[],
        not: &[],
        grammar: grammar!("json", tree_sitter_json::LANGUAGE),
        rules: JSON,
        import_key: whole,
        order_free: &["object"],
        header: no_header,
        strict: None,
    },
    Spec {
        lang: Lang::Toml,
        name: "toml",
        feature: "toml",
        patterns: &["*.toml"],
        names: &[],
        not: &[],
        grammar: grammar!("toml", tree_sitter_toml_ng::LANGUAGE),
        rules: TOML,
        import_key: whole,
        order_free: &["inline_table"],
        header: toml_header,
        strict: None,
    },
    Spec {
        lang: Lang::Java,
        name: "java",
        feature: "java",
        patterns: &["*.java"],
        names: &[],
        not: &[],
        grammar: grammar!("java", tree_sitter_java::LANGUAGE),
        rules: JAVA,
        import_key: whole,
        order_free: &["enum_body"],
        header: no_header,
        strict: Some(Strict {
            free: &["class", "interface", "enum", "record", "annotation", "method", "constructor", "import"],
            slot: java_slot,
            list_end: &["enum_body_declarations"],
            misread: |_| false,
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Kotlin,
        name: "kotlin",
        feature: "kotlin",
        patterns: &["*.kt", "*.kts"],
        names: &[],
        not: &[],
        grammar: grammar!("kotlin", tree_sitter_kotlin_ng::LANGUAGE),
        rules: KOTLIN,
        import_key: whole,
        order_free: &["enum_class_body"],
        header: |body, child| body.kind() == "enum_class_body" && child.kind() == "enum_entry",
        strict: Some(Strict {
            free: &["class", "interface", "enum", "object", "companion", "fun", "constructor", "typealias", "import"],
            slot: kotlin_slot,
            list_end: &[],
            misread: not_kotlin,
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Swift,
        name: "swift",
        feature: "swift",
        patterns: &["*.swift"],
        names: &[],
        not: &[],
        grammar: grammar!("swift", tree_sitter_swift::LANGUAGE),
        rules: SWIFT,
        import_key: whole,
        order_free: &[],
        header: no_header,
        strict: Some(Strict {
            free: &[
                "class",
                "struct",
                "enum",
                "actor",
                "extension",
                "protocol",
                "func",
                "static",
                "init",
                "deinit",
                "subscript",
                "typealias",
                "associatedtype",
                "import",
            ],
            slot: swift_slot,
            list_end: &[],
            misread: |_| false,
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::C,
        name: "c",
        feature: "c",
        // a header can be C or C++: `lib.rs` picks the grammar that reads all three versions
        patterns: &["*.c", "*.h"],
        names: &[],
        not: &[],
        grammar: grammar!("c", tree_sitter_c::LANGUAGE),
        rules: C,
        import_key: whole,
        order_free: &["enumerator_list"],
        header: directive_header,
        // what a C or C++ declaration means can depend on what stands before it: nothing here is free
        strict: Some(Strict { free: &[], slot: c_slot, list_end: &[], misread: not_c, macros: true, ..STRICT }),
    },
    Spec {
        lang: Lang::Cpp,
        name: "cpp",
        feature: "cpp",
        patterns: &["*.cc", "*.cpp", "*.cxx", "*.hpp", "*.hh", "*.hxx", "*.h"],
        names: &[],
        not: &[],
        grammar: grammar!("cpp", tree_sitter_cpp::LANGUAGE),
        rules: CPP,
        import_key: whole,
        order_free: &["enumerator_list"],
        header: directive_header,
        strict: Some(Strict { free: &[], slot: c_slot, list_end: &[], misread: |_| false, macros: true, ..STRICT }),
    },
    Spec {
        lang: Lang::CSharp,
        name: "csharp",
        feature: "csharp",
        patterns: &["*.cs"],
        names: &[],
        not: &[],
        grammar: grammar!("csharp", tree_sitter_c_sharp::LANGUAGE),
        rules: CSHARP,
        import_key: whole,
        order_free: &["enum_member_declaration_list"],
        header: directive_header,
        strict: Some(Strict {
            free: &[
                "class",
                "interface",
                "struct",
                "record",
                "enum",
                "delegate",
                "method",
                "constructor",
                "destructor",
                "operator",
                "conversion",
                "indexer",
                "import",
            ],
            slot: csharp_slot,
            list_end: &[],
            misread: |_| false,
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Php,
        name: "php",
        feature: "php",
        patterns: &["*.php"],
        names: &[],
        not: &[],
        grammar: grammar!("php", tree_sitter_php::LANGUAGE_PHP),
        rules: PHP,
        import_key: |n, src| {
            // `use A\{B, C}`: known by the prefix, so that both sides changing the group merge it
            let t = text(n, src);
            t.split_once('{').map(|(head, _)| squash(head))
        },
        order_free: &["namespace_use_group"],
        header: no_header,
        strict: Some(Strict {
            // not classes: PHP declares a class with a parent when it gets there
            free: &["function", "method", "import"],
            slot: php_slot,
            list_end: &[],
            misread: |_| false,
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Scala,
        name: "scala",
        feature: "scala",
        patterns: &["*.scala", "*.sbt"],
        names: &[],
        not: &[],
        grammar: grammar!("scala", tree_sitter_scala::LANGUAGE),
        rules: SCALA,
        // `import a.{B, C}`: known by the prefix, so that both sides changing the names merge them
        import_key: before_brace,
        order_free: &["namespace_selectors"],
        // `trait A { self: B =>`
        header: |_, child| child.kind() == "self_type",
        strict: Some(Strict {
            // not values: they are computed in their order; nor imports: one can start from a name another one brings
            free: &["class", "trait", "object", "enum", "def", "type"],
            slot: scala_slot,
            apart: |x, y| {
                // a `lazy val` is computed when it is first read, wherever it stands
                let lazy =
                    |a: &Added| a.text.split('=').next().is_some_and(|h| h.split_whitespace().any(|w| w == "lazy"));
                let runs = |a: &Added| statement(a, "val given") && (a.anon || !lazy(a));
                imports_apart(x, y) && !(runs(x) && runs(y))
            },
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Dart,
        name: "dart",
        feature: "dart",
        patterns: &["*.dart"],
        names: &[],
        not: &[],
        grammar: grammar!("dart", tree_sitter_dart::LANGUAGE),
        rules: DART,
        import_key: dart_import,
        order_free: &["enum_body"],
        header: |body, child| body.kind() == "enum_body" && child.kind() == "enum_entry",
        strict: Some(Strict {
            free: &[
                "class",
                "mixin",
                "extension",
                "enum",
                "typedef",
                "function",
                "getter",
                "setter",
                "method",
                "constructor",
                "operator",
                "import",
            ],
            slot: dart_slot,
            list_end: &["member_declaration"],
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Elixir,
        name: "elixir",
        feature: "elixir",
        patterns: &["*.ex", "*.exs"],
        names: &[],
        not: &[],
        grammar: grammar!("elixir", tree_sitter_elixir::LANGUAGE),
        rules: ELIXIR,
        import_key: before_brace,
        order_free: &[],
        header: no_header,
        strict: Some(Strict {
            // not macros, attributes and `use`: they work from where they stand on
            free: &["def", "test", "describe"],
            slot: elixir_slot,
            cluster: |n, src| match elixir_call(n, src) {
                Role::Entity(k) if k.starts_with("def ") || k.starts_with("defmacro ") => Some(k),
                _ => None,
            },
            apart: |x, y| {
                let fixed = |a: &Added| a.anon || a.key.starts_with('@') || a.key.starts_with("use ");
                imports_apart(x, y) && !(fixed(x) || fixed(y))
            },
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Zig,
        name: "zig",
        feature: "zig",
        patterns: &["*.zig"],
        names: &[],
        not: &[],
        grammar: grammar!("zig", tree_sitter_zig::LANGUAGE),
        rules: ZIG,
        import_key: whole,
        order_free: &["error_set_declaration"],
        header: |body, child| {
            // the type of `struct(u8) {` and `enum(u8) {`
            body.kind().ends_with("_declaration") && before(body, child, &["{"])
        },
        strict: Some(Strict {
            free: &["const", "var", "fn", "test"],
            slot: zig_slot,
            apart: |x, y| {
                // no declaration may stand between fields; in a packed or extern struct their order is the layout
                let field = |a: &Added| a.key.starts_with("field ");
                let value = |a: &Added| a.text.split_once('=').map(|(_, v)| squash(v.trim_end_matches(',')));
                field(x) == field(y)
                    && !(field(x) && (x.key.ends_with(LAID_OUT) || y.key.ends_with(LAID_OUT)))
                    && !(field(x) && !x.text.contains(':') && value(x).is_some() && value(x) == value(y))
            },
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Bash,
        name: "bash",
        feature: "bash",
        patterns: &["*.sh", "*.bash"],
        names: &[],
        not: &[],
        grammar: grammar!("bash", tree_sitter_bash::LANGUAGE),
        rules: BASH,
        import_key: whole,
        order_free: &[],
        header: no_header,
        strict: Some(Strict {
            free: &["function"],
            // a command and a function at one place: whether the command may run it is not known
            apart: |x, y| !x.anon && !y.anon && !names(x, y) && !names(y, x),
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::Markdown,
        name: "markdown",
        feature: "markdown",
        patterns: &["*.md", "*.markdown"],
        names: &[],
        not: &[],
        grammar: grammar!("markdown", tree_sitter_md::LANGUAGE),
        // cut by `markdown.rs`
        rules: Rules { trivia: &[], decls: &[] },
        import_key: whole,
        order_free: &[],
        header: no_header,
        // two sections added at one place: which one is read first is for a person to say
        strict: Some(Strict { apart: |_, _| false, ..STRICT }),
    },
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
    Spec {
        lang: Lang::Haskell,
        name: "haskell",
        feature: "haskell",
        patterns: &["*.hs"],
        names: &[],
        not: &[],
        grammar: grammar!("haskell", tree_sitter_haskell::LANGUAGE),
        rules: HASKELL,
        import_key: |n, src| {
            // without the list of names, so that both sides changing it meet there
            let end = n.child_by_field_name("names")?.start_byte();
            Some(squash(&between_words(src, n.start_byte(), end)).trim_end_matches(" hiding").to_string())
        },
        order_free: &[],
        header: |body, child| before(body, child, &["where"]),
        strict: Some(Strict {
            free: &[
                "function", "data", "newtype", "type", "class", "instance", "pattern", "deriving", "import", "infix",
            ],
            slot: |key, _, _| type_slot(key, &["data", "newtype", "type", "class"]),
            flat: &["imports", "declarations", "class_declarations", "instance_declarations"],
            cluster: haskell_function,
            // a splice (Template Haskell) sees only what stands above it
            apart: |x, y| !x.anon && !y.anon,
            ..STRICT
        }),
    },
    Spec {
        lang: Lang::R,
        name: "r",
        feature: "r",
        patterns: &["*.R", "*.r"],
        names: &[],
        not: &[],
        grammar: grammar!("r", tree_sitter_r::LANGUAGE),
        rules: R,
        import_key: whole,
        order_free: &[],
        header: no_header,
        strict: Some(Strict {
            free: &["function"],
            slot: |key, _, _| {
                let (word, name) = key.split_once(' ')?;
                matches!(word, "function" | "var").then(|| (format!("name {name}"), false))
            },
            // values are computed in their order, and a function replaces another one of its name
            apart: |x, y| {
                let value = |a: &Added| a.anon || a.key.starts_with("var ");
                !(value(x) && value(y)) && !names(x, y) && !names(y, x)
            },
            ..STRICT
        }),
    },
];

/// Every file pattern of every language, compiled in or not, each once (`*.h` is C's and C++'s).
pub const PATTERNS: &[&str] = &PATTERN_LIST;

const fn eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The patterns of `SPECS` in order, without repeats; the second value says how many of the array are used.
const fn collect() -> ([&'static str; 96], usize) {
    let (mut out, mut n, mut i) = ([""; 96], 0, 0);
    while i < SPECS.len() {
        let of = SPECS[i].patterns;
        let mut j = 0;
        while j < of.len() {
            let mut k = 0;
            while k < n && !eq(out[k], of[j]) {
                k += 1;
            }
            if k == n {
                out[n] = of[j];
                n += 1;
            }
            j += 1;
        }
        i += 1;
    }
    (out, n)
}

const PATTERN_LIST: [&str; collect().1] = {
    let (from, mut out, mut i) = (collect().0, [""; collect().1], 0);
    while i < out.len() {
        out[i] = from[i];
        i += 1;
    }
    out
};

static TABLE: [Spec; SPECS.len()] = SPECS;

impl Lang {
    fn spec(self) -> &'static Spec {
        TABLE.iter().find(|s| s.lang == self).expect("every language is in the table")
    }

    /// The languages of this build a path can be, by its name. More than one only for `.h` (C, then C++).
    pub fn candidates(path: &str) -> Vec<Lang> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let matches = |s: &Spec| {
            s.names.contains(&name)
                || !s.not.contains(&name)
                    && ext.as_deref().is_some_and(|e| s.patterns.iter().any(|p| p.strip_prefix("*.") == Some(e)))
        };
        TABLE.iter().filter(|s| matches(s) && (s.grammar)().is_some()).map(|s| s.lang).collect()
    }

    /// The language of a path, by extension; `None`: not a language this build knows. For a `.h` file the first of
    /// [`Lang::candidates`]; [`crate::merge`] looks at the three versions to choose.
    pub fn of(path: &str) -> Option<Lang> {
        Lang::candidates(path).first().copied()
    }

    /// The language [`crate::merge`] reads the three versions of a file as: of a path that can be several (`.h`), the
    /// one whose grammar reads all three. An error says why there is none; the merge is git's then.
    pub fn of_versions(path: &str, base: &str, ours: &str, theirs: &str) -> Result<Lang, String> {
        match Lang::candidates(path)[..] {
            [] => Err("no grammar for this file".into()),
            [one] => Ok(one),
            ref several => crate::strict::choose(several, [base, ours, theirs]),
        }
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    /// The cargo feature that compiles the grammar in.
    pub fn feature(self) -> &'static str {
        self.spec().feature
    }

    /// The grammar, when compiled in (each language is a cargo feature).
    pub fn grammar(self) -> Option<Language> {
        (self.spec().grammar)()
    }

    /// Languages compiled into this build.
    pub fn all() -> Vec<Lang> {
        Lang::known().into_iter().filter(|l| l.grammar().is_some()).collect()
    }

    /// Every language there is a description of, compiled in or not.
    pub fn known() -> Vec<Lang> {
        TABLE.iter().map(|s| s.lang).collect()
    }

    /// File patterns for `.gitattributes`.
    pub fn patterns(self) -> &'static [&'static str] {
        self.spec().patterns
    }

    /// What identifies an import: the module it imports from where the statement names one (so both sides
    /// changing the names imported from one module merge that statement, not keep two), else its text.
    pub fn import_key(self, n: Node, src: &[u8]) -> String {
        (self.spec().import_key)(n, src).unwrap_or_else(|| squash(text(n, src)))
    }

    /// Lists whose elements do not depend on their order: when both sides insert elements at one spot of such a
    /// list, both insertions are kept. Not statements, arrays or arguments, where order means something.
    pub fn order_free(self, kind: &str) -> bool {
        self.spec().order_free.contains(&kind)
    }

    pub fn role<'t>(self, n: Node<'t>, src: &[u8]) -> Role<'t> {
        self.spec().rules.role(n, src)
    }

    /// A child of a container's body that is part of its header, not a member: a TOML table's own key, the
    /// condition of an `#if`, the entries of a Kotlin enum.
    pub fn header_part(self, body: Node, child: Node) -> bool {
        (self.spec().header)(body, child)
    }

    pub(crate) fn strict(self) -> Option<&'static Strict> {
        self.spec().strict.as_ref()
    }

    /// Whether structural merges of this language are refused on any syntax error or ambiguity in the inputs.
    pub fn is_strict(self) -> bool {
        self.strict().is_some()
    }
}

pub(crate) fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    std::str::from_utf8(&src[n.byte_range()]).unwrap_or("")
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn field<'a>(n: Node, f: &str, src: &'a [u8]) -> Option<&'a str> {
    n.child_by_field_name(f).map(|c| text(c, src))
}

/// The named children, in order.
fn kids<'t>(n: Node<'t>) -> impl Iterator<Item = Node<'t>> {
    (0..n.named_child_count()).filter_map(move |i| n.named_child(i))
}

fn kid<'t>(n: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    kids(n).find(|c| kinds.contains(&c.kind()))
}

/// Any children, tokens too.
fn all_kids<'t>(n: Node<'t>) -> impl Iterator<Item = Node<'t>> {
    (0..n.child_count()).filter_map(move |i| n.child(i))
}

/// `prefix name`, or Anon when the node has no such field.
fn named<'t>(n: Node<'t>, f: &str, prefix: &str, src: &[u8]) -> Role<'t> {
    match field(n, f, src) {
        Some(name) => Role::Entity(format!("{prefix} {name}")),
        None => Role::Anon,
    }
}

fn container<'t>(key: String, body: Option<Node<'t>>) -> Role<'t> {
    match body {
        Some(b) if b.named_child_count() > 0 => Role::Container(key, b),
        _ => Role::Entity(key),
    }
}

/// [`container`], also of an empty body.
fn open<'t>(key: String, body: Option<Node<'t>>) -> Role<'t> {
    match body {
        Some(b) => Role::Container(key, b),
        None => Role::Entity(key),
    }
}

/// `r` with its key changed.
fn rekey<'t>(r: Role<'t>, f: impl FnOnce(String) -> String) -> Role<'t> {
    match r {
        Role::Entity(k) => Role::Entity(f(k)),
        Role::Container(k, b) => Role::Container(f(k), b),
        r => r,
    }
}

// ---------- JavaScript, TypeScript, TSX ----------

const JS: Rules = Rules {
    trivia: &["comment", "decorator", "hash_bang_line"],
    decls: &[
        (&["import_statement"], Is::Import),
        (
            &["function_declaration", "generator_function_declaration", "function_signature"],
            Is::Named("function", "name"),
        ),
        (&["class_declaration", "abstract_class_declaration", "class"], Is::Scope("class", "name", "body")),
        (&["interface_declaration"], Is::Scope("interface", "name", "body")),
        (&["internal_module", "module"], Is::Scope("namespace", "name", "body")),
        (&["type_alias_declaration"], Is::Named("type", "name")),
        (&["enum_declaration"], Is::Named("enum", "name")),
        (&["expression_statement", "ambient_declaration", "export_statement"], Is::By(js_wrapped)),
        (&["lexical_declaration", "variable_declaration"], Is::By(js_var)),
        (
            &[
                "method_definition",
                "method_signature",
                "abstract_method_signature",
                "public_field_definition",
                "field_definition",
                "property_signature",
            ],
            Is::By(js_member),
        ),
    ],
};

fn js_module(n: Node, src: &[u8]) -> Option<String> {
    let t = text(n, src);
    field(n, "source", src).map(|s| {
        let kind = if t.starts_with("import type") || t.starts_with("export type") { "type " } else { "" };
        format!("{kind}from {s}")
    })
}

/// A declaration inside another node: `declare ...`, `export ...`, a `namespace` read as an expression.
fn js_wrapped<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "ambient_declaration" => match n.named_child(0) {
            Some(c) => rekey(JS.role(c, src), |k| format!("declare {k}")),
            None => Role::Anon,
        },
        "export_statement" => match n.child_by_field_name("declaration") {
            Some(d) => rekey(JS.role(d, src), |k| format!("export {k}")),
            // `export { a } from "./a"`, `export default x`: re-exports are like imports
            None if n.child_by_field_name("source").is_some() => Role::Import,
            None => Role::Anon,
        },
        _ => match n.named_child(0) {
            Some(c) if c.kind() == "internal_module" => JS.role(c, src),
            _ => Role::Anon,
        },
    }
}

fn js_var<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    // keyed by the first name: adding one to `var a, b` changes the declaration, it is no new one
    let first = kids(n).filter(|c| c.kind() == "variable_declarator").find_map(|c| field(c, "name", src));
    first.map_or(Role::Anon, |name| Role::Entity(format!("var {name}")))
}

/// Class and interface members.
fn js_member<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    if n.kind().contains("method") {
        let kind = all_kids(n)
            .filter(|c| matches!(c.kind(), "get" | "set" | "static"))
            .map(|c| c.kind())
            .collect::<Vec<_>>()
            .join(" ");
        return named(n, "name", &format!("method{}{kind}", if kind.is_empty() { "" } else { " " }), src);
    }
    match field(n, "name", src).or_else(|| field(n, "property", src)) {
        Some(name) => Role::Entity(format!("field {name}")),
        None => Role::Anon,
    }
}

// ---------- Python ----------

const PYTHON: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["import_statement", "import_from_statement", "future_import_statement"], Is::Import),
        (&["function_definition"], Is::Named("def", "name")),
        (&["class_definition"], Is::Scope("class", "name", "body")),
        (&["decorated_definition", "expression_statement"], Is::By(python_other)),
    ],
};

fn python_other<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    if n.kind() == "decorated_definition" {
        return n.child_by_field_name("definition").map_or(Role::Anon, |d| PYTHON.role(d, src));
    }
    match n.named_child(0) {
        Some(a) if a.kind() == "assignment" => match a.child_by_field_name("left") {
            Some(l) if matches!(l.kind(), "identifier" | "attribute") => Role::Entity(format!("var {}", text(l, src))),
            _ => Role::Anon,
        },
        _ => Role::Anon,
    }
}

// ---------- Rust ----------

const RUST: Rules = Rules {
    trivia: &["line_comment", "block_comment", "attribute_item"],
    decls: &[
        (&["use_declaration", "extern_crate_declaration"], Is::Import),
        (&["function_item", "function_signature_item"], Is::Named("fn", "name")),
        (&["struct_item"], Is::Named("struct", "name")),
        (&["enum_item"], Is::Named("enum", "name")),
        (&["union_item"], Is::Named("union", "name")),
        (&["type_item", "associated_type"], Is::Named("type", "name")),
        (&["const_item"], Is::Named("const", "name")),
        (&["static_item"], Is::Named("static", "name")),
        (&["macro_definition"], Is::Named("macro", "name")),
        (&["trait_item"], Is::Scope("trait", "name", "body")),
        (&["mod_item"], Is::Scope("mod", "name", "body")),
        (&["impl_item"], Is::By(rust_impl)),
    ],
};

fn rust_impl<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let part = |f: &str| field(n, f, src).map(squash).unwrap_or_default();
    container(format!("impl {} for {}", part("trait"), part("type")), n.child_by_field_name("body"))
}

// ---------- Go ----------

const GO: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["package_clause"], Is::By(|_, _| Role::Entity("package".into()))),
        (&["import_declaration"], Is::By(go_import)),
        (&["import_spec"], Is::Import),
        (&["function_declaration"], Is::Named("func", "name")),
        (&["method_declaration"], Is::By(go_method)),
        (&["type_declaration", "const_declaration", "var_declaration"], Is::By(go_group)),
    ],
};

fn go_import<'t>(n: Node<'t>, _: &[u8]) -> Role<'t> {
    match n.named_child(0) {
        // `import ( ... )`: one container for the block, specs merged as a union
        Some(l) if l.kind() == "import_spec_list" => container("import ( )".into(), Some(l)),
        _ => Role::Import,
    }
}

fn go_method<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let recv = n
        .child_by_field_name("receiver")
        .and_then(|r| r.named_child(0))
        .and_then(|p| p.child_by_field_name("type"))
        .map(|t| text(t, src).trim_start_matches('*').to_string())
        .unwrap_or_default();
    match field(n, "name", src) {
        Some(name) => Role::Entity(format!("func ({recv}).{name}")),
        None => Role::Anon,
    }
}

fn go_group<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    // keyed by the first name, as in JavaScript: a constant added to a `const ( ... )` block changes it
    let first = kids(n).find_map(|s| s.child_by_field_name("name").map(|x| text(x, src)));
    first.map_or(Role::Anon, |name| Role::Entity(format!("{} {name}", n.kind())))
}

// ---------- Lua ----------

const LUA: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        // `function name()`, `local function name()`, `function M.name()`, `function M:name()`
        (&["function_declaration"], Is::Named("function", "name")),
        (&["variable_declaration", "assignment_statement"], Is::By(lua_var)),
    ],
};

fn lua_var<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    if lua_require(n, src) {
        return Role::Import;
    }
    if n.kind() == "assignment_statement" {
        return lua_assignment(n, src, "");
    }
    match n.named_child(0) {
        Some(a) if a.kind() == "assignment_statement" => lua_assignment(a, src, "local"),
        _ => Role::Anon,
    }
}

/// `require(...)` / `require "x"` as the value of a Lua local or assignment.
fn lua_require(n: Node, src: &[u8]) -> bool {
    let t = text(n, src);
    let v = t.split_once('=').map(|(_, v)| v.trim()).unwrap_or("");
    v.starts_with("require(") || v.starts_with("require ") || v.starts_with("require\"") || v.starts_with("require'")
}

/// `M.name = function ... end` is the function `M.name`; other assignments are keyed by their targets.
fn lua_assignment<'t>(a: Node<'t>, src: &[u8], local: &str) -> Role<'t> {
    let Some(vars) = a.named_child(0).filter(|v| v.kind() == "variable_list") else { return Role::Anon };
    let names = text(vars, src).split_whitespace().collect::<Vec<_>>().join("");
    let is_fn = a.named_child(1).and_then(|e| e.named_child(0)).is_some_and(|v| v.kind() == "function_definition");
    if is_fn { Role::Entity(format!("function {names}")) } else { Role::Entity(format!("{local}var {names}")) }
}

// ---------- Ruby ----------

const RUBY: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["call"], Is::By(ruby_call)),
        (&["method"], Is::Named("def", "name")),
        (&["singleton_method"], Is::By(ruby_singleton_method)),
        (&["class", "module", "singleton_class"], Is::By(ruby_class)),
    ],
};

fn ruby_call<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let require = matches!(field(n, "method", src), Some("require" | "require_relative"));
    if require && n.child_by_field_name("receiver").is_none() { Role::Import } else { Role::Anon }
}

fn ruby_singleton_method<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match (field(n, "object", src), field(n, "name", src)) {
        (Some(o), Some(m)) => Role::Entity(format!("def {o}.{m}")),
        _ => Role::Anon,
    }
}

fn ruby_class<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let name = field(n, "name", src).or_else(|| field(n, "value", src)).unwrap_or("");
    let body = n.child_by_field_name("body").or_else(|| kid(n, &["body_statement"]));
    container(format!("{} {name}", n.kind()), body)
}

// ---------- JSON ----------

/// The document's object and every object value are merged key by key.
const JSON: Rules = Rules {
    trivia: &["comment"],
    decls: &[(&["object"], Is::By(|n, _| container("{}".into(), Some(n)))), (&["pair"], Is::By(json_pair))],
};

fn json_pair<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let key = field(n, "key", src).unwrap_or("").to_string();
    match n.child_by_field_name("value") {
        Some(v) if v.kind() == "object" => container(key, Some(v)),
        _ => Role::Entity(key),
    }
}

// ---------- TOML ----------

/// Tables (`[x]`, `[[x]]`, repeated ones in order) are merged key by key, and their keys.
const TOML: Rules = Rules {
    trivia: &["comment"],
    decls: &[(&["table", "table_array_element"], Is::By(toml_table)), (&["pair"], Is::By(toml_pair))],
};

fn toml_table<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let name = n.named_child(0).map(|k| text(k, src)).unwrap_or("");
    let key = if n.kind() == "table" { format!("[{name}]") } else { format!("[[{name}]]") };
    if kid(n, &["pair"]).is_some() { Role::Container(key, n) } else { Role::Entity(key) }
}

fn toml_pair<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    n.named_child(0).map_or(Role::Anon, |k| Role::Entity(text(k, src).to_string()))
}

/// A table's own key is not a member.
fn toml_header(body: Node, child: Node) -> bool {
    matches!(body.kind(), "table" | "table_array_element")
        && matches!(child.kind(), "bare_key" | "dotted_key" | "quoted_key")
        && child.start_byte() == body.named_child(0).map_or(0, |c| c.start_byte())
}

// ---------- shared by the languages with overloads ----------

/// `s` with only the blanks that keep two words apart: how a type is written does not change what it is.
pub(crate) fn tight(s: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    for c in s.chars() {
        if c.is_whitespace() {
            gap = true;
            continue;
        }
        if gap && word(c) && out.chars().next_back().is_some_and(word) {
            out.push(' ');
        }
        gap = false;
        out.push(c);
    }
    out
}

/// The text from `from` to `to`, tightened.
fn between(src: &[u8], from: usize, to: usize) -> String {
    tight(std::str::from_utf8(&src[from.min(to)..to]).unwrap_or(""))
}

/// `<T extends A>` when a type parameter has a bound (two overloads can differ in nothing else), else nothing.
fn bounds(params: Option<Node>, bound: &str, src: &[u8]) -> String {
    params.map(|p| tight(text(p, src))).filter(|t| t.contains(bound)).map(|t| format!("{t} ")).unwrap_or_default()
}

/// `type NAME` for a key `class NAME`, `record NAME`, ...: the types of one scope share their names.
fn type_slot(key: &str, words: &[&str]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    words.contains(&word).then(|| (format!("type {name}"), false))
}

/// The last name of a dotted or backslashed path.
fn last_name(path: &str) -> &str {
    path.rsplit(['.', '\\']).next().unwrap_or(path).trim()
}

// ---------- Java ----------

const JAVA: Rules = Rules {
    trivia: &["line_comment", "block_comment"],
    decls: &[
        (&["import_declaration"], Is::Import),
        (&["package_declaration"], Is::By(|_, _| Role::Entity("package".into()))),
        (&["module_declaration"], Is::Named("module", "name")),
        (&["class_declaration"], Is::Open("class", "name", "body")),
        (&["interface_declaration"], Is::Open("interface", "name", "body")),
        (&["record_declaration"], Is::Open("record", "name", "body")),
        (&["annotation_type_declaration"], Is::Open("annotation", "name", "body")),
        (&["enum_declaration"], Is::By(java_enum)),
        (&["method_declaration", "constructor_declaration"], Is::By(java_method)),
        (&["compact_constructor_declaration"], Is::Named("constructor", "name")),
        (&["annotation_type_element_declaration"], Is::Named("method", "name")),
        (&["field_declaration", "constant_declaration"], Is::By(java_field)),
    ],
};

/// The members after an enum's constants are its declarations; the constants are part of its start.
fn java_enum<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let members = n.child_by_field_name("body").and_then(|b| kid(b, &["enum_body_declarations"]));
    open(format!("enum {}", field(n, "name", src).unwrap_or("")), members)
}

/// `method f(int,List<String>)`: overloads differ in the types of their parameters.
fn java_method<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(name) = field(n, "name", src) else { return Role::Anon };
    let one = |p: Node| -> Option<String> {
        match p.kind() {
            "formal_parameter" => {
                let dims = field(p, "dimensions", src).unwrap_or("");
                Some(tight(&format!("{}{dims}", field(p, "type", src)?)))
            }
            "spread_parameter" => {
                let ty = kids(p).find(|c| !matches!(c.kind(), "modifiers" | "variable_declarator"))?;
                Some(format!("{}...", tight(text(ty, src))))
            }
            _ => None,
        }
    };
    let params = n.child_by_field_name("parameters");
    let types: Vec<String> = params.map(|l| kids(l).filter_map(one).collect()).unwrap_or_default();
    let word = if n.kind() == "constructor_declaration" { "constructor" } else { "method" };
    let generic = bounds(n.child_by_field_name("type_parameters"), " extends ", src);
    Role::Entity(format!("{word} {generic}{name}({})", types.join(",")))
}

fn java_field<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let first = kid(n, &["variable_declarator"]).and_then(|d| field(d, "name", src));
    first.map_or(Role::Anon, |name| Role::Entity(format!("field {name}")))
}

fn java_slot(key: &str, n: Node, src: &[u8]) -> Option<(String, bool)> {
    if n.kind() == "import_declaration" {
        // a class imported by name; static imports of methods share names as overloads do
        let t = squash(text(n, src));
        let path = t.trim_end_matches(';').trim().strip_prefix("import ")?;
        return (!path.starts_with("static ") && !path.ends_with('*'))
            .then(|| (format!("type {}", last_name(path)), false));
    }
    type_slot(key, &["class", "interface", "enum", "record", "annotation"])
}

// ---------- Kotlin ----------

const KOTLIN: Rules = Rules {
    trivia: &["line_comment", "block_comment"],
    decls: &[
        (&["import"], Is::Import),
        (&["package_header"], Is::By(|_, _| Role::Entity("package".into()))),
        (&["file_annotation"], Is::By(|n, src| Role::Entity(squash(text(n, src))))),
        (&["class_declaration"], Is::By(kotlin_class)),
        (&["object_declaration"], Is::By(kotlin_object)),
        (&["companion_object"], Is::By(kotlin_object)),
        (&["function_declaration", "secondary_constructor"], Is::By(kotlin_fun)),
        (&["property_declaration"], Is::By(kotlin_property)),
        (&["type_alias"], Is::By(kotlin_alias)),
        (&["annotated_expression"], Is::By(|n, _| if kotlin_annotation(n) { Role::Trivia } else { Role::Anon })),
    ],
};

/// The grammar reads `@OptIn(A::class)` in front of a declaration as an expression of its own, `(A::class)`
/// annotated with `@OptIn`: it is an annotation when a declaration follows.
fn kotlin_annotation(n: Node) -> bool {
    let mut last = n;
    while last.kind() == "annotated_expression" {
        match kids(last).last() {
            Some(x) => last = x,
            None => return false,
        }
    }
    let next = n.next_named_sibling().map(|x| x.kind());
    last.kind() == "parenthesized_expression"
        && next.is_some_and(|k| {
            k == "annotated_expression"
                || k.ends_with("_declaration")
                || matches!(k, "type_alias" | "secondary_constructor" | "companion_object")
        })
}

/// Any other statement of a file that starts with an annotation is a declaration the grammar did not see.
fn not_kotlin(root: Node) -> bool {
    let annotated = |n: Node| {
        let mut first = n;
        while let Some(x) = first.child(0).filter(|_| first.kind() != "annotation") {
            first = x;
        }
        first.kind() == "annotation"
    };
    let known = |k: &str| k.ends_with("_declaration") || matches!(k, "type_alias" | "file_annotation");
    kids(root)
        .any(|n| !known(n.kind()) && annotated(n) && !(n.kind() == "annotated_expression" && kotlin_annotation(n)))
}

fn kotlin_class<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let body = kid(n, &["class_body", "enum_class_body"]);
    let interface = all_kids(n).any(|c| c.kind() == "interface");
    let is_enum = body.is_some_and(|b| b.kind() == "enum_class_body")
        || kid(n, &["modifiers"]).is_some_and(|m| text(m, src).split_whitespace().any(|w| w == "enum"));
    let word = match (interface, is_enum) {
        (true, _) => "interface",
        (_, true) => "enum",
        _ => "class",
    };
    open(format!("{word} {}", field(n, "name", src).unwrap_or("")), body)
}

fn kotlin_object<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let body = kid(n, &["class_body"]);
    if n.kind() == "companion_object" {
        // a class has one, whatever its name
        return open("companion object".into(), body);
    }
    open(format!("object {}", field(n, "name", src).unwrap_or("")), body)
}

/// The type a function or property extends: what stands between `fun` (or `val`, or the type parameters) and the
/// name.
fn kotlin_receiver(n: Node, name: Node, src: &[u8]) -> String {
    let before = all_kids(n).filter(|c| c.start_byte() < name.start_byte());
    let types = before.filter(|c| c.is_named() && !c.kind().contains("modifier") && c.kind() != "type_parameters");
    let types: Vec<Node> = types.filter(|c| !c.kind().contains("comment")).collect();
    types.last().map(|t| format!("{}.", tight(text(*t, src)))).unwrap_or_default()
}

/// `fun List<T>.f(Int,String)`: extension functions of different types are different functions.
fn kotlin_fun<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let mut types: Vec<String> = vec![];
    let mut vararg = "";
    for p in kid(n, &["function_value_parameters"]).into_iter().flat_map(kids) {
        match p.kind() {
            "parameter_modifiers" if text(p, src).split_whitespace().any(|w| w == "vararg") => vararg = "vararg ",
            "parameter" => {
                let ty = kids(p).filter(|c| !c.kind().contains("comment")).last();
                types.push(format!("{vararg}{}", ty.map(|t| tight(text(t, src))).unwrap_or_default()));
                vararg = "";
            }
            _ => {}
        }
    }
    let types = types.join(",");
    if n.kind() == "secondary_constructor" {
        return Role::Entity(format!("constructor({types})"));
    }
    let Some(name) = n.child_by_field_name("name") else { return Role::Anon };
    let generic = bounds(kid(n, &["type_parameters"]), ":", src);
    Role::Entity(format!("fun {generic}{}{}({types})", kotlin_receiver(n, name, src), text(name, src)))
}

fn kotlin_property<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match kid(n, &["variable_declaration", "multi_variable_declaration"]) {
        Some(v) if v.kind() == "variable_declaration" => match v.named_child(0) {
            Some(name) => Role::Entity(format!("property {}{}", kotlin_receiver(n, v, src), text(name, src))),
            None => Role::Anon,
        },
        Some(v) => Role::Entity(format!("property {}", tight(text(v, src)))),
        None => Role::Anon,
    }
}

fn kotlin_alias<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let name = n.child_by_field_name("type").or_else(|| kid(n, &["identifier"]));
    name.map_or(Role::Anon, |x| Role::Entity(format!("typealias {}", text(x, src))))
}

fn kotlin_slot(key: &str, n: Node, src: &[u8]) -> Option<(String, bool)> {
    if n.kind() == "import" {
        let t = squash(text(n, src));
        let path = t.strip_prefix("import ")?.trim_end_matches(';').trim();
        if path.ends_with('*') {
            return None;
        }
        // an alias is one name; without it, functions share names and classes (by custom capitalised) do not
        return match path.split_once(" as ") {
            Some((_, alias)) => Some((format!("type {}", alias.trim()), false)),
            None => {
                let name = last_name(path);
                Some((format!("type {name}"), !name.starts_with(char::is_uppercase)))
            }
        };
    }
    type_slot(key, &["class", "interface", "enum", "object", "typealias"])
}

// ---------- Swift ----------

/// `#if` ... `#endif` are single nodes between the declarations; `lib.rs` groups them (`directive`).
const SWIFT: Rules = Rules {
    trivia: &["comment", "multiline_comment"],
    decls: &[
        (&["import_declaration"], Is::Import),
        (&["class_declaration", "protocol_declaration"], Is::By(swift_type)),
        (
            &[
                "function_declaration",
                "protocol_function_declaration",
                "init_declaration",
                "deinit_declaration",
                "subscript_declaration",
            ],
            Is::By(swift_func),
        ),
        (&["property_declaration", "protocol_property_declaration"], Is::By(swift_property)),
        (&["typealias_declaration"], Is::Named("typealias", "name")),
        (&["associatedtype_declaration"], Is::Named("associatedtype", "name")),
        (&["enum_entry"], Is::Named("case", "name")),
        (
            &["operator_declaration", "precedence_group_declaration"],
            Is::By(|n, src| Role::Entity(squash(text(n, src)))),
        ),
    ],
};

fn swift_type<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let body = n.child_by_field_name("body");
    let word = match n.kind() {
        "protocol_declaration" => "protocol",
        _ => field(n, "declaration_kind", src).unwrap_or("class"),
    };
    let Some(name) = n.child_by_field_name("name") else { return Role::Anon };
    if word == "extension" {
        // extensions have no name of their own: what they extend, conform to and require tells them apart
        let head = between(src, name.start_byte(), body.map_or(n.end_byte(), |b| b.start_byte()));
        return open(format!("extension {head}"), body);
    }
    open(format!("{word} {}", text(name, src)), body)
}

/// `func f(_:Int,with:String)->Bool`: labels, types and the result type all make an overload.
fn swift_func<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let word = match n.kind() {
        "init_declaration" => "init",
        "deinit_declaration" => return Role::Entity("deinit".into()),
        "subscript_declaration" => "subscript",
        _ => "func",
    };
    let mut types = vec![];
    let mut rest = n.start_byte();
    for p in kids(n) {
        if p.kind() == "parameter" {
            let label = p.child_by_field_name("external_name").or_else(|| p.child_by_field_name("name"));
            let colon = all_kids(p).find(|c| c.kind() == ":").map_or(p.start_byte(), |c| c.end_byte());
            let label = label.map(|l| text(l, src)).unwrap_or("");
            types.push(format!("{label}:{}", between(src, colon, p.end_byte())));
            rest = p.end_byte();
        }
    }
    // `-> Result where ...`, from the arrow behind the parameters to the body
    let end = n.child_by_field_name("body").or_else(|| kid(n, &["computed_property"]));
    let end = end.map_or(n.end_byte(), |b| b.start_byte());
    let arrow = all_kids(n).find(|c| c.start_byte() >= rest && matches!(c.kind(), "->" | "type_constraints"));
    let result = arrow.map(|a| between(src, a.start_byte(), end)).unwrap_or_default();
    let modifiers = kid(n, &["modifiers"]).map(|m| text(m, src)).unwrap_or("");
    let is = |w: &str| modifiers.split_whitespace().any(|x| x == w);
    let shared = if is("static") || is("class") { "static " } else { "" };
    let generic = bounds(kid(n, &["type_parameters"]), ":", src);
    let name = if word == "func" { field(n, "name", src).unwrap_or("") } else { "" };
    let sep = if name.is_empty() && generic.is_empty() { "" } else { " " };
    Role::Entity(format!("{shared}{word}{sep}{generic}{name}({}){result}", types.join(",")))
}

fn swift_property<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(p) = n.child_by_field_name("name") else { return Role::Anon };
    let name = p.child_by_field_name("bound_identifier").unwrap_or(p);
    let modifiers = kid(n, &["modifiers"]).map(|m| text(m, src)).unwrap_or("");
    let shared = modifiers.split_whitespace().any(|x| x == "static" || x == "class");
    // `static var` is not of the free words: keep it apart from `static func`
    Role::Entity(format!("var {}{}", tight(text(name, src)), if shared { " (static)" } else { "" }))
}

fn swift_slot(key: &str, _: Node, _: &[u8]) -> Option<(String, bool)> {
    type_slot(key, &["class", "struct", "enum", "actor", "protocol", "typealias", "associatedtype"])
}

// ---------- C and C++ ----------

const C: Rules = Rules { trivia: &["comment"], decls: C_DECLS };

const C_DECLS: &[(&[&str], Is)] = &[
    (&["preproc_include"], Is::Import),
    (&["preproc_if", "preproc_ifdef", "preproc_elif", "preproc_elifdef", "preproc_else"], Is::By(conditional)),
    (&["preproc_def", "preproc_function_def"], Is::Named("#define", "name")),
    (&["preproc_call"], Is::By(directive)),
    (&["function_definition", "declaration", "field_declaration"], Is::By(c_declaration::<false>)),
    (&["type_definition"], Is::By(c_typedef)),
    (&["struct_specifier", "union_specifier", "enum_specifier"], Is::By(c_type)),
    (&["linkage_specification"], Is::By(cpp_linkage)),
];

const CPP: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["preproc_include", "using_declaration"], Is::Import),
        (&["preproc_if", "preproc_ifdef", "preproc_elif", "preproc_elifdef", "preproc_else"], Is::By(conditional)),
        (&["preproc_def", "preproc_function_def"], Is::Named("#define", "name")),
        (&["preproc_call"], Is::By(directive)),
        (&["function_definition", "declaration", "field_declaration"], Is::By(c_declaration::<true>)),
        (&["type_definition"], Is::By(c_typedef)),
        (&["class_specifier", "struct_specifier", "union_specifier", "enum_specifier"], Is::By(c_type)),
        (&["linkage_specification"], Is::By(cpp_linkage)),
        (&["namespace_definition"], Is::By(cpp_namespace)),
        (&["template_declaration"], Is::By(cpp_template)),
        (&["alias_declaration"], Is::Named("using", "name")),
        (&["concept_definition"], Is::Named("concept", "name")),
        (&["access_specifier"], Is::By(|n, src| Role::Entity(format!("{}:", tight(text(n, src)))))),
        (
            &["friend_declaration", "template_instantiation", "namespace_alias_definition"],
            Is::By(|n, src| Role::Entity(tight(text(n, src)))),
        ),
    ],
};

/// `#if`, `#ifdef`, `#elif`, `#else`, ...: a scope of its own, known by its whole directive. C# has the same nodes.
fn conditional<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    // `#  ifdef X` is `#ifdef X`
    let word = text(n, src).trim_start_matches('#').trim_start().split(|c: char| !c.is_alphabetic()).next();
    let word = format!("#{}", word.unwrap_or(""));
    let cond = n.child_by_field_name("condition").or_else(|| n.child_by_field_name("name"));
    let key = match cond {
        Some(c) => format!("{word} {}", tight(&text(c, src).replace("\\\n", " "))),
        None => word,
    };
    Role::Container(key, n)
}

/// The condition of an `#if` belongs to its directive line.
fn directive_header(body: Node, child: Node) -> bool {
    body.kind().starts_with("preproc_")
        && ["condition", "name"].iter().any(|f| body.child_by_field_name(f).is_some_and(|c| c.id() == child.id()))
}

/// `#undef X`, `#pragma ...`, `#error ...`.
fn directive<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let t = squash(text(n, src));
    // `# undef X` is `#undef X`
    Role::Entity(format!("#{}", t.trim_start_matches('#').trim_start()))
}

/// What a declarator declares: (is it a function, its name; with `SIG` also the types of its parameters).
fn declared(n: Node, src: &[u8], sig: bool) -> Option<(bool, String)> {
    let inner = || {
        n.child_by_field_name("declarator").and_then(|d| declared(d, src, sig)).or_else(|| {
            let fields =
                |c: &Node| !matches!(c.kind(), "type_qualifier" | "attribute_declaration" | "ms_call_modifier");
            kids(n).filter(fields).find_map(|c| declared(c, src, sig))
        })
    };
    match n.kind() {
        "identifier"
        | "field_identifier"
        | "type_identifier"
        | "primitive_type"
        | "destructor_name"
        | "operator_name"
        | "template_function"
        | "template_method"
        | "structured_binding_declarator" => Some((false, tight(text(n, src)))),
        "qualified_identifier" => {
            let mut last = n;
            while let Some(x) = last.child_by_field_name("name") {
                last = x;
                if x.kind() != "qualified_identifier" {
                    break;
                }
            }
            Some((last.kind() == "operator_cast", tight(text(n, src))))
        }
        // `operator bool() const`
        "operator_cast" => Some((true, tight(text(n, src)))),
        "function_declarator" => {
            let d = n.child_by_field_name("declarator")?;
            let (function, name) = declared(d, src, sig)?;
            // `int (*f(void))(int)`: a function that returns a pointer to one; `int (*f)(int)`: a pointer
            let pointer = d.kind() == "parenthesized_declarator"
                && kid(d, &["pointer_declarator", "reference_declarator", "pointer_type_declarator"]).is_some();
            if function || pointer {
                return Some((function, name));
            }
            Some((true, if sig { format!("{name}{}", cpp_signature(n, src)) } else { name }))
        }
        "init_declarator"
        | "pointer_declarator"
        | "array_declarator"
        | "parenthesized_declarator"
        | "reference_declarator"
        | "attributed_declarator"
        | "pointer_type_declarator" => inner(),
        _ => None,
    }
}

/// `(int,const A&) const`: the types of the parameters and what follows them that can tell two overloads apart.
fn cpp_signature(f: Node, src: &[u8]) -> String {
    fn name_of(d: Node) -> Option<Node> {
        match d.kind() {
            "identifier" => Some(d),
            "function_declarator" => d.child_by_field_name("declarator").and_then(name_of),
            _ => d.child_by_field_name("declarator").and_then(name_of).or_else(|| kids(d).find_map(name_of)),
        }
    }
    let Some(params) = f.child_by_field_name("parameters") else { return "()".into() };
    let mut types = vec![];
    for p in all_kids(params) {
        match p.kind() {
            "parameter_declaration" | "optional_parameter_declaration" | "variadic_parameter_declaration" => {
                let end = p.child_by_field_name("default_value").map_or(p.end_byte(), |d| d.start_byte());
                let name = p.child_by_field_name("declarator").and_then(name_of);
                let ty = match name {
                    Some(x) => format!(
                        "{} {}",
                        text_range(src, p.start_byte(), x.start_byte()),
                        text_range(src, x.end_byte(), end)
                    ),
                    None => text_range(src, p.start_byte(), end).to_string(),
                };
                types.push(tight(&ty).trim_end_matches('=').to_string());
            }
            "..." => types.push("...".into()),
            _ => {}
        }
    }
    let types = if types == ["void"] { String::new() } else { types.join(",") };
    let after = kids(f).filter(|c| {
        c.start_byte() >= params.end_byte()
            && matches!(c.kind(), "type_qualifier" | "ref_qualifier" | "requires_clause")
    });
    let after: String = after.map(|c| format!(" {}", tight(text(c, src)))).collect();
    format!("({types}){after}")
}

fn text_range(src: &[u8], from: usize, to: usize) -> &str {
    std::str::from_utf8(&src[from.min(to)..to]).unwrap_or("")
}

/// Functions, prototypes, variables and fields.
fn c_declaration<'t, const CPP: bool>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(d) = n.child_by_field_name("declarator") else {
        // `struct S { ... };` or an unnamed union inside a class
        return n.child_by_field_name("type").map_or(Role::Anon, |t| c_type(t, src));
    };
    match declared(d, src, CPP) {
        None => Role::Anon,
        Some((true, sig)) if n.kind() == "function_definition" => Role::Entity(format!("function {sig}")),
        Some((true, sig)) => Role::Entity(format!("prototype {sig}")),
        Some((false, name)) if n.kind() == "function_definition" => Role::Entity(format!("function {name}")),
        Some((false, name)) => {
            let external = kids(n).any(|c| c.kind() == "storage_class_specifier" && text(c, src) == "extern");
            let word = if external && d.kind() != "init_declarator" { "extern" } else { "var" };
            Role::Entity(format!("{word} {name}"))
        }
    }
}

/// `struct S { ... }`: a scope of its fields. An enum is one declaration, its enumerators a list.
fn c_type<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let word = n.kind().trim_end_matches("_specifier");
    if !matches!(word, "struct" | "union" | "enum" | "class") {
        return Role::Anon;
    }
    let body = n.child_by_field_name("body");
    let name = match (n.child_by_field_name("name"), body) {
        (Some(x), _) => tight(text(x, src)),
        // unnamed: known by its first member
        (None, Some(b)) => format!("{{{}}}", kids(b).next().map(|c| tight(text(c, src))).unwrap_or_default()),
        (None, None) => return Role::Anon,
    };
    match body {
        None => Role::Entity(format!("forward {word} {name}")),
        Some(_) if word == "enum" => Role::Entity(format!("enum {name}")),
        Some(b) => Role::Container(format!("{word} {name}"), b),
    }
}

fn c_typedef<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some((_, name)) = n.child_by_field_name("declarator").and_then(|d| declared(d, src, false)) else {
        return Role::Anon;
    };
    let ty = n.child_by_field_name("type").filter(|t| matches!(t.kind(), "struct_specifier" | "union_specifier"));
    match ty.and_then(|t| t.child_by_field_name("body")) {
        Some(b) => Role::Container(format!("typedef {name}"), b),
        None => Role::Entity(format!("typedef {name}")),
    }
}

/// `extern "C" { ... }` is a scope, `extern "C" int f();` the declaration it holds.
fn cpp_linkage<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.child_by_field_name("body") {
        Some(b) if b.kind() == "declaration_list" => {
            Role::Container(format!("extern {}", field(n, "value", src).unwrap_or("")), b)
        }
        Some(b) => CPP.role(b, src),
        None => Role::Anon,
    }
}

fn cpp_namespace<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let name = field(n, "name", src).map(tight).unwrap_or_else(|| "(unnamed)".into());
    match n.child_by_field_name("body") {
        Some(b) => Role::Container(format!("namespace {name}"), b),
        None => Role::Entity(format!("namespace {name}")),
    }
}

/// A template is what it declares; a function's template parameters are part of its signature.
fn cpp_template<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let params = field(n, "parameters", src).map(tight).unwrap_or_default();
    let Some(d) = kids(n).filter(|c| !c.kind().contains("comment")).last() else { return Role::Anon };
    rekey(CPP.role(d, src), |k| match k.split_once(' ') {
        Some((w @ ("function" | "prototype"), rest)) => format!("{w} template{params} {rest}"),
        _ => k,
    })
}

fn c_slot(key: &str, _: Node, _: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    // C++ overloads differ behind the first parenthesis; `template<...>` in front of the name is left out
    let base = || {
        let name = match name.strip_prefix("template") {
            Some(_) => name.rsplit_once("> ").map_or(name, |(_, n)| n),
            None => name,
        };
        name.split('(').next().unwrap_or(name).to_string()
    };
    match word {
        "function" => Some((format!("name {}", base()), true)),
        "var" | "typedef" | "using" | "concept" => Some((format!("name {}", base()), false)),
        "struct" | "class" | "union" | "enum" => Some((format!("tag {name}"), false)),
        _ => None,
    }
}

/// A "function" with no parameter list: `class A { ... }` and `namespace a { ... }` as the C grammar reads them.
fn not_c(root: Node) -> bool {
    fn function(d: Node) -> bool {
        d.kind() == "function_declarator"
            || d.child_by_field_name("declarator").is_some_and(function)
            || (d.kind() == "parenthesized_declarator" && kids(d).any(function))
    }
    kids(root).any(|n| match n.kind() {
        "function_definition" => !n.child_by_field_name("declarator").is_some_and(function),
        k if k.starts_with("preproc_") || matches!(k, "linkage_specification" | "declaration_list") => not_c(n),
        _ => false,
    })
}

// ---------- C# ----------

const CSHARP: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["using_directive"], Is::Import),
        (&["namespace_declaration"], Is::By(csharp_type)),
        (&["file_scoped_namespace_declaration"], Is::By(|_, _| Role::Entity("namespace".into()))),
        (
            &[
                "class_declaration",
                "interface_declaration",
                "struct_declaration",
                "record_declaration",
                "record_struct_declaration",
                "enum_declaration",
            ],
            Is::By(csharp_type),
        ),
        (
            &[
                "method_declaration",
                "constructor_declaration",
                "destructor_declaration",
                "delegate_declaration",
                "indexer_declaration",
                "operator_declaration",
                "conversion_operator_declaration",
            ],
            Is::By(csharp_method),
        ),
        (&["property_declaration", "event_declaration"], Is::By(csharp_property)),
        (&["field_declaration", "event_field_declaration"], Is::By(csharp_field)),
        (&["preproc_if", "preproc_elif", "preproc_else"], Is::By(conditional)),
        (
            &[
                "preproc_region",
                "preproc_endregion",
                "preproc_pragma",
                "preproc_nullable",
                "preproc_line",
                "preproc_error",
                "preproc_warning",
                "preproc_define",
                "preproc_undef",
            ],
            Is::By(directive),
        ),
        (&["global_attribute", "extern_alias_directive"], Is::By(|n, src| Role::Entity(squash(text(n, src))))),
    ],
};

/// `class C<T>`: C# tells types of one name apart by their type parameters.
fn csharp_type<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let word = n.kind().trim_end_matches("_declaration").trim_end_matches("_struct");
    let name = field(n, "name", src).map(tight).unwrap_or_default();
    let generic = kid(n, &["type_parameter_list"]).map(|t| tight(text(t, src))).unwrap_or_default();
    let key = format!("{word} {name}{generic}");
    match n.child_by_field_name("body") {
        Some(b) if word != "enum" => Role::Container(key, b),
        _ => Role::Entity(key),
    }
}

/// The types of a parameter list, `ref`, `out`, `in` and `params` with them.
fn csharp_params(n: Node, src: &[u8]) -> String {
    let Some(list) = n.child_by_field_name("parameters").or_else(|| kid(n, &["parameter_list"])) else {
        return String::new();
    };
    let mut out = vec![];
    let mut spread = false; // `params string[] x` is no `parameter` of its own in the grammar
    for p in all_kids(list) {
        match p.kind() {
            "parameter" => {
                let from = kids(p).filter(|c| c.kind() == "attribute_list").last();
                let from = from.map_or(p.start_byte(), |a| a.end_byte());
                let to = p.child_by_field_name("name").map_or(p.end_byte(), |x| x.start_byte());
                out.push(between(src, from, to));
            }
            "params" => spread = true,
            "attribute_list" | "comment" => {}
            _ if spread && p.is_named() => {
                out.push(format!("params {}", tight(text(p, src))));
                spread = false;
            }
            _ => {}
        }
    }
    out.join(",")
}

fn explicit_interface(n: Node, src: &[u8]) -> String {
    kid(n, &["explicit_interface_specifier"]).map(|e| tight(text(e, src))).unwrap_or_default()
}

fn csharp_method<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let (name, of) = (field(n, "name", src).unwrap_or(""), explicit_interface(n, src));
    let generic = kid(n, &["type_parameter_list"]).map(|t| tight(text(t, src))).unwrap_or_default();
    let params = csharp_params(n, src);
    let is_static = kids(n).any(|c| c.kind() == "modifier" && text(c, src) == "static");
    Role::Entity(match n.kind() {
        "constructor_declaration" if is_static => format!("constructor static {name}()"),
        "constructor_declaration" => format!("constructor {name}({params})"),
        "destructor_declaration" => format!("destructor ~{name}"),
        "delegate_declaration" => format!("delegate {name}{generic}"),
        "indexer_declaration" => {
            let list = n.child_by_field_name("parameters").or_else(|| kid(n, &["bracketed_parameter_list"]));
            let types = list.map(|l| {
                kids(l)
                    .filter(|p| p.kind() == "parameter")
                    .map(|p| field(p, "type", src).map(tight).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(",")
            });
            format!("indexer {of}this[{}]", types.unwrap_or_default())
        }
        "operator_declaration" => {
            let op = field(n, "operator", src).unwrap_or("");
            let checked = if all_kids(n).any(|c| c.kind() == "checked") { "checked " } else { "" };
            format!("operator {checked}{op}({params})")
        }
        "conversion_operator_declaration" => {
            let way = all_kids(n).find(|c| matches!(c.kind(), "implicit" | "explicit")).map_or("", |c| c.kind());
            format!("conversion {way} {}({params})", field(n, "type", src).map(tight).unwrap_or_default())
        }
        _ => format!("method {of}{name}{generic}({params})"),
    })
}

fn csharp_property<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let word = if n.kind() == "event_declaration" { "event" } else { "property" };
    match field(n, "name", src) {
        Some(name) => Role::Entity(format!("{word} {}{name}", explicit_interface(n, src))),
        None => Role::Anon,
    }
}

fn csharp_field<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let word = if n.kind() == "event_field_declaration" { "event" } else { "field" };
    let list = kid(n, &["variable_declaration"]);
    let first = list.and_then(|l| kid(l, &["variable_declarator"]));
    match first.and_then(|v| v.child_by_field_name("name").or_else(|| v.named_child(0))) {
        Some(name) => Role::Entity(format!("{word} {}", text(name, src))),
        None => Role::Anon,
    }
}

fn csharp_slot(key: &str, n: Node, src: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    match word {
        "import" => {
            // `using A = B.C;`: one alias, one meaning
            let t = squash(text(n, src));
            let alias = t.split_once('=')?.0.trim().rsplit(' ').next()?.to_string();
            Some((format!("alias {alias}"), false))
        }
        "method" => Some((format!("name {}", name.split(['(', '<']).next().unwrap_or(name)), true)),
        "field" | "property" | "event" | "class" | "interface" | "struct" | "record" | "enum" | "delegate" => {
            Some((format!("name {name}"), false))
        }
        _ => None,
    }
}

// ---------- PHP ----------

const PHP: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["namespace_use_declaration"], Is::Import),
        // the opening tag stays where it is
        (&["php_tag"], Is::By(|_, _| Role::Entity("<?php".into()))),
        (&["namespace_definition"], Is::By(php_namespace)),
        (&["function_definition"], Is::Named("function", "name")),
        (&["method_declaration"], Is::Named("method", "name")),
        (&["class_declaration"], Is::Open("class", "name", "body")),
        (&["interface_declaration"], Is::Open("interface", "name", "body")),
        (&["trait_declaration"], Is::Open("trait", "name", "body")),
        (&["enum_declaration"], Is::Open("enum", "name", "body")),
        (&["enum_case"], Is::Named("case", "name")),
        (&["const_declaration", "property_declaration", "use_declaration"], Is::By(php_member)),
    ],
};

/// `namespace A { ... }` is a scope; `namespace A;` rules what follows it (`lib.rs` tells several of them apart).
fn php_namespace<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.child_by_field_name("body") {
        Some(b) => Role::Container(format!("namespace {}", field(n, "name", src).map(tight).unwrap_or_default()), b),
        None => Role::Entity("namespace".into()),
    }
}

/// Constants, properties and the traits a class uses, each keyed by the first name.
fn php_member<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let (word, name) = match n.kind() {
        "const_declaration" => ("const", kid(n, &["const_element"]).and_then(|e| e.named_child(0))),
        "property_declaration" => {
            ("property", kid(n, &["property_element"]).and_then(|e| e.child_by_field_name("name").or(e.named_child(0))))
        }
        _ => ("use", kid(n, &["name", "qualified_name"])),
    };
    name.map_or(Role::Anon, |x| Role::Entity(format!("{word} {}", tight(text(x, src)))))
}

/// PHP finds functions, methods and classes whatever the case of their names.
fn php_slot(key: &str, n: Node, src: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    let lower = name.to_lowercase();
    match word {
        "import" => {
            let clauses: Vec<Node> = kids(n).filter(|c| c.kind() == "namespace_use_clause").collect();
            let [one] = clauses[..] else { return None };
            let t = squash(text(n, src)).to_lowercase();
            let kind = ["function", "const"].iter().find(|k| t.starts_with(&format!("use {k} "))).unwrap_or(&"type");
            let alias = one.child_by_field_name("alias").map(|a| text(a, src).to_string());
            let name = alias.unwrap_or_else(|| last_name(text(one, src)).to_string());
            Some((format!("{kind} {}", name.to_lowercase()), false))
        }
        "class" | "interface" | "trait" | "enum" => Some((format!("type {lower}"), false)),
        "function" | "method" => Some((format!("function {lower}"), false)),
        _ => None,
    }
}

// ---------- shared by the languages of langs2 ----------

/// Whether `child` stands in front of the first token of `body` that is one of `opens` (none given: of a node that
/// opens a block).
fn before(body: Node, child: Node, opens: &[&str]) -> bool {
    let open = all_kids(body).find(|c| opens.contains(&c.kind()) || (opens.is_empty() && c.kind() == "block_start"));
    open.is_some_and(|o| child.start_byte() < o.start_byte())
}

/// The text from `from` to `to`.
fn between_words(src: &[u8], from: usize, to: usize) -> String {
    text_range(src, from, to).to_string()
}

/// The part of an import in front of its braces.
fn before_brace(n: Node, src: &[u8]) -> Option<String> {
    text(n, src).split_once('{').map(|(head, _)| squash(head))
}

/// Whether the text of `y` uses the name `x` declares.
fn names(x: &Added, y: &Added) -> bool {
    let name = x.key.split_once(' ').map_or("", |(_, n)| n).trim_matches(['"', '`']);
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    !x.anon && !name.is_empty() && y.text.split(|c| !word(c)).any(|w| w == name)
}

fn statement(a: &Added, words: &str) -> bool {
    a.anon || words.split(' ').any(|w| a.key.split(' ').next() == Some(w))
}

/// Two imports can stand in either order when neither starts from a name the other one brings (`import a.b`,
/// `import b.c`); an import and something else cannot: what follows an import sees it.
fn imports_apart(x: &Added, y: &Added) -> bool {
    fn path(a: &Added) -> Option<&str> {
        a.key.starts_with("import ").then(|| a.text.split_once(char::is_whitespace).map_or("", |(_, p)| p.trim()))
    }
    fn words(p: &str) -> impl Iterator<Item = &str> {
        p.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty())
    }
    match (path(x), path(y)) {
        (None, None) => true,
        (Some(p), Some(q)) => {
            // what it brings: the last name, or all in and behind the braces
            let brings = |p: &str, name: &str| match p.split_once('{') {
                Some((_, names)) => words(names).any(|w| w == name),
                None => words(p).skip(1).any(|w| w == name),
            };
            let head = |p: &str| words(p).next().unwrap_or("").to_string();
            !brings(p, &head(q)) && !brings(q, &head(p))
        }
        _ => false,
    }
}

// ---------- Scala ----------

const SCALA: Rules = Rules {
    trivia: &["comment", "block_comment"],
    decls: &[
        (&["import_declaration"], Is::Import),
        (&["package_clause"], Is::By(scala_package)),
        (&["class_definition"], Is::Open("class", "name", "body")),
        (&["trait_definition"], Is::Open("trait", "name", "body")),
        (&["object_definition"], Is::Open("object", "name", "body")),
        (&["package_object"], Is::Open("object package", "name", "body")),
        (&["enum_definition"], Is::Open("enum", "name", "body")),
        (&["function_definition", "function_declaration"], Is::By(scala_def)),
        (&["val_definition", "val_declaration", "var_definition", "var_declaration"], Is::By(scala_val)),
        (&["type_definition"], Is::Named("type", "name")),
        (&["given_definition"], Is::By(scala_given)),
        (&["extension_definition"], Is::By(scala_extension)),
        (&["enum_case_definitions"], Is::By(|n, src| Role::Entity(enum_case(n, src)))),
    ],
};

/// `package a { ... }` is a scope; `package a` rules the file.
fn scala_package<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.child_by_field_name("body") {
        Some(b) => Role::Container(format!("package {}", field(n, "name", src).unwrap_or("")), b),
        None => Role::Entity("package".into()),
    }
}

/// `def f(Int)(String)`: overloads differ in the types of their parameters.
fn scala_def<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(name) = field(n, "name", src) else { return Role::Anon };
    let lists = kids(n).filter(|c| c.kind() == "parameters").map(|l| {
        let types = kids(l).filter(|p| p.kind() == "parameter");
        let types: Vec<String> = types.map(|p| field(p, "type", src).map(tight).unwrap_or_default()).collect();
        format!("({})", types.join(","))
    });
    Role::Entity(format!("def {name}{}", lists.collect::<String>()))
}

fn scala_val<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let name = field(n, "pattern", src).or_else(|| field(n, "name", src));
    name.map_or(Role::Anon, |x| Role::Entity(format!("val {}", tight(x))))
}

/// A given is known by its name, one without by its type.
fn scala_given<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let body = n.child_by_field_name("body");
    let name = match field(n, "name", src) {
        Some(name) => name.to_string(),
        None => between(src, n.start_byte(), body.map_or(n.end_byte(), |b| b.start_byte())),
    };
    let key = format!("given {}", name.trim_start_matches("given").trim());
    match body {
        Some(b) if matches!(b.kind(), "with_template_body" | "template_body") => Role::Container(key, b),
        _ => Role::Entity(key),
    }
}

/// Extensions have no name: what they extend and the first thing they add tell them apart.
fn scala_extension<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let params = field(n, "parameters", src).map(tight).unwrap_or_default();
    let first = kids(n).find_map(|c| field(c, "name", src).filter(|_| c.kind().starts_with("function")));
    Role::Entity(format!("extension {params} {}", first.unwrap_or("")))
}

fn enum_case(n: Node, src: &[u8]) -> String {
    format!("case {}", kids(n).filter_map(|c| field(c, "name", src)).collect::<Vec<_>>().join(","))
}

fn scala_slot(key: &str, _: Node, _: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    match word {
        "def" => Some((format!("term {}", name.split('(').next().unwrap_or(name)), true)),
        "val" | "object" => Some((format!("term {name}"), false)),
        "class" | "trait" | "enum" | "type" => Some((format!("type {name}"), false)),
        _ => None,
    }
}

// ---------- Dart ----------

const DART: Rules = Rules {
    trivia: &["comment", "documentation_comment", "script_tag"],
    decls: &[
        (&["import_or_export"], Is::Import),
        (&["library_name"], Is::By(|_, _| Role::Entity("library".into()))),
        (&["part_directive", "part_of_directive"], Is::By(|n, src| Role::Entity(squash(text(n, src))))),
        (&["class_declaration"], Is::Open("class", "name", "body")),
        (&["mixin_application_class"], Is::By(|n, src| dart_first(n, "class", src))),
        (&["mixin_declaration"], Is::Open("mixin", "name", "body")),
        (&["extension_declaration"], Is::By(dart_extension)),
        (&["extension_type_declaration"], Is::Open("extension type", "name", "body")),
        (&["enum_declaration"], Is::Open("enum", "name", "body")),
        (&["type_alias"], Is::By(|n, src| dart_first(n, "typedef", src))),
        (&["function_declaration", "external_function_declaration"], Is::By(dart_member)),
        (&["getter_declaration", "external_getter_declaration"], Is::By(dart_member)),
        (&["setter_declaration", "external_setter_declaration"], Is::By(dart_member)),
        (&["top_level_variable_declaration", "external_variable_declaration"], Is::By(dart_member)),
        (&["member_declaration"], Is::By(dart_member)),
    ],
};

/// What an import or export is of, without the names it shows or hides: both sides changing those change one import.
fn dart_import(n: Node, src: &[u8]) -> Option<String> {
    let t = squash(text(n, src));
    let t = t.trim_end_matches(';');
    let end = [" show ", " hide "].iter().filter_map(|w| t.find(w)).min().unwrap_or(t.len());
    Some(t[..end].trim_end().to_string())
}

/// `word name`, the name the first identifier.
fn dart_first<'t>(n: Node<'t>, word: &str, src: &[u8]) -> Role<'t> {
    let name = field(n, "name", src).or_else(|| kid(n, &["type_identifier", "identifier"]).map(|x| text(x, src)));
    name.map_or(Role::Anon, |x| Role::Entity(format!("{word} {x}")))
}

/// An extension without a name is known by what it extends.
fn dart_extension<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let on = || format!("on {}", field(n, "class", src).map(tight).unwrap_or_default());
    let name = field(n, "name", src).map(String::from).unwrap_or_else(on);
    open(format!("extension {name}"), n.child_by_field_name("body"))
}

/// Functions, getters, setters, constructors, operators and variables, in a class and outside.
fn dart_member<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    fn find<'t>(n: Node<'t>, depth: usize) -> Option<Node<'t>> {
        let known = |k: &str| k.ends_with("_signature") && k != "method_signature" || k.ends_with("_list");
        kids(n).find_map(|c| match c.kind() {
            k if known(k) && k != "formal_parameter_list" => Some(c),
            "declaration" | "method_declaration" | "method_signature" if depth > 0 => find(c, depth - 1),
            _ => None,
        })
    }
    let Some(d) = find(n, 3) else { return Role::Anon };
    let place = if n.kind() == "member_declaration" { "method" } else { "function" };
    let mut cur = d.walk();
    // `A.named`: all parts of the name
    let name: String = d.children_by_field_name("name", &mut cur).map(|x| text(x, src)).collect();
    Role::Entity(match d.kind() {
        "getter_signature" => format!("getter {name}"),
        "setter_signature" => format!("setter {name}"),
        "function_signature" => format!("{place} {name}"),
        "operator_signature" => {
            let op = field(d, "operator", src).map(tight);
            let op = op.unwrap_or_else(|| between(src, d.start_byte(), d.end_byte()));
            // `operator -()` and `operator -(x)` are two
            let params = d.child_by_field_name("parameters").map_or(0, |p| p.named_child_count());
            format!("operator {op}/{params}")
        }
        k if k.ends_with("constructor_signature") => format!("constructor {name}"),
        k if k.ends_with("_list") => {
            let first = kids(d)
                .find_map(|x| field(x, "name", src).or_else(|| (x.kind() == "identifier").then(|| text(x, src))));
            match first {
                Some(x) => format!("{} {x}", if place == "method" { "field" } else { "var" }),
                None => return Role::Anon,
            }
        }
        _ => return Role::Anon,
    })
}

fn dart_slot(key: &str, _: Node, _: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    match word {
        "class" | "mixin" | "extension" | "enum" | "typedef" | "function" | "getter" | "method" | "var" | "field" => {
            Some((format!("name {}", name.trim_start_matches("type ")), false))
        }
        _ => None,
    }
}

// ---------- Elixir ----------

const ELIXIR: Rules = Rules {
    trivia: &["comment"],
    decls: &[(&["call"], Is::By(elixir_call)), (&["unary_operator"], Is::By(elixir_attribute))],
};

/// `name/2` of the head of a function: `name(a, b) when ...`.
fn elixir_head(head: Node, src: &[u8]) -> Option<String> {
    let count = |n: Node| kid(n, &["arguments"]).map_or(0, |a| kids(a).filter(|c| c.kind() != "comment").count());
    match head.kind() {
        "binary_operator" => match field(head, "operator", src) {
            Some("when" | "::") => elixir_head(head.child_by_field_name("left")?, src),
            Some(op) => Some(format!("{op}/2")),
            None => None,
        },
        "unary_operator" => Some(format!("{}/1", field(head, "operator", src)?)),
        "call" => Some(format!("{}/{}", field(head, "target", src)?, count(head))),
        "identifier" => Some(format!("{}/0", text(head, src))),
        _ => None,
    }
}

/// Everything in Elixir is a call; these declare something.
fn elixir_call<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    if n.kind() != "call" {
        return Role::Anon;
    }
    let args = kid(n, &["arguments"]);
    let first = args.and_then(|a| a.named_child(0));
    let whole = |a: Option<Node>| a.map(|a| squash(text(a, src))).unwrap_or_default();
    let body = kid(n, &["do_block"]);
    let word = field(n, "target", src).unwrap_or("");
    match (word, first) {
        ("defmodule" | "defprotocol", Some(name)) => open(format!("{word} {}", text(name, src)), body),
        ("defimpl", Some(_)) => open(format!("defimpl {}", whole(args)), body),
        ("defstruct" | "defexception", _) => Role::Entity(word.into()),
        ("def" | "defp" | "defmacro" | "defmacrop" | "defguard" | "defguardp" | "defdelegate", Some(head)) => {
            let word = match word {
                "defp" | "defdelegate" => "def",
                "defmacrop" => "defmacro",
                "defguardp" => "defguard",
                w => w,
            };
            elixir_head(head, src).map_or(Role::Anon, |h| Role::Entity(format!("{word} {h}")))
        }
        ("alias" | "import" | "require", Some(_)) => Role::Import,
        ("use", Some(module)) => Role::Entity(format!("use {}", text(module, src))),
        ("test" | "property", Some(name)) if name.kind() == "string" => {
            Role::Entity(format!("test {}", squash(text(name, src))))
        }
        ("describe", Some(name)) if name.kind() == "string" => {
            open(format!("describe {}", squash(text(name, src))), body)
        }
        ("setup" | "setup_all", _) => Role::Entity(word.into()),
        _ => Role::Anon,
    }
}

/// `@doc`, `@spec` and the like belong to the function below; other attributes hold a value from there on.
fn elixir_attribute<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let operand = n.child_by_field_name("operand").filter(|_| field(n, "operator", src) == Some("@"));
    let Some(call) = operand.filter(|c| c.kind() == "call") else { return Role::Anon };
    let first = kid(call, &["arguments"]).and_then(|a| a.named_child(0));
    match field(call, "target", src).unwrap_or("") {
        "doc" | "spec" | "impl" | "deprecated" | "tag" | "typedoc" => Role::Trivia,
        word @ ("type" | "typep" | "opaque" | "callback" | "macrocallback") => {
            let head = first.and_then(|f| elixir_head(f, src));
            head.map_or(Role::Anon, |h| Role::Entity(format!("@{} {h}", word.trim_end_matches('p'))))
        }
        word => Role::Entity(format!("@{word}")),
    }
}

/// `f/1` and `f/2` are two functions, unless one has arguments that can be left out.
fn elixir_slot(key: &str, n: Node, src: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    let head = || text(n, src).split(" do").next().unwrap_or("").contains("\\\\");
    let word = if word == "defmacro" { "def" } else { word };
    (word == "def").then(|| (format!("def {}", name.rsplit_once('/').map_or(name, |(n, _)| n)), !head()))
}

// ---------- Zig ----------

/// What a field of a struct with a fixed layout is marked with.
const LAID_OUT: &str = " (in its place)";

const ZIG: Rules = Rules {
    trivia: &["comment"],
    decls: &[
        (&["variable_declaration"], Is::By(zig_variable)),
        (&["function_declaration"], Is::By(zig_function)),
        (&["test_declaration"], Is::By(zig_test)),
        (&["container_field"], Is::By(zig_field)),
        (&["using_namespace_declaration"], Is::By(|n, src| Role::Entity(squash(text(n, src))))),
    ],
};

const ZIG_SCOPES: &[&str] = &["struct_declaration", "enum_declaration", "union_declaration", "opaque_declaration"];

/// `const A = struct { ... };` is a scope.
fn zig_variable<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(name) = kid(n, &["identifier"]).map(|x| text(x, src)).filter(|x| *x != "_") else { return Role::Anon };
    let word = if all_kids(n).any(|c| c.kind() == "const") { "const" } else { "var" };
    let body = kids(n).last().filter(|v| ZIG_SCOPES.contains(&v.kind()));
    open(format!("{word} {name}"), body)
}

/// A function that only returns a type (`return struct { ... };`) is a scope of that type's declarations.
fn zig_function<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(name) = field(n, "name", src) else { return Role::Anon };
    let last = n.child_by_field_name("body").and_then(|b| kids(b).filter(|c| c.kind() != "comment").last());
    let returned = last.filter(|s| s.kind() == "expression_statement").and_then(|s| s.named_child(0));
    let returned = returned.filter(|r| r.kind() == "return_expression").and_then(|r| r.named_child(0));
    open(format!("fn {name}"), returned.filter(|v| ZIG_SCOPES.contains(&v.kind())))
}

fn zig_test<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let name = kid(n, &["string", "identifier"]).map(|x| text(x, src)).unwrap_or("");
    Role::Entity(format!("test {name}").trim_end().to_string())
}

fn zig_field<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let Some(name) = field(n, "name", src) else { return Role::Anon };
    let fixed = n.parent().is_some_and(|p| all_kids(p).any(|c| matches!(c.kind(), "packed" | "extern")));
    Role::Entity(format!("field {name}{}", if fixed { LAID_OUT } else { "" }))
}

fn zig_slot(key: &str, _: Node, _: &[u8]) -> Option<(String, bool)> {
    let (word, name) = key.split_once(' ')?;
    matches!(word, "const" | "var" | "fn" | "field")
        .then(|| (format!("name {}", name.trim_end_matches(LAID_OUT)), false))
}

// ---------- Bash ----------

/// Commands are statements: they run in the order they stand in.
const BASH: Rules = Rules { trivia: &["comment"], decls: &[(&["function_definition"], Is::Named("function", "name"))] };

// ---------- HCL ----------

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

// ---------- Haskell ----------

const HASKELL: Rules = Rules {
    trivia: &["comment", "haddock"],
    decls: &[
        (&["import"], Is::Import),
        (&["header"], Is::By(|_, _| Role::Entity("module".into()))),
        (&["pragma"], Is::By(haskell_pragma)),
        (&["signature", "function", "bind"], Is::By(haskell_binding)),
        (&["data_type"], Is::Named("data", "name")),
        (&["newtype"], Is::Named("newtype", "name")),
        (&["type_synomym", "type_synonym", "type_family"], Is::Named("type", "name")),
        (&["class"], Is::By(haskell_class)),
        (&["instance"], Is::By(haskell_class)),
        (
            &["deriving_instance", "pattern_synonym", "fixity"],
            Is::By(|n, src| {
                let word = match n.kind() {
                    "fixity" => "infix",
                    k => k.split('_').next().unwrap_or(k),
                };
                Role::Entity(format!("{word} {}", squash(text(n, src).split('=').next().unwrap_or(""))))
            }),
        ),
    ],
};

/// `function f` for the signature, the equations and the `INLINE` pragma of `f`.
fn haskell_function(n: Node, src: &[u8]) -> Option<String> {
    let name = match n.kind() {
        "signature" | "function" | "bind" => match n.child_by_field_name("name") {
            Some(x) => text(x, src).to_string(),
            None => {
                let infix = kid(n, &["infix"])?;
                let op = infix.child_by_field_name("operator").map(|o| text(o, src))?;
                match op.strip_prefix('`') {
                    Some(o) => o.trim_end_matches('`').to_string(),
                    None => format!("({op})"),
                }
            }
        },
        "pragma" => {
            let t = text(n, src).trim_start_matches("{-#").trim_end_matches("#-}");
            let words: Vec<&str> = t.split_whitespace().collect();
            let ["INLINE" | "NOINLINE" | "INLINABLE" | "INLINEABLE", .., name] = words[..] else { return None };
            name.to_string()
        }
        _ => return None,
    };
    Some(format!("function {}", tight(&name)))
}

fn haskell_binding<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match haskell_function(n, src) {
        Some(key) => Role::Entity(key),
        // `a, b :: Int`, `(a, b) = ...`
        None => match n.child_by_field_name("names").or_else(|| n.child_by_field_name("pattern")) {
            Some(x) => Role::Entity(format!("{} {}", n.kind(), tight(text(x, src)))),
            None => Role::Anon,
        },
    }
}

fn haskell_pragma<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    Role::Entity(haskell_function(n, src).unwrap_or_else(|| format!("pragma {}", squash(text(n, src)))))
}

/// `class C a where ...` and `instance C (T a) where ...`: scopes, when they have a `where`.
fn haskell_class<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let part = |f: &str| field(n, f, src).map(squash).unwrap_or_default();
    let key = match n.kind() {
        "class" => format!("class {}", part("name")),
        _ => format!("instance {} {}", part("name"), part("patterns")),
    };
    open(key.trim_end().to_string(), Some(n).filter(|n| all_kids(*n).any(|c| c.kind() == "where")))
}

// ---------- R ----------

const R: Rules =
    Rules { trivia: &["comment"], decls: &[(&["binary_operator"], Is::By(r_assignment)), (&["call"], Is::By(r_test))] };

/// `f <- function(...)` declares a function, `x <- ...` a value.
fn r_assignment<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    if !matches!(field(n, "operator", src), Some("<-" | "=")) {
        return Role::Anon;
    }
    let target = n.child_by_field_name("lhs").filter(|l| matches!(l.kind(), "identifier" | "string"));
    let Some(name) = target.map(|l| text(l, src).trim_matches(['"', '\'', '`'])) else { return Role::Anon };
    let function = n.child_by_field_name("rhs").is_some_and(|r| r.kind() == "function_definition");
    Role::Entity(format!("{} {name}", if function { "function" } else { "var" }))
}

/// `test_that("name", { ... })`
fn r_test<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    let word = field(n, "function", src).unwrap_or("");
    let first = n.child_by_field_name("arguments").and_then(|a| kid(a, &["argument"])).map(|a| text(a, src));
    match first {
        Some(name) if word == "test_that" && name.starts_with(['"', '\'']) => Role::Entity(format!("test_that {name}")),
        _ => Role::Anon,
    }
}
