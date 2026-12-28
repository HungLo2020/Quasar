//! Shaders of materials in the code editor: the viewport shows them while they
//! change, and their mistakes are problems like those of other code.
use super::view::Diagnostic;
use super::workspace::{CodeWorkspace, Problem};
use quasar_assets::drafts;
use quasar_document::Pos;
use quasar_lsp::Severity;
use quasar_render_3d::MaterialShader;
use quasar_syntax::Language;
use std::path::Path;

/// Problems from here are marked with this.
const SOURCE: &str = "shader";

/// Looks at the text of the file again if it is a shader.
pub fn text_changed(ws: &mut CodeWorkspace, i: usize) {
    let file = &ws.files[i];
    if file.language() != Language::WGSL {
        return;
    }
    let path = file.path.clone();
    let text = file.document().text();
    let draft = file.is_dirty().then(|| text.clone().into_bytes());
    drafts::set(&path, draft);
    // The game may have shaders of another kind.
    let is_for_materials = ["SurfaceInput", "ShapeInput"].map(|t| text.contains(t));
    let wrong = is_for_materials
        .contains(&true)
        .then(|| MaterialShader::new(&text).err());
    let problems = wrong.flatten().into_iter().map(|e| {
        let line = e.line.unwrap_or(1).max(1) as usize - 1;
        let line = line.min(file.document().line_count().saturating_sub(1));
        Problem {
            path: path.clone(),
            diagnostic: Diagnostic {
                start: Pos::new(line, 0),
                end: Pos::new(line, file.document().line_len(line)),
                severity: Severity::Error,
                message: e.message,
                source: SOURCE.into(),
            },
        }
    });
    let problems: Vec<_> = problems.collect();
    let own = |p: &Problem| p.path == path && p.diagnostic.source == SOURCE;
    if problems.is_empty() && !ws.problems.iter().any(own) {
        return;
    }
    ws.problems.retain(|p| !own(p));
    ws.set_problems(problems, "__none__");
}

/// The file at `path` is as it is on the disk again.
pub fn closed(path: &Path) {
    if Language::for_path(path) == Language::WGSL {
        drafts::set(path, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::CodeCommand;
    use quasar_assets::AssetFiles;
    use quasar_document::TextCommand;

    #[test]
    fn the_viewport_and_the_problems_follow_the_text() {
        let folder = tempfile::tempdir().unwrap();
        let fine = "fn surface(in: SurfaceInput, out: ptr<function, Surface>) {\n}\n";
        std::fs::write(folder.path().join("a.wgsl"), fine).unwrap();
        // One that is for something else.
        std::fs::write(folder.path().join("b.wgsl"), "fn main() { nothing; }").unwrap();
        let assets = AssetFiles::folder(folder.path());
        let mut ws = CodeWorkspace::new(folder.path());
        ws.open("b.wgsl").unwrap();
        let i = ws.open("a.wgsl").unwrap();
        assert_eq!(ws.error_count(), (0, 0));
        let write = |ws: &mut CodeWorkspace, text: &str| {
            ws.files[i].go_to(Pos::new(1, 0));
            let text = text.to_owned();
            ws.edit(i, CodeCommand::Text(TextCommand::Type { text }));
        };
        write(&mut ws, "out.colour = vec3<f32>(1.0);\n");
        assert_eq!(ws.error_count(), (1, 0));
        let wrong = &ws.files[i].diagnostics[0];
        assert_eq!((wrong.start.line, wrong.source.as_str()), (1, SOURCE));
        assert!(assets.read_text("a.wgsl").unwrap().contains("colour"));
        ws.edit(i, CodeCommand::Text(TextCommand::Undo));
        assert_eq!(ws.error_count(), (0, 0));
        write(&mut ws, "out.metal = 1.0;\n");
        assert!(assets.read_text("a.wgsl").unwrap().contains("metal"));
        ws.close(i, true).unwrap();
        assert_eq!(assets.read_text("a.wgsl").unwrap(), fine);
    }
}
