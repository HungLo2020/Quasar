//! Which server and formatter each language has.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools of one language: its servers, its formatter and how its
/// projects are recognised. [`builtin`](Self::builtin) knows the common
/// ones; a program can read more from its own settings file.
///
/// ```toml
/// name = "Python"
/// extensions = ["py", "pyi"]
/// language-id = "python"
/// servers = [["pyright-langserver", "--stdio"], ["pylsp"]]
/// formatter = ["black", "-q", "-"]
/// roots = ["pyproject.toml"]
/// ```
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct LanguageTools {
    /// The language, named as `quasar-syntax` names it.
    pub name: String,
    /// File extensions, without the dot.
    pub extensions: Vec<String>,
    /// What the protocol calls the language; the name in lower case when
    /// left out.
    pub language_id: Option<String>,
    /// Commands that start a server, best first. The first one that is
    /// installed is used.
    pub servers: Vec<Vec<String>>,
    /// A command that reads a file from its input and writes it formatted.
    /// `${file}` stands for the file's path.
    pub formatter: Option<Vec<String>>,
    /// Files that mark a project's folder.
    pub roots: Vec<String>,
    /// Settings the server asks for.
    pub settings: Value,
    pub initialization_options: Value,
}

/// Name, file extensions, protocol id, servers, formatter, root markers.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
);

const PRETTIER: &str = "prettier --stdin-filepath ${file}";
const CLANG_FORMAT: &str = "clang-format --assume-filename=${file}";
const TYPESCRIPT: &[&str] = &["typescript-language-server --stdio"];
const C_ROOTS: &str = "compile_commands.json CMakeLists.txt Makefile";

const BUILTIN: &[Row] = &[
    (
        "Rust",
        "rs",
        "rust",
        &["rust-analyzer"],
        "rustfmt --edition 2024 --emit stdout",
        "Cargo.toml",
    ),
    (
        "Python",
        "py pyi",
        "python",
        &[
            "pyright-langserver --stdio",
            "basedpyright-langserver --stdio",
            "pylsp",
            "jedi-language-server",
        ],
        "black -q -",
        "pyproject.toml setup.py setup.cfg",
    ),
    (
        "JavaScript",
        "js mjs cjs",
        "javascript",
        TYPESCRIPT,
        PRETTIER,
        "package.json jsconfig.json",
    ),
    (
        "TypeScript",
        "ts mts cts",
        "typescript",
        TYPESCRIPT,
        PRETTIER,
        "package.json tsconfig.json",
    ),
    (
        "TypeScriptReact",
        "tsx",
        "typescriptreact",
        TYPESCRIPT,
        PRETTIER,
        "package.json tsconfig.json",
    ),
    ("C", "c", "c", &["clangd"], CLANG_FORMAT, C_ROOTS),
    (
        "C++",
        "cpp cc cxx hpp hh h",
        "cpp",
        &["clangd"],
        CLANG_FORMAT,
        C_ROOTS,
    ),
    ("Go", "go", "go", &["gopls"], "gofmt", "go.mod"),
    (
        "Bourne Again Shell (bash)",
        "sh bash",
        "shellscript",
        &["bash-language-server start"],
        "shfmt -",
        "",
    ),
    (
        "Lua",
        "lua",
        "lua",
        &["lua-language-server"],
        "stylua -",
        "",
    ),
    (
        "JSON",
        "json jsonc",
        "json",
        &["vscode-json-language-server --stdio"],
        "",
        "",
    ),
    (
        "YAML",
        "yaml yml",
        "yaml",
        &["yaml-language-server --stdio"],
        "",
        "",
    ),
    ("Markdown", "md", "markdown", &["marksman server"], "", ""),
    (
        "Zig",
        "zig",
        "zig",
        &["zls"],
        "zig fmt --stdin",
        "build.zig",
    ),
    (
        "Java",
        "java",
        "java",
        &["jdtls"],
        "",
        "pom.xml build.gradle",
    ),
    ("Ruby", "rb", "ruby", &["solargraph stdio"], "", "Gemfile"),
    (
        "HTML",
        "html htm",
        "html",
        &["vscode-html-language-server --stdio"],
        "",
        "",
    ),
    (
        "CSS",
        "css",
        "css",
        &["vscode-css-language-server --stdio"],
        "",
        "",
    ),
    (
        "TOML",
        "toml",
        "toml",
        &["taplo lsp stdio"],
        "taplo fmt -",
        "",
    ),
    ("WGSL", "wgsl", "wgsl", &["wgsl-analyzer"], "", ""),
    ("Nix", "nix", "nix", &["nil"], "nixfmt", "flake.nix"),
];

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

impl LanguageTools {
    /// The common languages, with tools that are used when installed.
    pub fn builtin() -> Vec<Self> {
        BUILTIN
            .iter()
            .map(|(name, extensions, id, servers, formatter, roots)| Self {
                name: (*name).into(),
                extensions: words(extensions),
                language_id: Some((*id).into()),
                servers: servers.iter().map(|s| words(s)).collect(),
                formatter: Some(words(formatter)).filter(|f| !f.is_empty()),
                roots: words(roots),
                ..Self::default()
            })
            .collect()
    }

    /// The first entry for a file, by its extension, else by the name of
    /// its language.
    pub fn find<'a>(list: &'a [Self], path: &Path, language: &str) -> Option<&'a Self> {
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        list.iter()
            .find(|l| {
                l.extensions
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(extension))
            })
            .or_else(|| list.iter().find(|l| l.name == language))
    }

    /// What the protocol calls the language.
    pub fn id(&self) -> String {
        self.language_id
            .clone()
            .unwrap_or_else(|| self.name.to_lowercase())
    }

    /// The command of the first server that is installed, or what to
    /// install.
    pub fn server(&self) -> Result<Vec<String>, String> {
        for command in &self.servers {
            let Some(program) = command.first() else {
                continue;
            };
            let found = if program == "rust-analyzer" {
                rust_analyzer()
            } else {
                quasar_process::find_program(program)
            };
            if let Some(found) = found {
                let mut command = command.clone();
                command[0] = found.to_string_lossy().into_owned();
                return Ok(command);
            }
        }
        let names: Vec<&str> = self
            .servers
            .iter()
            .filter_map(|c| c.first().map(String::as_str))
            .collect();
        Err(match names[..] {
            [] => format!("there is no language server for {}", self.name),
            ["rust-analyzer"] => "rust-analyzer is not installed; get it with \
                 `rustup component add rust-analyzer`"
                .into(),
            _ => format!(
                "no language server for {} is installed ({})",
                self.name,
                names.join(" or ")
            ),
        })
    }

    /// The formatter's command for a file, when it is installed.
    pub fn formatter_for(&self, file: &Path) -> Option<Vec<String>> {
        let command = self.formatter.as_ref()?;
        quasar_process::find_program(command.first()?)?;
        let file = file.to_string_lossy();
        Some(
            command
                .iter()
                .map(|w| w.replace("${file}", &file))
                .collect(),
        )
    }

    /// The project a file belongs to: `workspace` when it is inside, else
    /// the nearest folder above it with one of the `roots`, else its own.
    pub fn root_for(&self, file: &Path, workspace: &Path) -> PathBuf {
        if file.starts_with(workspace) {
            return workspace.to_path_buf();
        }
        file.ancestors()
            .skip(1)
            .find(|folder| self.roots.iter().any(|marker| folder.join(marker).exists()))
            .or(file.parent())
            .unwrap_or(workspace)
            .to_path_buf()
    }
}

/// rust-analyzer, on the search path or in rustup's toolchain. Rustup puts
/// a stand-in on the path even when the component is missing, so it is
/// tried out.
fn rust_analyzer() -> Option<PathBuf> {
    let output = |program: &Path, args: &[&str]| {
        quasar_process::prepare(std::process::Command::new(program).args(args))
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())
    };
    let works = |path: &PathBuf| output(path, &["--version"]).is_some();
    if let Some(found) = quasar_process::find_program("rust-analyzer").filter(works) {
        return Some(found);
    }
    let rustup = quasar_process::find_program("rustup")?;
    let out = output(&rustup, &["which", "rust-analyzer"])?;
    let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    works(&path).then_some(path)
}
