//! Cooking (feature `cook`): prepares the assets for the finished game, as
//! `quasar-cook` does, and shows what became of them.
//!
//! Actions:
//!
//! - `assets.cook {check?, rebuild?, wait?}` brings the output that
//!   `cook.toml` names up to date. With `check` it only looks for mistakes.
//!   They are listed with those of the code.
//! - `assets.why {path}` says what is done with an asset, and why.
//! - `assets.cook_settings` writes a `cook.toml` to start from.
//!
//! In a project with a `cook.toml`, `build.game` cooks the assets of the
//! finished game too. A game with processors of its own puts its cooker in
//! [`Context::cooker`](crate::cli::Context::cooker).
use super::schema;
use crate::code::build::{BuildError, Cargo, CargoCheck, MakeAssets};
use crate::code::workspace::Problem;
use crate::code::{Diagnostic, Pos, Severity, workspace};
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::{ActionInfo, ActionRequest, Editor, Project};
use quasar_cook::{CookOptions, CookReport, CookSettings, CookState, CookedFile, Cooker};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The cooker of the game, as an extension of its editor.
#[derive(Clone)]
pub struct GameCooker(pub Arc<Cooker>);

/// What became of the assets the last time.
#[derive(Clone, Default)]
struct Last(Arc<Mutex<Option<Arc<CookReport>>>>);

impl Last {
    fn get(&self) -> Option<Arc<CookReport>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn set(&self, report: Arc<CookReport>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
        CHANGES.fetch_add(1, Ordering::Relaxed);
    }
}

static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Goes up with each new report.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

/// A `cook.toml` to start from.
const START: &str = "\
# How `quasar-cook` prepares the assets for the finished game:
# https://hunglo2020.github.io/Quasar/cooking/
# The output is made again from the assets: keep it out of git.
assets = \"assets\"
output = \"cooked\"

# Later rules win. This one keeps what only makers need out of the game.
[[rule]]
files = [\"**/*.blend\", \"**/*.psd\", \"**/*.md\"]
leave_out = true

# [[rule]]
# files = \"sprites/**\"
# texture = { use = \"color\", packing = \"bc7\" }
";

#[derive(Clone, Copy, Default)]
struct How {
    check: bool,
    rebuild: bool,
}

fn cook(
    cooker: &Cooker,
    settings: &CookSettings,
    how: How,
    cargo: &Cargo,
) -> Result<CookReport, String> {
    let stop = AtomicBool::new(false);
    let on_file = |done: usize, all: usize, path: &str| {
        cargo.tell(format!("{done} of {all}, {path}"));
        stop.fetch_or(cargo.is_stopped(), Ordering::Relaxed);
    };
    let options = CookOptions {
        rebuild: how.rebuild,
        on_file: Some(&on_file),
        cancel: Some(&stop),
        only_check: how.check,
        ..CookOptions::default()
    };
    cooker.cook(settings, &options)
}

/// The mistakes, as problems of the files.
fn problems(settings: &CookSettings, report: &CookReport) -> Vec<Problem> {
    let folder = settings.project.join(&settings.assets);
    let of_file = |file: &CookedFile| {
        let path = folder.join(&file.path);
        let error = file.error.clone().unwrap_or_default();
        let problem = |text: &str| {
            let (line, message) = match text.strip_prefix("line ").and_then(|t| t.split_once(": "))
            {
                Some((line, rest)) => (line.parse().unwrap_or(1), rest),
                None => (1usize, text),
            };
            let at = Pos::new(line.max(1) - 1, 0);
            Problem {
                path: path.clone(),
                diagnostic: Diagnostic {
                    start: at,
                    end: at,
                    severity: Severity::Error,
                    message: message.to_owned(),
                    source: "cargo".into(),
                },
            }
        };
        error.lines().map(problem).collect::<Vec<_>>()
    };
    report.failed().flat_map(of_file).collect()
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{:.0} kB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

fn summary(report: &CookReport) -> String {
    let failed = report.count(CookState::Failed);
    if failed > 0 {
        let s = if failed == 1 { "" } else { "s" };
        return format!("{failed} asset{s} with mistakes; the output stays as it was");
    }
    let (from, to) = report.bytes();
    let made = report.count(CookState::Made);
    format!(
        "{} assets, {made} made now: {} became {} ({:.2} s)",
        report.files.len(),
        size(from),
        size(to),
        report.took.as_secs_f32()
    )
}

fn cooker(editor: &Editor) -> Arc<Cooker> {
    let own = editor.extension::<GameCooker>();
    own.map_or_else(|| Arc::new(Cooker::new()), |own| own.0.clone())
}

fn settings(editor: &Editor) -> Result<CookSettings, String> {
    let root = editor.project_root();
    CookSettings::load(root.ok_or("the editor is not in a project")?)
}

fn cook_action(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let flag = |name: &str| args[name].as_bool().unwrap_or(false);
    let how = How {
        check: flag("check"),
        rebuild: flag("rebuild"),
    };
    editor.perform(ActionRequest::new("editor.save", json!({})))?;
    let (settings, cooker) = (settings(editor)?, cooker(editor));
    let last = editor.extension::<Last>().cloned().unwrap_or_default();
    let answer = last.clone();
    let job = CargoCheck::spawn("cooking", move |cargo| {
        match cook(&cooker, &settings, how, cargo) {
            Ok(report) => {
                let result = (problems(&settings, &report), summary(&report));
                last.set(Arc::new(report));
                result
            }
            Err(e) => (Vec::new(), format!("cooking: {e}")),
        }
    });
    let ws = workspace(editor);
    if !flag("wait") {
        ws.build = Some(job);
        ws.build_status = "cooking...".into();
        ws.touch();
        return Ok(Value::Null);
    }
    let (problems, summary) = job.wait();
    let failed: Vec<_> = problems
        .iter()
        .map(|p| format!("{}: {}", p.path.display(), p.diagnostic.message))
        .collect();
    ws.set_problems(problems, "cargo");
    ws.build_status = summary.clone();
    ws.touch();
    if summary.starts_with("cooking: ") {
        return Err(summary);
    }
    let report = answer.get();
    let files = report
        .iter()
        .flat_map(|r| &r.files)
        .map(|f| json!({"path": f.path, "from": f.source_bytes, "to": f.bytes, "notes": f.notes}));
    Ok(json!({"summary": summary, "problems": failed, "files": files.collect::<Vec<_>>()}))
}

fn why(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = args["path"].as_str().ok_or("give the 'path' of an asset")?;
    let text = cooker(editor).explain(&settings(editor)?, path)?;
    // The panel shows the one that was asked about.
    let shown = json!({ "path": path, "text": text });
    editor.state_mut().tools.insert("cooking".into(), shown);
    Ok(json!(text))
}

fn write_settings(editor: &mut Editor, _: &Value) -> Result<Value, String> {
    let root = editor.project_root();
    let root = root.ok_or("the editor is not in a project")?.to_path_buf();
    let path = root.join(quasar_cook::SETTINGS_FILE);
    if path.exists() {
        return Err("there is a cook.toml already".into());
    }
    let assets = Project::load(&root)?.assets.display().to_string();
    let text = START.replace("\"assets\"", &json!(assets.replace('\\', "/")).to_string());
    crate::docs::save(&path, text.as_bytes())?;
    let args = json!({ "path": quasar_cook::SETTINGS_FILE });
    editor.perform(ActionRequest::new("code.open", args))
}

/// How the finished game gets its assets.
fn make_assets(editor: &Editor) -> MakeAssets {
    let cooker = cooker(editor);
    let last = editor.extension::<Last>().cloned().unwrap_or_default();
    Arc::new(move |project: &Project, out: &Path, cargo: &Cargo| {
        let mut settings = CookSettings::load(&project.root)?;
        if settings.assets != project.assets {
            let (own, theirs) = (settings.assets.display(), project.assets.display());
            let why = format!("cook.toml has the assets in {own}, and quasar.toml in {theirs}");
            return Err(why.into());
        }
        // A bundle has a name of its own, and a folder is where the game
        // looks for its assets.
        let name: PathBuf = match settings.is_bundle() {
            true => settings.output.file_name().unwrap_or_default().into(),
            false => project.assets.clone(),
        };
        settings.output = std::path::absolute(out.join(name)).map_err(|e| e.to_string())?;
        let report = cook(&cooker, &settings, How::default(), cargo)?;
        let problems = problems(&settings, &report);
        let done = (
            report.files.iter().map(|f| f.outputs.len()).sum(),
            report.bytes().1,
        );
        let message = summary(&report);
        last.set(Arc::new(report));
        if problems.is_empty() {
            Ok(done)
        } else {
            Err(BuildError { message, problems })
        }
    })
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let Some(root) = editor.project_root() else {
        return vec![PanelItem::text("Open a project to cook its assets.")];
    };
    let button = |label: &str, action: &str, args: Value| {
        PanelItem::button(label, ActionRequest::new(action, args))
    };
    let has_settings = root.join(quasar_cook::SETTINGS_FILE).exists();
    let settings = match has_settings {
        true => button(
            "Settings",
            "code.open",
            json!({ "path": quasar_cook::SETTINGS_FILE }),
        ),
        false => button("Write cook.toml", "assets.cook_settings", json!({})),
    };
    let mut items = vec![PanelItem::Row(vec![
        button("Cook", "assets.cook", json!({})),
        button("Look for mistakes", "assets.cook", json!({ "check": true })),
        settings,
    ])];
    if !has_settings {
        items.push(PanelItem::text(
            "Without a cook.toml the finished game gets the assets as they are.",
        ));
    }
    let Some(report) = editor.extension::<Last>().and_then(Last::get) else {
        return items;
    };
    items.push(PanelItem::text(summary(&report)));
    let shown = editor.state().tools.get("cooking");
    let shown = shown.map(|s| (s["path"].as_str(), s["text"].as_str().unwrap_or_default()));
    // Mistakes first, then what is largest.
    let mut files: Vec<_> = report.files.iter().collect();
    files.sort_by_key(|f| (f.error.is_none(), std::cmp::Reverse(f.bytes)));
    const MOST: usize = 200;
    for file in files.iter().take(MOST) {
        let sizes = match file.state {
            CookState::Failed => "has a mistake".to_owned(),
            CookState::LeftOut => format!("{}, left out", size(file.source_bytes)),
            CookState::Copied => format!("{}, copied", size(file.source_bytes)),
            _ => format!("{} -> {}", size(file.source_bytes), size(file.bytes)),
        };
        let is_shown = shown.is_some_and(|(path, _)| path == Some(&*file.path));
        items.push(PanelItem::toggle(
            format!("{}   {sizes}", file.path),
            is_shown,
            ActionRequest::new("assets.why", json!({ "path": file.path })),
        ));
        let error = file.error.iter().flat_map(|e| e.lines());
        items.extend(error.map(PanelItem::text));
        if is_shown {
            let text = shown.map_or("", |(_, text)| text);
            for line in text.lines() {
                let line = line.trim();
                // The path is on the button already.
                let own = format!("{}: ", file.path);
                match line.strip_prefix(&own).unwrap_or(line) {
                    line if line.ends_with("(default)") => {}
                    "settings:" => {
                        let is_usual = !text.contains("  (rule ");
                        let what = if is_usual {
                            "settings: as usual"
                        } else {
                            "settings:"
                        };
                        items.push(PanelItem::text(what));
                    }
                    line => items.push(PanelItem::text(line)),
                }
            }
        }
    }
    if files.len() > MOST {
        items.push(PanelItem::text(format!(
            "and {} smaller ones",
            files.len() - MOST
        )));
    }
    items
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct CookingPlugin;

impl EditorPlugin for CookingPlugin {
    fn name(&self) -> &str {
        "cooking"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.set_extension(Last::default());
        editor.set_extension(make_assets(editor));
        editor.register_action(
            ActionInfo::new(
                "assets.cook",
                "Prepares the assets for the finished game, as cook.toml says: packed textures, models that load fast, checked shaders. Only what changed is made again. Runs in the background; wait=true waits and returns the sizes, notes and mistakes.",
                schema(
                    json!({}),
                    json!({
                        "check": {"type": "boolean", "description": "only look for mistakes, and leave the output as it is"},
                        "rebuild": {"type": "boolean", "description": "make everything again"},
                        "wait": {"type": "boolean"},
                    }),
                    &[],
                ),
                false,
            ),
            cook_action,
        )?;
        editor.register_action(
            ActionInfo::new(
                "assets.why",
                "Says what cooking does with an asset, with which settings, and which rule of cook.toml they are from.",
                schema(json!({}), json!({"path": {"type": "string"}}), &["path"]),
                false,
            ),
            why,
        )?;
        editor.register_action(
            ActionInfo::new(
                "assets.cook_settings",
                "Writes a cook.toml to start from. With it, building the finished game cooks the assets.",
                json!({"type": "object"}),
                false,
            ),
            write_settings,
        )?;
        editor.add_panel(Panel::new("Cooking", panel));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_scene::Scene;

    fn editor(files: &[(&str, &str)]) -> (tempfile::TempDir, Editor) {
        let dir = tempfile::tempdir().unwrap();
        let toml = "name = \"x\"\nmain_scene = \"scenes/a.scene.json\"\nassets = \"assets\"\n";
        for (path, text) in [("quasar.toml", toml), ("cook.toml", "")]
            .iter()
            .chain(files)
        {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let context = crate::cli::Context {
            project: Some(Project::load(dir.path()).unwrap()),
            ..Default::default()
        };
        let editor = context.editor(Scene::new("a"), None).unwrap();
        (dir, editor)
    }

    #[test]
    fn mistakes_are_problems_of_their_files() {
        let good = "fn surface(in: SurfaceInput, out: ptr<function, Surface>) {\n}\n";
        let bad = good.replace("}", "let x = nothing;\n}");
        let (dir, mut editor) = editor(&[("assets/a.wgsl", &bad), ("assets/b.txt", "b")]);
        let cook = |editor: &mut Editor, args: Value| {
            let answer = editor.perform(ActionRequest::new("assets.cook", args));
            answer.unwrap()
        };
        let answer = cook(&mut editor, json!({"wait": true}));
        assert_eq!(answer["problems"].as_array().unwrap().len(), 1, "{answer}");
        assert!(!dir.path().join("cooked").exists());
        let problem = workspace(&mut editor).problems[0].clone();
        assert!(problem.path.ends_with("assets/a.wgsl"));
        assert_eq!(problem.diagnostic.start.line, 1);
        // So does the finished game.
        let project = Project::load(dir.path()).unwrap();
        let make = make_assets(&editor);
        let out = dir.path().join("dist");
        let error = make(&project, &out, &Cargo::default()).unwrap_err();
        assert_eq!(error.problems.len(), 1);

        std::fs::write(dir.path().join("assets/a.wgsl"), good).unwrap();
        cook(&mut editor, json!({"wait": true, "check": true}));
        assert!(workspace(&mut editor).problems.is_empty());
        assert!(!dir.path().join("cooked").exists());
        cook(&mut editor, json!({"wait": true}));
        assert!(dir.path().join("cooked/b.txt").exists());
        let (files, _) = make(&project, &out, &Cargo::default()).unwrap();
        assert_eq!(files, 2);
        assert!(out.join("assets/b.txt").exists());
        // A bundle has its own name.
        std::fs::write(dir.path().join("cook.toml"), "output = \"x.qbundle\"").unwrap();
        make(&project, &out, &Cargo::default()).unwrap();
        assert!(out.join("x.qbundle").is_file());

        let why = json!({"path": "a.wgsl"});
        let why = editor.perform(ActionRequest::new("assets.why", why));
        assert!(why.unwrap().as_str().unwrap().contains("processor shader"));
        let texts = format!("{:?}", panel(&editor));
        assert!(
            texts.contains("version 1") && texts.contains("a.wgsl"),
            "{texts}"
        );
    }
}
