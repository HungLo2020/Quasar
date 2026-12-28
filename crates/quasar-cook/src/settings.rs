//! `cook.toml`: what is cooked, where to, and how.
use quasar_assets::AssetPath;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// The name of the file with the settings.
pub const SETTINGS_FILE: &str = "cook.toml";

/// What the game will run on.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// Linux, Windows and macOS. Their graphics cards read BC textures.
    #[default]
    Desktop,
    /// Any graphics card: textures stay unpacked.
    Any,
}

impl Target {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Any => "any",
        }
    }
}

/// Settings for some files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// Patterns of paths, in which `*` is any part of a name, `?` one
    /// character and `**` any number of folders.
    pub files: Vec<String>,
    /// Don't ship them.
    pub leave_out: Option<bool>,
    /// Ship them as they are.
    pub keep: Option<bool>,
    /// Settings by the names of processors.
    pub settings: Table,
}

/// What is cooked, where to, and how. Paths are relative to the project.
#[derive(Clone, Debug, PartialEq)]
pub struct CookSettings {
    pub project: PathBuf,
    /// The folder with the game's assets.
    pub assets: PathBuf,
    /// Other folders whose JSON files say what pictures are for.
    pub scenes: Vec<PathBuf>,
    /// A folder, or a bundle if it ends in `.qbundle`.
    pub output: PathBuf,
    /// Where results are kept for the next time.
    pub cache: PathBuf,
    pub target: Target,
    /// Compress the bundle once more, with LZ4.
    pub lz4: bool,
    /// Later ones win.
    pub rules: Vec<Rule>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    assets: Option<PathBuf>,
    scenes: Option<Vec<PathBuf>>,
    output: Option<PathBuf>,
    cache: Option<PathBuf>,
    target: Target,
    lz4: Option<bool>,
    rule: Vec<Table>,
}

impl CookSettings {
    /// The settings of a project without a [`SETTINGS_FILE`].
    pub fn new(project: impl Into<PathBuf>) -> Self {
        Self {
            project: project.into(),
            assets: "assets".into(),
            scenes: vec!["scenes".into()],
            output: "cooked".into(),
            cache: ".quasar/cook".into(),
            target: Target::Desktop,
            lz4: true,
            rules: Vec::new(),
        }
    }

    /// Reads [`SETTINGS_FILE`] in the folder `project`, if it is there.
    pub fn load(project: impl Into<PathBuf>) -> Result<Self, String> {
        let project = project.into();
        if !project.is_dir() {
            return Err(format!("no folder {}", project.display()));
        }
        let path = project.join(SETTINGS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(project, &text).map_err(|e| format!("{SETTINGS_FILE}: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::new(project)),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Reads the text of a [`SETTINGS_FILE`].
    pub fn parse(project: impl Into<PathBuf>, text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut settings = Self::new(project);
        let set = |to: &mut PathBuf, from: Option<PathBuf>| *to = from.unwrap_or(to.clone());
        set(&mut settings.assets, file.assets);
        set(&mut settings.output, file.output);
        set(&mut settings.cache, file.cache);
        settings.scenes = file.scenes.unwrap_or(settings.scenes);
        settings.target = file.target;
        settings.lz4 = file.lz4.unwrap_or(settings.lz4);
        for (n, table) in file.rule.into_iter().enumerate() {
            let rule = rule(table).map_err(|e| format!("rule {}: {e}", n + 1))?;
            settings.rules.push(rule);
        }
        Ok(settings)
    }

    pub(crate) fn path(&self, path: &Path) -> PathBuf {
        self.project.join(path)
    }

    /// Whether the output is one file.
    pub fn is_bundle(&self) -> bool {
        self.output.extension().is_some_and(|e| e == "qbundle")
    }

    /// The rules for `path`, counted from 1.
    pub fn rules_for(&self, path: &AssetPath) -> impl Iterator<Item = (usize, &Rule)> {
        let fits = |(_, rule): &(usize, &Rule)| rule.files.iter().any(|p| path.matches(p));
        (1..).zip(&self.rules).filter(fits)
    }

    /// The last rule that sets `flag` for `path`, if it turns it on.
    pub(crate) fn flag(&self, path: &AssetPath, flag: fn(&Rule) -> Option<bool>) -> Option<usize> {
        let set = self
            .rules_for(path)
            .filter_map(|(n, r)| Some((n, flag(r)?)));
        set.last().and_then(|(n, on)| on.then_some(n))
    }

    /// What the rules say about `path` for the processor `name`.
    pub(crate) fn given(&self, path: &AssetPath, name: &str) -> Table {
        let mut all = Table::new();
        for (_, rule) in self.rules_for(path) {
            if let Some(Value::Table(own)) = rule.settings.get(name) {
                all.extend(own.clone());
            }
        }
        all
    }
}

fn rule(mut table: Table) -> Result<Rule, String> {
    let files = match table.remove("files") {
        Some(Value::String(one)) => vec![one],
        Some(Value::Array(all)) => all
            .into_iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or("`files` has to be patterns of paths")?,
        _ => return Err("needs `files`, a pattern of paths".into()),
    };
    let mut flag = |name: &str| match table.remove(name) {
        None => Ok(None),
        Some(Value::Boolean(on)) => Ok(Some(on)),
        Some(_) => Err(format!("`{name}` is true or false")),
    };
    let (leave_out, keep) = (flag("leave_out")?, flag("keep")?);
    if let Some((name, _)) = table.iter().find(|(_, v)| !v.is_table()) {
        return Err(format!("unknown setting `{name}`"));
    }
    Ok(Rule {
        files,
        leave_out,
        keep,
        settings: table,
    })
}
