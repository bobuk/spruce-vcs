//! Languages: which grammar parses a file, and what each node of a declaration list is.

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

impl Lang {
    /// The language of a path, by extension; `None`: not a language this build knows.
    pub fn of(path: &str) -> Option<Lang> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        let l = match ext.as_str() {
            "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "py" | "pyi" => Lang::Python,
            "rs" => Lang::Rust,
            "go" => Lang::Go,
            "lua" => Lang::Lua,
            "rb" | "rake" | "gemspec" => Lang::Ruby,
            "json" => Lang::Json,
            "toml" => Lang::Toml,
            _ if matches!(name, "Rakefile" | "Gemfile") => Lang::Ruby,
            _ => return None,
        };
        l.grammar().map(|_| l)
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::JavaScript => "javascript",
            Lang::TypeScript => "typescript",
            Lang::Tsx => "tsx",
            Lang::Python => "python",
            Lang::Rust => "rust",
            Lang::Go => "go",
            Lang::Lua => "lua",
            Lang::Ruby => "ruby",
            Lang::Json => "json",
            Lang::Toml => "toml",
        }
    }

    /// The grammar, when compiled in (each language is a cargo feature).
    pub fn grammar(self) -> Option<Language> {
        match self {
            #[cfg(feature = "javascript")]
            Lang::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
            #[cfg(feature = "typescript")]
            Lang::TypeScript => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
            #[cfg(feature = "typescript")]
            Lang::Tsx => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
            #[cfg(feature = "python")]
            Lang::Python => Some(tree_sitter_python::LANGUAGE.into()),
            #[cfg(feature = "rust")]
            Lang::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            #[cfg(feature = "go")]
            Lang::Go => Some(tree_sitter_go::LANGUAGE.into()),
            #[cfg(feature = "lua")]
            Lang::Lua => Some(tree_sitter_lua::LANGUAGE.into()),
            #[cfg(feature = "ruby")]
            Lang::Ruby => Some(tree_sitter_ruby::LANGUAGE.into()),
            #[cfg(feature = "json")]
            Lang::Json => Some(tree_sitter_json::LANGUAGE.into()),
            #[cfg(feature = "toml")]
            Lang::Toml => Some(tree_sitter_toml_ng::LANGUAGE.into()),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    /// Languages compiled into this build.
    pub fn all() -> Vec<Lang> {
        [
            Lang::JavaScript,
            Lang::TypeScript,
            Lang::Tsx,
            Lang::Python,
            Lang::Rust,
            Lang::Go,
            Lang::Lua,
            Lang::Ruby,
            Lang::Json,
            Lang::Toml,
        ]
        .into_iter()
        .filter(|l| l.grammar().is_some())
        .collect()
    }

    /// File patterns for `.gitattributes`.
    pub fn patterns(self) -> &'static [&'static str] {
        match self {
            Lang::JavaScript => &["*.js", "*.mjs", "*.cjs", "*.jsx"],
            Lang::TypeScript => &["*.ts", "*.mts", "*.cts"],
            Lang::Tsx => &["*.tsx"],
            Lang::Python => &["*.py", "*.pyi"],
            Lang::Rust => &["*.rs"],
            Lang::Go => &["*.go"],
            Lang::Lua => &["*.lua"],
            Lang::Ruby => &["*.rb", "*.rake", "*.gemspec"],
            Lang::Json => &["*.json"],
            Lang::Toml => &["*.toml"],
        }
    }

    /// What identifies an import: the module it imports from where the statement names one (so both sides
    /// changing the names imported from one module merge that statement, not keep two), else its text.
    pub fn import_key(self, n: Node, src: &[u8]) -> String {
        let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let t = text(n, src);
        let module = match self {
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx => field(n, "source", src).map(|s| {
                let kind = if t.starts_with("import type") || t.starts_with("export type") { "type " } else { "" };
                format!("{kind}from {s}")
            }),
            Lang::Python if n.kind() == "import_from_statement" => {
                field(n, "module_name", src).map(|m| format!("from {m}"))
            }
            Lang::Rust => t.split_once('{').map(|(head, _)| squash(head)),
            _ => None,
        };
        module.unwrap_or_else(|| squash(t))
    }

    /// Lists whose elements do not depend on their order: when both sides insert elements at one spot of such a
    /// list, both insertions are kept. Not statements, arrays or arguments, where order means something.
    pub fn order_free(self, kind: &str) -> bool {
        match self {
            Lang::Rust => matches!(
                kind,
                "enum_variant_list"
                    | "field_declaration_list"
                    | "field_initializer_list"
                    | "match_block"
                    | "declaration_list"
                    | "use_list"
            ),
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx => matches!(
                kind,
                "object"
                    | "switch_body"
                    | "named_imports"
                    | "export_clause"
                    | "enum_body"
                    | "object_type"
                    | "interface_body"
                    | "class_body"
            ),
            Lang::Python => matches!(kind, "dictionary"),
            Lang::Go => matches!(kind, "field_declaration_list" | "import_spec_list" | "literal_value"),
            Lang::Lua => matches!(kind, "table_constructor"),
            Lang::Ruby => matches!(kind, "hash"),
            Lang::Json => matches!(kind, "object"),
            Lang::Toml => matches!(kind, "inline_table"),
        }
    }

    pub fn role<'t>(self, n: Node<'t>, src: &[u8]) -> Role<'t> {
        match self {
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx => js(n, src),
            Lang::Python => python(n, src),
            Lang::Rust => rust(n, src),
            Lang::Go => go(n, src),
            Lang::Lua => lua(n, src),
            Lang::Ruby => ruby(n, src),
            Lang::Json => json(n, src),
            Lang::Toml => toml(n, src),
        }
    }

    /// A child of a container's body that is part of its header, not a member: a TOML table's own key.
    pub fn header_part(self, body: Node, child: Node) -> bool {
        self == Lang::Toml
            && matches!(body.kind(), "table" | "table_array_element")
            && matches!(child.kind(), "bare_key" | "dotted_key" | "quoted_key")
            && child.start_byte() == body.named_child(0).map_or(0, |c| c.start_byte())
    }
}

fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    std::str::from_utf8(&src[n.byte_range()]).unwrap_or("")
}

fn field<'a>(n: Node, f: &str, src: &'a [u8]) -> Option<&'a str> {
    n.child_by_field_name(f).map(|c| text(c, src))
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

fn js<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" | "decorator" | "hash_bang_line" => Role::Trivia,
        "import_statement" => Role::Import,
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            named(n, "name", "function", src)
        }
        "class_declaration" | "abstract_class_declaration" | "class" => {
            let key = format!("class {}", field(n, "name", src).unwrap_or(""));
            container(key, n.child_by_field_name("body"))
        }
        "interface_declaration" => {
            let key = format!("interface {}", field(n, "name", src).unwrap_or(""));
            container(key, n.child_by_field_name("body"))
        }
        "internal_module" | "module" => {
            let key = format!("namespace {}", field(n, "name", src).unwrap_or(""));
            container(key, n.child_by_field_name("body"))
        }
        "expression_statement" if n.named_child(0).is_some_and(|c| c.kind() == "internal_module") => {
            js(n.named_child(0).expect("child"), src)
        }
        "type_alias_declaration" => named(n, "name", "type", src),
        "enum_declaration" => named(n, "name", "enum", src),
        "ambient_declaration" => match n.named_child(0) {
            Some(c) => match js(c, src) {
                Role::Entity(k) => Role::Entity(format!("declare {k}")),
                Role::Container(k, b) => Role::Container(format!("declare {k}"), b),
                r => r,
            },
            None => Role::Anon,
        },
        "lexical_declaration" | "variable_declaration" => {
            // keyed by the first name: adding one to `var a, b` changes the declaration, it is no new one
            let first = (0..n.named_child_count())
                .filter_map(|i| n.named_child(i))
                .filter(|c| c.kind() == "variable_declarator")
                .find_map(|c| field(c, "name", src));
            first.map_or(Role::Anon, |name| Role::Entity(format!("var {name}")))
        }
        "export_statement" => match n.child_by_field_name("declaration") {
            Some(d) => match js(d, src) {
                Role::Entity(k) => Role::Entity(format!("export {k}")),
                Role::Container(k, b) => Role::Container(format!("export {k}"), b),
                r => r,
            },
            // `export { a } from "./a"`, `export default x`: re-exports are like imports
            None if n.child_by_field_name("source").is_some() => Role::Import,
            None => Role::Anon,
        },
        // class and interface members
        "method_definition" | "method_signature" | "abstract_method_signature" => {
            let kind = (0..n.child_count())
                .filter_map(|i| n.child(i))
                .filter(|c| matches!(c.kind(), "get" | "set" | "static"))
                .map(|c| c.kind())
                .collect::<Vec<_>>()
                .join(" ");
            named(n, "name", &format!("method{}{kind}", if kind.is_empty() { "" } else { " " }), src)
        }
        "public_field_definition" | "field_definition" | "property_signature" => {
            let name = field(n, "name", src).or_else(|| field(n, "property", src));
            match name {
                Some(name) => Role::Entity(format!("field {name}")),
                None => Role::Anon,
            }
        }
        "class_static_block" => Role::Anon,
        _ => Role::Anon,
    }
}

fn python<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" => Role::Trivia,
        "import_statement" | "import_from_statement" | "future_import_statement" => Role::Import,
        "function_definition" => named(n, "name", "def", src),
        "class_definition" => {
            let key = format!("class {}", field(n, "name", src).unwrap_or(""));
            container(key, n.child_by_field_name("body"))
        }
        "decorated_definition" => match n.child_by_field_name("definition") {
            Some(d) => python(d, src),
            None => Role::Anon,
        },
        "expression_statement" => match n.named_child(0) {
            Some(a) if a.kind() == "assignment" => match a.child_by_field_name("left") {
                Some(l) if matches!(l.kind(), "identifier" | "attribute") => {
                    Role::Entity(format!("var {}", text(l, src)))
                }
                _ => Role::Anon,
            },
            _ => Role::Anon,
        },
        _ => Role::Anon,
    }
}

fn rust<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "line_comment" | "block_comment" | "attribute_item" => Role::Trivia,
        "use_declaration" | "extern_crate_declaration" => Role::Import,
        "function_item" | "function_signature_item" => named(n, "name", "fn", src),
        "struct_item" => named(n, "name", "struct", src),
        "enum_item" => named(n, "name", "enum", src),
        "union_item" => named(n, "name", "union", src),
        "type_item" | "associated_type" => named(n, "name", "type", src),
        "const_item" => named(n, "name", "const", src),
        "static_item" => named(n, "name", "static", src),
        "macro_definition" => named(n, "name", "macro", src),
        "trait_item" => {
            let key = format!("trait {}", field(n, "name", src).unwrap_or(""));
            container(key, n.child_by_field_name("body"))
        }
        "mod_item" => {
            let key = format!("mod {}", field(n, "name", src).unwrap_or(""));
            container(key, n.child_by_field_name("body"))
        }
        "impl_item" => {
            let ws = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let key = format!(
                "impl {} for {}",
                field(n, "trait", src).map(ws).unwrap_or_default(),
                field(n, "type", src).map(ws).unwrap_or_default()
            );
            container(key, n.child_by_field_name("body"))
        }
        _ => Role::Anon,
    }
}

fn go<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" => Role::Trivia,
        "package_clause" => Role::Entity("package".into()),
        "import_declaration" => match n.named_child(0) {
            // `import ( ... )`: one container for the block, specs merged as a union
            Some(l) if l.kind() == "import_spec_list" => container("import ( )".into(), Some(l)),
            _ => Role::Import,
        },
        "import_spec" => Role::Import,
        "function_declaration" => named(n, "name", "func", src),
        "method_declaration" => {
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
        "type_declaration" | "const_declaration" | "var_declaration" => {
            // keyed by the first name, as in JavaScript: a constant added to a `const ( ... )` block changes it
            let first = (0..n.named_child_count())
                .filter_map(|i| n.named_child(i))
                .find_map(|s| s.child_by_field_name("name").map(|x| text(x, src)));
            first.map_or(Role::Anon, |name| Role::Entity(format!("{} {name}", n.kind())))
        }
        _ => Role::Anon,
    }
}

/// `require(...)` / `require "x"` as the value of a Lua local or assignment.
fn lua_require(n: Node, src: &[u8]) -> bool {
    let t = text(n, src);
    let v = t.split_once('=').map(|(_, v)| v.trim()).unwrap_or("");
    v.starts_with("require(") || v.starts_with("require ") || v.starts_with("require\"") || v.starts_with("require'")
}

fn lua<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" => Role::Trivia,
        // `function name()`, `local function name()`, `function M.name()`, `function M:name()`
        "function_declaration" => named(n, "name", "function", src),
        "variable_declaration" => {
            if lua_require(n, src) {
                return Role::Import;
            }
            match n.named_child(0) {
                Some(a) if a.kind() == "assignment_statement" => lua_assignment(a, src, "local"),
                _ => Role::Anon,
            }
        }
        "assignment_statement" => {
            if lua_require(n, src) {
                return Role::Import;
            }
            lua_assignment(n, src, "")
        }
        _ => Role::Anon,
    }
}

/// `M.name = function ... end` is the function `M.name`; other assignments are keyed by their targets.
fn lua_assignment<'t>(a: Node<'t>, src: &[u8], local: &str) -> Role<'t> {
    let Some(vars) = a.named_child(0).filter(|v| v.kind() == "variable_list") else { return Role::Anon };
    let names = text(vars, src).split_whitespace().collect::<Vec<_>>().join("");
    let is_fn = a.named_child(1).and_then(|e| e.named_child(0)).is_some_and(|v| v.kind() == "function_definition");
    if is_fn { Role::Entity(format!("function {names}")) } else { Role::Entity(format!("{local}var {names}")) }
}

fn ruby<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" => Role::Trivia,
        "call"
            if matches!(field(n, "method", src), Some("require" | "require_relative"))
                && n.child_by_field_name("receiver").is_none() =>
        {
            Role::Import
        }
        "method" => named(n, "name", "def", src),
        "singleton_method" => match (field(n, "object", src), field(n, "name", src)) {
            (Some(o), Some(m)) => Role::Entity(format!("def {o}.{m}")),
            _ => Role::Anon,
        },
        "class" | "module" | "singleton_class" => {
            let name = field(n, "name", src).or_else(|| field(n, "value", src)).unwrap_or("");
            container(format!("{} {name}", n.kind()), n.child_by_field_name("body").or_else(|| body_statement(n)))
        }
        _ => Role::Anon,
    }
}

fn body_statement(n: Node) -> Option<Node> {
    (0..n.named_child_count()).filter_map(|i| n.named_child(i)).find(|c| c.kind() == "body_statement")
}

/// JSON: the document's object and every object value are merged key by key.
fn json<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" => Role::Trivia,
        "object" => container("{}".into(), Some(n)),
        "pair" => {
            let key = field(n, "key", src).unwrap_or("").to_string();
            match n.child_by_field_name("value") {
                Some(v) if v.kind() == "object" => container(key, Some(v)),
                _ => Role::Entity(key),
            }
        }
        _ => Role::Anon,
    }
}

/// TOML: tables (`[x]`, `[[x]]`, repeated ones in order) merged key by key, and their keys.
fn toml<'t>(n: Node<'t>, src: &[u8]) -> Role<'t> {
    match n.kind() {
        "comment" => Role::Trivia,
        "table" | "table_array_element" => {
            let name = n.named_child(0).map(|k| text(k, src)).unwrap_or("");
            let key = if n.kind() == "table" { format!("[{name}]") } else { format!("[[{name}]]") };
            let has_pairs = (0..n.named_child_count()).filter_map(|i| n.named_child(i)).any(|c| c.kind() == "pair");
            if has_pairs { Role::Container(key, n) } else { Role::Entity(key) }
        }
        "pair" => match n.named_child(0) {
            Some(k) => Role::Entity(text(k, src).to_string()),
            None => Role::Anon,
        },
        _ => Role::Anon,
    }
}
