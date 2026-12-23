//! Pictures of the window without a window.
use super::*;

/// Renders the workbench for `editor` offscreen to a PNG.
pub fn workbench_screenshot(
    editor: &Editor,
    size: (u32, u32),
    path: &std::path::Path,
    content: &ViewportContent,
) -> Result<(), String> {
    let mut bench = Workbench::default();
    let (measure, _) = editor_text()?;
    let rect = quasar_ui::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    bench.prepare(editor, rect, 1.0, &measure);
    render_workbench(&mut bench, editor, size, 1.0, path, content)
}

/// Renders a workbench as it stands (menus open, a drag under way) for
/// `editor` offscreen to a PNG. Drive it with [`Workbench::update`] at
/// `size` first (divided by `zoom`, how much larger than usual to draw it).
pub fn render_workbench(
    bench: &mut Workbench,
    editor: &Editor,
    size: (u32, u32),
    zoom: f32,
    path: &std::path::Path,
    content: &ViewportContent,
) -> Result<(), String> {
    let gpu = Gpu::headless().map_err(|e| e.to_string())?;
    let target =
        quasar_frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
    let (measure, text) = editor_text()?;
    let mut view = WorkbenchView::new(&gpu, Some(text)).map_err(|e| e.to_string())?;
    bench.code_mut().cell = view.set_zoom(zoom)?;
    let rect = units((0.0, 0.0), size, zoom);
    bench.prepare(editor, rect, 1.0, &measure);
    view.still = true;
    view.set_content(&gpu, content).map_err(|e| e.to_string())?;
    let report = target
        .render(&gpu, |gpu, t| view.commands(gpu, t, bench, editor))
        .map_err(|e| e.to_string())?;
    let image = quasar_frame::Image::new(size.0, size.1, report.rgba).map_err(|e| e.to_string())?;
    image.write_png(path).map_err(|e| e.to_string())?;
    view.release(&gpu).map_err(|e| e.to_string())?;
    drop(view);
    target.release(&gpu).map_err(|e| e.to_string())?;
    gpu.wait().map_err(|e| e.to_string())
}

/// A screenshot hook for [`Editor`]: renders the workbench offscreen
/// (headless GPU) as the window would show it.
pub fn offscreen_hook(content: ViewportContent) -> crate::editor::ScreenshotHook {
    Box::new(
        move |editor: &Editor, path: &std::path::Path, size: (u32, u32)| {
            workbench_screenshot(editor, size, path, &content)
        },
    )
}
