//! The data-driven language table for the lightweight highlighter. Extensions,
//! comment markers, string delimiters and keywords live here; the lexer in
//! `syntax.rs` knows nothing about any one language except shell heredocs.

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Lang {
    pub(crate) name: &'static str,
    /// File extensions without the dot (lowercase).
    pub(crate) exts: &'static [&'static str],
    /// Extra exact file names, e.g. `Makefile`.
    pub(crate) names: &'static [&'static str],
    pub(crate) line_comments: &'static [&'static str],
    pub(crate) block_comment: Option<(&'static str, &'static str)>,
    /// String openers, longest first (`"""` before `"`).
    pub(crate) strings: &'static [&'static str],
    /// Space-separated keywords, matched as whole tokens.
    pub(crate) keywords: &'static str,
    pub(crate) heredoc: bool,
    /// A TOML-like `[table]` header gets the heading color.
    pub(crate) table_header: bool,
}

const PY_TYPES: &str = "def class import from as lambda pass raise del global nonlocal with is not and or async await yield try except finally assert match case";
const SHELL_TYPES: &str = "then fi done esac function local export readonly declare case do in select until";
const SQL_TYPES: &str = "select from where insert into values update set delete create table alter drop index view join inner left right outer on group by order having limit offset distinct union all as and or not null like between exists primary key foreign references default begin commit rollback";
const LITERALS: &str = "true false null None True False nil undefined";

const RUST_KW: &str = "fn pub mod use impl struct enum trait type const static let mut match if else for while loop return break continue async await move ref where unsafe extern crate super self as in dyn macro_rules";
const JS_KW: &str = "if else for while do switch case default return break continue try catch finally throw new delete typeof instanceof in of async await yield function class extends implements interface type enum import export from as const let var static public private protected this super";
const GO_KW: &str = "if else for range switch case default return break continue goto fallthrough go defer select chan func var const type struct interface map package import";
const JAVA_KW: &str = "if else for while do switch case default return break continue try catch finally throw throws new instanceof class interface enum record extends implements public private protected static final abstract void package import this super synchronized";
const SWIFT_KW: &str = "if else for while repeat switch case default return break continue guard defer throw throws try catch class struct enum protocol extension func let var init deinit import public private fileprivate internal static final self Self in as is";
const C_KW: &str = "if else for while do switch case default return break continue goto struct union enum typedef static const extern volatile register sizeof class namespace template typename public private protected virtual override new delete try catch throw using auto constexpr nullptr this";
const TOML_KW: &str = "";
const CSS_KW: &str = "important media keyframes import supports layer font-face";

pub(crate) static LANGS: &[Lang] = &[
    Lang {
        name: "rust",
        exts: &["rs"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"", "'"],
        keywords: RUST_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "python",
        exts: &["py", "pyi"],
        names: &[],
        line_comments: &["#"],
        block_comment: None,
        strings: &["\"\"\"", "'''", "\"", "'"],
        keywords: PY_TYPES,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "javascript",
        exts: &["js", "jsx", "mjs", "cjs", "ts", "tsx"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["`", "\"", "'"],
        keywords: JS_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "go",
        exts: &["go"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["`", "\"", "'"],
        keywords: GO_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "java",
        exts: &["java", "kt", "kts", "scala", "groovy"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"\"\"", "\"", "'"],
        keywords: JAVA_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "c",
        exts: &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "cs", "m", "mm", "zig", "proto"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"\"\"", "\"", "'"],
        keywords: C_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "swift",
        exts: &["swift"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"\"\"", "\"", "'"],
        keywords: SWIFT_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "json",
        exts: &["json", "jsonc", "json5"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"", "'"],
        keywords: "",
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "toml",
        exts: &["toml", "ini", "conf", "cfg"],
        names: &[],
        line_comments: &["#"],
        block_comment: None,
        strings: &["\"\"\"", "'''", "\"", "'"],
        keywords: TOML_KW,
        heredoc: false,
        table_header: true,
    },
    Lang {
        name: "yaml",
        exts: &["yaml", "yml"],
        names: &[],
        line_comments: &["#"],
        block_comment: None,
        strings: &["\"", "'"],
        keywords: "",
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "shell",
        exts: &["sh", "bash", "zsh", "fish", "ksh"],
        names: &[".bashrc", ".zshrc", ".profile"],
        line_comments: &["#"],
        block_comment: None,
        strings: &["\"", "'"],
        keywords: SHELL_TYPES,
        heredoc: true,
        table_header: false,
    },
    Lang {
        name: "sql",
        exts: &["sql"],
        names: &[],
        line_comments: &["--"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"", "'"],
        keywords: SQL_TYPES,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "css",
        exts: &["css", "scss", "sass", "less"],
        names: &[],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        strings: &["\"", "'"],
        keywords: CSS_KW,
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "ruby",
        exts: &["rb", "rake", "gemspec"],
        names: &["Rakefile", "Gemfile"],
        line_comments: &["#"],
        block_comment: None,
        strings: &["\"", "'"],
        keywords: PY_TYPES,
        heredoc: true,
        table_header: false,
    },
    Lang {
        name: "lua",
        exts: &["lua"],
        names: &[],
        line_comments: &["--"],
        block_comment: Some(("--[[", "]]")),
        strings: &["[[", "\"", "'"],
        keywords: "if then else elseif end for in while do repeat until return break function local",
        heredoc: false,
        table_header: false,
    },
    Lang {
        name: "markup",
        exts: &["html", "htm", "xml", "svg", "md", "markdown", "vue", "svelte"],
        names: &["Makefile", "Dockerfile"],
        line_comments: &["<!--", "//", "#"],
        block_comment: Some(("<!--", "-->")),
        strings: &["\"", "'"],
        keywords: "",
        heredoc: false,
        table_header: false,
    },
];

/// The language for a file path, by exact name or extension (case-insensitive).
pub(crate) fn for_path(path: &str) -> Option<&'static Lang> {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if let Some(l) = LANGS.iter().find(|l| l.names.iter().any(|n| n.eq_ignore_ascii_case(base))) {
        return Some(l);
    }
    let ext = base.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
    let ext = ext.to_ascii_lowercase();
    LANGS.iter().find(|l| l.exts.contains(&ext.as_str()))
}

/// The language for a markdown fence info string (`rust`, `rs`, `py`, …).
pub(crate) fn for_label(label: &str) -> Option<&'static Lang> {
    let label = label.trim().split([' ', ',', '{']).next().unwrap_or("").to_ascii_lowercase();
    if label.is_empty() {
        return None;
    }
    LANGS.iter().find(|l| l.name == label || l.exts.contains(&label.as_str()))
}

pub(crate) fn is_literal(word: &str) -> bool {
    LITERALS.split_whitespace().any(|w| w == word)
}
