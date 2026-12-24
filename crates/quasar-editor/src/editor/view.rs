//! The actions that change what the window shows: camera, gizmo, panels.
use super::Editor;
use crate::action::EditorAction;
use crate::state::ViewMode;
use crate::xform::{self, Xform};
use quasar_ui::dock::DockSide;
use serde_json::{Value, json};

impl Editor {
    pub(super) fn view_action(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        match action {
            A::NodeToCamera { ids } => {
                let camera = self.state.camera;
                if camera.mode != ViewMode::ThreeD {
                    return Err("the 2D view looks from nowhere: switch to 3D".into());
                }
                self.transform_edit(ids, |_, _, x, parent| {
                    let there = Xform {
                        translation: camera.eye(),
                        rotation: camera.rotation(),
                        ..parent.then(x)
                    };
                    let scale = x.scale;
                    *x = Xform {
                        scale,
                        ..parent.inside(&there)
                    };
                    Ok(())
                })
            }
            A::CameraSet { camera } => {
                self.state.camera = camera;
                self.bump()
            }
            A::CameraFocus { ids } => {
                let ids = self.ids(ids)?;
                if self.state.camera.mode == crate::ViewMode::TwoD {
                    let extent = crate::flat::extent(self.scene(), &self.assets_root, &ids);
                    let [low, high] = extent.ok_or("nothing to focus on")?;
                    let cam = &mut self.state.camera;
                    cam.target[0] = (low[0] + high[0]) / 2.0;
                    cam.target[1] = (low[1] + high[1]) / 2.0;
                    // The viewport is wider than high.
                    let size = (high[1] - low[1]).max((high[0] - low[0]) / 1.5);
                    cam.height = (size * 1.4).max(4.0);
                    return self.bump();
                }
                let scene = self.live_scene().unwrap_or(self.scene());
                let world = xform::world_transforms_on(scene, &self.bones);
                let all: Vec<&String> = if ids.is_empty() {
                    world.keys().collect()
                } else {
                    ids.iter().collect()
                };
                // Around what can be seen of them, or else where they are.
                let points = all.into_iter().flat_map(|id| {
                    let parts = crate::marks::solid(self, scene, &world, id);
                    let at = world.get(id).map(|x| x.translation);
                    let own = at.filter(|_| parts.is_empty());
                    let corners: Vec<_> = parts.iter().flat_map(|p| p.corners()).collect();
                    corners.into_iter().chain(own)
                });
                let (low, high) = crate::shapes::extent(points).ok_or("nothing to focus on")?;
                let radius = xform::length(xform::sub(high, low)) / 2.0;
                let cam = &mut self.state.camera;
                cam.target = xform::mul(xform::add(low, high), 0.5);
                if radius > 0.0 {
                    cam.distance = (radius / (cam.fov / 2.0).sin() * 1.15).max(0.2);
                    cam.height = (radius * 2.5).max(0.2);
                } else {
                    (cam.distance, cam.height) = (4.0, 6.0);
                }
                self.bump()
            }
            A::CameraLook { yaw, pitch } => {
                self.state.camera.look(yaw, pitch);
                self.bump()
            }
            A::CameraFly { right, up, forward } => {
                self.state.camera.fly(right, up, forward);
                self.bump()
            }
            A::CameraSide { side } => {
                self.state.camera.from_side(side);
                self.bump()
            }
            A::CameraToNode { id } => {
                let ids = self.ids(id.map(|id| vec![id]))?;
                let id = ids.last().ok_or("nothing selected")?;
                let scene = self.live_scene().unwrap_or(self.scene());
                let at = xform::world_transforms_on(scene, &self.bones).remove(id);
                let at = at.ok_or_else(|| format!("no node '{id}'"))?;
                self.state.camera.stand_in(&at);
                self.bump()
            }
            A::CameraOrbit { yaw, pitch } => {
                self.state.camera.orbit(yaw, pitch);
                self.bump()
            }
            A::CameraPan { right, up } => {
                self.state.camera.pan(right, up);
                self.bump()
            }
            A::CameraZoom { factor } => {
                if !(factor > 0.0 && factor.is_finite()) {
                    return Err("zoom factor must be positive".into());
                }
                self.state.camera.zoom(factor);
                self.bump()
            }
            A::ViewMode { mode } => {
                self.state.camera.mode = mode;
                self.bump()
            }
            A::ViewUi { shown } => {
                self.state.hide_ui = !shown;
                self.bump()
            }
            A::ViewLevel { level } => {
                let scene = self.scene();
                if level.is_empty() {
                    self.state.level = None;
                } else if crate::view::level_of(scene, &level).as_ref() == Some(&level) {
                    self.state.level = Some(level);
                } else {
                    let all = crate::view::levels(scene).into_iter();
                    let all: Vec<&str> = all.map(|(id, _)| id).collect();
                    return Err(format!(
                        "'{level}' is no level; there is {}",
                        all.join(", ")
                    ));
                }
                self.show_play_level();
                self.bump()
            }
            A::GizmoSet { mode, space, snap } => {
                let g = &mut self.state.gizmo;
                if let Some(m) = mode {
                    g.mode = m;
                }
                if let Some(s) = space {
                    g.space = s;
                }
                if let Some(s) = snap {
                    g.snap = s;
                }
                self.bump()
            }
            A::NodeHide { ids, hidden } => {
                let ids = self.ids(ids)?;
                let list = &mut self.state.hidden;
                list.retain(|h| !ids.contains(h));
                if hidden {
                    list.extend(ids);
                }
                self.bump()
            }
            A::NodeLock { ids, locked } => {
                let ids = self.ids(ids)?;
                let list = &mut self.state.locked;
                list.retain(|h| !ids.contains(h));
                if locked {
                    list.extend(ids);
                }
                self.bump()
            }
            A::FilterSet { text } => {
                self.state.filter = text;
                self.bump()
            }
            A::AssetsFolder { path } => {
                let clean = path.trim_matches('/').to_owned();
                if clean.split('/').any(|p| p == "..") {
                    return Err("the folder must be inside the asset root".into());
                }
                if !self.assets_root.join(&clean).is_dir() {
                    return Err(format!("no asset folder '{clean}'"));
                }
                self.state.asset_folder = clean;
                self.bump()
            }
            A::LayoutSet { layout } => {
                self.state.layout = layout;
                self.bump()
            }
            A::PanelOpen {
                panel,
                target,
                side,
            } => {
                let mut layout = self.dock_layout()?;
                let near = target.map(|t| (t, side.unwrap_or(DockSide::Center)));
                if let Some((t, _)) = &near
                    && !layout.contains(t)
                {
                    return Err(format!("no panel '{t}' is open"));
                }
                layout.restore(&panel, near.as_ref());
                self.set_dock_layout(&layout)
            }
            A::PanelClose { panel } => {
                if panel == crate::workbench::VIEWPORT {
                    return Err("the Viewport can't be closed".into());
                }
                let mut layout = self.dock_layout()?;
                if !layout.remove(&panel) {
                    return Err(format!("no panel '{panel}' is open"));
                }
                self.set_dock_layout(&layout)
            }
            A::PanelMove {
                panel,
                target,
                side,
            } => {
                let mut layout = self.dock_layout()?;
                let result = match &target {
                    Some(t) => layout.dock(&panel, t, side),
                    None => layout.dock_edge(&panel, side, quasar_ui::dock::EDGE_SHARE),
                };
                result.map_err(|e| e.to_string())?;
                self.set_dock_layout(&layout)
            }
            A::PanelFloat { panel, rect } => {
                if panel == crate::workbench::VIEWPORT {
                    return Err("the Viewport stays in the main window".into());
                }
                let mut layout = self.dock_layout()?;
                layout.float(&panel, rect).map_err(|e| e.to_string())?;
                self.set_dock_layout(&layout)
            }
            A::PanelDock { panel } => {
                let mut layout = self.dock_layout()?;
                let i = layout
                    .float_of(&panel)
                    .ok_or_else(|| format!("'{panel}' is not floating"))?;
                layout.dock_back(i);
                self.set_dock_layout(&layout)
            }
            _ => Err("not an action on the view".into()),
        }
    }

    /// The dock layout the window shows (the default when none is set).
    pub fn dock_layout(&self) -> Result<quasar_ui::dock::DockLayout, String> {
        if self.state.layout.is_null() {
            return Ok(crate::workbench::default_layout_for(self));
        }
        serde_json::from_value(self.state.layout.clone()).map_err(|e| format!("layout: {e}"))
    }

    fn set_dock_layout(&mut self, layout: &quasar_ui::dock::DockLayout) -> Result<Value, String> {
        self.state.layout = serde_json::to_value(layout).map_err(|e| e.to_string())?;
        self.bump()?;
        Ok(json!({"panels": layout.panels()}))
    }
}
