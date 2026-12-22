use quasar_document::{EditorOptions, Rope};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The languages this crate colours by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Builtin {
    Plain,
    Rust,
    Toml,
    Json,
    Wgsl,
    Markdown,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Builtin(Builtin),
    #[cfg(feature = "grammars")]
    Grammar(u16),
}

/// A language to colour. Rust, TOML, JSON, WGSL and Markdown are built in;
/// feature `grammars` adds about 200 more.
///
/// It is stored by name (`"Rust"`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Language(pub(crate) Kind);

/// No language has this name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownLanguage(pub String);

impl std::fmt::Display for UnknownLanguage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no language is called {:?}", self.0)
    }
}

impl std::error::Error for UnknownLanguage {}

const BUILTIN: [Language; 6] = [
    Language::PLAIN,
    Language::RUST,
    Language::TOML,
    Language::JSON,
    Language::WGSL,
    Language::MARKDOWN,
];

impl Default for Language {
    fn default() -> Self {
        Self::PLAIN
    }
}

impl std::fmt::Debug for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Language({})", self.name())
    }
}

impl From<Language> for String {
    fn from(language: Language) -> Self {
        language.name().to_owned()
    }
}

impl TryFrom<String> for Language {
    type Error = UnknownLanguage;
    fn try_from(name: String) -> Result<Self, UnknownLanguage> {
        Self::by_name(&name).ok_or(UnknownLanguage(name))
    }
}

impl Language {
    pub const PLAIN: Self = Self(Kind::Builtin(Builtin::Plain));
    pub const RUST: Self = Self(Kind::Builtin(Builtin::Rust));
    pub const TOML: Self = Self(Kind::Builtin(Builtin::Toml));
    pub const JSON: Self = Self(Kind::Builtin(Builtin::Json));
    pub const WGSL: Self = Self(Kind::Builtin(Builtin::Wgsl));
    pub const MARKDOWN: Self = Self(Kind::Builtin(Builtin::Markdown));

    /// Every language there is, sorted by name, for a list to pick from.
    pub fn all() -> Vec<Self> {
        let mut all = BUILTIN.to_vec();
        #[cfg(feature = "grammars")]
        all.extend(crate::grammars::all().filter(|g| {
            !BUILTIN
                .iter()
                .any(|b| b.name().eq_ignore_ascii_case(g.name()))
        }));
        all.sort_by_key(|l| l.name().to_lowercase());
        all
    }

    /// The language with this name, whatever its case.
    pub fn by_name(name: &str) -> Option<Self> {
        let builtin = BUILTIN.iter().find(|l| l.name().eq_ignore_ascii_case(name));
        #[cfg(feature = "grammars")]
        let found = builtin.copied().or_else(|| crate::grammars::by_name(name));
        #[cfg(not(feature = "grammars"))]
        let found = builtin.copied();
        found
    }

    /// The language of a file by its name; plain text when unknown.
    pub fn for_path(path: &Path) -> Self {
        Self::known_path(path).unwrap_or(Self::PLAIN)
    }

    /// The language of a file by its name, else by its first line (`#!`).
    pub fn detect(path: Option<&Path>, text: &Rope) -> Self {
        if let Some(language) = path.and_then(Self::known_path) {
            return language;
        }
        #[cfg(feature = "grammars")]
        if let Some(language) = crate::grammars::by_first_line(&first_line(text)) {
            return language;
        }
        let _ = text;
        Self::PLAIN
    }

    fn known_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        match extension.to_ascii_lowercase().as_str() {
            "rs" => return Some(Self::RUST),
            "toml" => return Some(Self::TOML),
            "json" | "jsonc" | "tmj" | "tsj" => return Some(Self::JSON),
            "wgsl" => return Some(Self::WGSL),
            "md" | "markdown" => return Some(Self::MARKDOWN),
            "txt" => return Some(Self::PLAIN),
            _ => {}
        }
        if name == "Cargo.lock" {
            return Some(Self::TOML);
        }
        #[cfg(feature = "grammars")]
        return crate::grammars::by_file(name, extension);
        #[cfg(not(feature = "grammars"))]
        None
    }

    pub fn name(self) -> &'static str {
        match self.0 {
            Kind::Builtin(Builtin::Plain) => "Plain text",
            Kind::Builtin(Builtin::Rust) => "Rust",
            Kind::Builtin(Builtin::Toml) => "TOML",
            Kind::Builtin(Builtin::Json) => "JSON",
            Kind::Builtin(Builtin::Wgsl) => "WGSL",
            Kind::Builtin(Builtin::Markdown) => "Markdown",
            #[cfg(feature = "grammars")]
            Kind::Grammar(i) => crate::grammars::name(i),
        }
    }

    /// What starts a comment to the end of the line.
    pub fn line_comment(self) -> Option<&'static str> {
        Some(match self.name() {
            "Rust" | "WGSL" | "C" | "C++" | "C#" | "D" | "Dart" | "Go" | "Groovy" | "Java"
            | "JavaScript" | "JavaScript (Babel)" | "Kotlin" | "Less" | "Objective-C"
            | "Objective-C++" | "PHP" | "Protocol Buffer" | "SCSS" | "Scala" | "Sass" | "Swift"
            | "TypeScript" | "TypeScriptReact" | "Zig" | "GLSL" | "HLSL" | "Solidity" | "V" => "//",
            "TOML"
            | "Python"
            | "Ruby"
            | "Perl"
            | "YAML"
            | "Makefile"
            | "Dockerfile"
            | "Dockerfile (with bash)"
            | "CMake"
            | "Bourne Again Shell (bash)"
            | "Nix"
            | "R"
            | "Elixir"
            | "Julia"
            | "GraphQL"
            | "PowerShell"
            | "Fish"
            | "Terraform"
            | "Tcl"
            | "Crystal"
            | "Nim"
            | "Git Config"
            | "Git Ignore"
            | "DotENV"
            | "nginx"
            | "Ninja"
            | "GDScript"
            | "Shell-Unix-Generic" => "#",
            "Lua" | "SQL" | "Haskell" | "Elm" | "Ada" | "VHDL" | "PureScript" => "--",
            "LaTeX" | "TeX" | "Erlang" | "MATLAB" | "Prolog" => "%",
            "Lisp" | "Clojure" | "INI" | "Assembly (x86_64)" | "Assembly (ARM)" | "Racket"
            | "Scheme" => ";",
            _ => return None,
        })
    }

    /// How typing works in this language: its comments, and what it
    /// usually indents with.
    pub fn editor_options(self) -> EditorOptions {
        let name = self.name();
        let two = matches!(
            name,
            "YAML" | "HTML" | "XML" | "CSS" | "SCSS" | "Less" | "Ruby" | "Nix" | "Lua" | "Elixir"
        );
        EditorOptions {
            indent: if two { 2 } else { 4 },
            tabs: matches!(name, "Go" | "Makefile"),
            indent_after_colon: matches!(name, "Python" | "GDScript" | "Nim" | "YAML"),
            line_comment: self.line_comment().map(str::to_owned),
            ..EditorOptions::default()
        }
    }
}

/// The start of the first line: a minified file's can be very long.
#[cfg(feature = "grammars")]
fn first_line(text: &Rope) -> String {
    text.chars().take(1024).take_while(|c| *c != '\n').collect()
}
