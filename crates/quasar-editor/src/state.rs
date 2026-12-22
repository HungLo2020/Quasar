//! Everything the editor shows besides the scene, as plain data.
//!
//! The window only draws this state and the scene; it changes through
//! [`crate::EditorAction`]s like everything else, so an agent can read it
//! (`editor.state`) and set it exactly as a person can.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// The editor's state (see the module docs).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorState {
    /// The open scene's file, if it has one.
    pub scene_path: Option<PathBuf>,
    /// Selected node IDs; the last one is the primary selection (the
    /// inspector shows it).
    pub selection: Vec<String>,
    /// The viewport camera.
    pub camera: CameraState,
    /// The transform gizmo.
    pub gizmo: GizmoState,
    /// Play mode.
    pub play: PlayState,
    /// The dock layout (`quasar_ui::dock::DockLayout` as JSON), or null for
    /// the default.
    pub layout: Value,
    /// Text in the scene tree's search box.
    pub filter: String,
    /// The folder shown in the asset browser, relative to the asset root.
    pub asset_folder: String,
    /// Nodes hidden in the viewport (editor only, not saved in the scene).
    pub hidden: Vec<String>,
    /// The game's on-screen UI is left out of the viewport while editing
    /// (`view.ui`).
    #[serde(default)]
    pub hide_ui: bool,
    /// The node of the level that the viewport shows (`view.level`); none is
    /// the main one.
    #[serde(default)]
    pub level: Option<String>,
    /// Nodes that can't be picked in the viewport.
    pub locked: Vec<String>,
    /// The plugin document tools edit (`doc.open`), relative to the asset
    /// root.
    pub document: Option<String>,
    /// The active plugin viewport tool (`tool.select`); none is the
    /// transform gizmo.
    pub tool: Option<String>,
    /// Plugin tools' settings by tool id (`tool.set`), and other plugin
    /// view state.
    pub tools: std::collections::BTreeMap<String, Value>,
    /// The window's theme (`theme.set`); empty is the default, dark.
    pub theme: String,
    /// Keyboard shortcuts over the defaults (`shortcut.set`): a chord such
    /// as `ctrl+shift+b` to an action line (`brush.delete` or
    /// `camera.zoom factor=0.5`).
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

impl EditorState {
    /// The primary selection.
    pub fn primary(&self) -> Option<&str> {
        self.selection.last().map(String::as_str)
    }

    /// Drops selected, hidden and locked IDs that no longer exist.
    pub(crate) fn retain_nodes(&mut self, nodes: &crate::xform::Finder<'_>) {
        let exists = |id: &str| nodes.get(id).is_some();
        self.selection.retain(|id| exists(id));
        self.hidden.retain(|id| exists(id));
        self.locked.retain(|id| exists(id));
        self.level = self.level.take().filter(|id| exists(id));
    }
}

/// 2D or 3D viewing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    /// Orthographic, looking down the Z axis (X right, Y up).
    TwoD,
    /// Perspective orbit camera.
    #[default]
    ThreeD,
}

/// A side to look at the scene from in 3D: the front is at +Z, the right at
/// +X.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewSide {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

/// The viewport camera: an orbit camera around `target` in 3D, a pan and
/// zoom in 2D.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraState {
    pub mode: ViewMode,
    /// The point the 3D camera orbits and the 2D view centres on.
    pub target: [f32; 3],
    /// Radians about +Y (3D).
    pub yaw: f32,
    /// Radians above the horizon (3D).
    pub pitch: f32,
    /// Distance from the target (3D).
    pub distance: f32,
    /// Vertical field of view in radians (3D).
    pub fov: f32,
    /// World units across the view's height (2D).
    pub height: f32,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            mode: ViewMode::ThreeD,
            target: [0.0; 3],
            yaw: 0.6,
            pitch: 0.5,
            distance: 12.0,
            fov: 1.0,
            height: 20.0,
        }
    }
}

impl CameraState {
    /// Turns the 3D camera (pitch stays within the poles).
    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.yaw = (self.yaw + yaw).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + pitch).clamp(-1.55, 1.55);
    }

    /// Moves the target `right` and `up` in fractions of the view height.
    pub fn pan(&mut self, right: f32, up: f32) {
        use crate::xform::{add, cross, mul, normalize, sub};
        match self.mode {
            ViewMode::TwoD => {
                self.target[0] += right * self.height;
                self.target[1] += up * self.height;
            }
            ViewMode::ThreeD => {
                let scale = self.distance * (self.fov * 0.5).tan() * 2.0;
                let (sy, cy) = self.yaw.sin_cos();
                let r = [cy, 0.0, -sy];
                let fwd = normalize(sub(self.target, self.eye()));
                let u = cross(r, fwd);
                let d = add(mul(r, right * scale), mul(u, up * scale));
                self.target = add(self.target, d);
            }
        }
    }

    /// Multiplies the distance (3D) and view height (2D) by `factor`.
    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(0.05, 1e6);
        self.height = (self.height * factor).clamp(0.05, 1e6);
    }

    /// Turns the 3D camera on the spot.
    pub fn look(&mut self, yaw: f32, pitch: f32) {
        let eye = self.eye();
        self.orbit(yaw, pitch);
        self.stand(eye);
    }

    /// Moves the 3D camera by world units along where it looks.
    pub fn fly(&mut self, right: f32, up: f32, forward: f32) {
        use crate::xform::{add, cross, mul, normalize, sub};
        let ahead = normalize(sub(self.target, self.eye()));
        let (sy, cy) = self.yaw.sin_cos();
        let side = [cy, 0.0, -sy];
        for (way, by) in [(side, right), (cross(side, ahead), up), (ahead, forward)] {
            self.target = add(self.target, mul(way, by));
        }
    }

    /// Looks at the target from `side`, in 3D.
    pub fn from_side(&mut self, side: ViewSide) {
        use std::f32::consts::{FRAC_PI_2, PI};
        self.mode = ViewMode::ThreeD;
        (self.yaw, self.pitch) = match side {
            ViewSide::Front => (0.0, 0.0),
            ViewSide::Back => (PI, 0.0),
            ViewSide::Right => (FRAC_PI_2, 0.0),
            ViewSide::Left => (3.0 * FRAC_PI_2, 0.0),
            ViewSide::Top => (0.0, 1.55),
            ViewSide::Bottom => (0.0, -1.55),
        };
    }

    /// Stands where `at` is and looks along its -Z, in 3D.
    pub fn stand_in(&mut self, at: &crate::xform::Xform) {
        let way = crate::xform::quat_rotate(at.rotation, [0.0, 0.0, -1.0]);
        self.mode = ViewMode::ThreeD;
        // Straight up or down, the yaw is that of its right side.
        self.yaw = if way[0].hypot(way[2]) > 1e-3 {
            (-way[0]).atan2(-way[2])
        } else {
            let side = crate::xform::quat_rotate(at.rotation, [1.0, 0.0, 0.0]);
            (-side[2]).atan2(side[0])
        };
        self.pitch = 0.0;
        self.orbit(0.0, (-way[1]).clamp(-1.0, 1.0).asin());
        self.stand(at.translation);
    }

    /// How a thing is turned that looks (along its -Z) as the 3D camera does.
    pub fn rotation(&self) -> [f32; 4] {
        use crate::xform::{quat_axis_angle, quat_mul};
        quat_mul(
            quat_axis_angle([0.0, 1.0, 0.0], self.yaw),
            quat_axis_angle([1.0, 0.0, 0.0], -self.pitch),
        )
    }

    fn stand(&mut self, eye: [f32; 3]) {
        use crate::xform::{add, sub};
        self.target = add(self.target, sub(eye, self.eye()));
    }

    /// The 3D eye position.
    pub fn eye(&self) -> [f32; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        [
            self.target[0] + self.distance * cp * sy,
            self.target[1] + self.distance * sp,
            self.target[2] + self.distance * cp * cy,
        ]
    }
}

/// What the gizmo does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GizmoMode {
    #[default]
    Move,
    Rotate,
    Scale,
}

/// The gizmo's axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GizmoSpace {
    /// The node's own axes.
    Local,
    #[default]
    World,
}

/// Gizmo settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GizmoState {
    pub mode: GizmoMode,
    pub space: GizmoSpace,
    /// Snapping on.
    pub snap: bool,
    /// Translation step in world units.
    pub snap_translate: f32,
    /// Rotation step in degrees.
    pub snap_rotate: f32,
    /// Scale step.
    pub snap_scale: f32,
}

impl Default for GizmoState {
    fn default() -> Self {
        Self {
            mode: GizmoMode::Move,
            space: GizmoSpace::World,
            snap: false,
            snap_translate: 0.5,
            snap_rotate: 15.0,
            snap_scale: 0.1,
        }
    }
}

/// Play mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    /// Editing; no play world.
    #[default]
    Stopped,
    /// The play world runs.
    Playing,
    /// The play world exists but its clock is frozen.
    Paused,
}

/// What the viewport shows while the game plays inside the editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayView {
    /// The game as the player sees it: its own camera and nothing of the
    /// editor's.
    #[default]
    Game,
    /// The running scene through the editor's camera, with its markers.
    Scene,
}

/// Play-mode state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayState {
    pub mode: PlayMode,
    /// Ticks the play world has run.
    pub tick: u64,
    /// The game runs as its own process.
    pub process: bool,
    /// What the viewport shows; kept from one play to the next.
    pub view: PlayView,
    /// The window's keyboard and mouse go to the game.
    pub focused: bool,
}

impl PlayState {
    /// Nothing plays; the chosen view stays.
    pub fn stopped(&self) -> Self {
        Self {
            view: self.view,
            ..Self::default()
        }
    }

    /// The person plays in the viewport: the window's keyboard and mouse
    /// belong to the game.
    pub fn takes_input(&self) -> bool {
        self.focused
            && self.mode == PlayMode::Playing
            && !self.process
            && self.view == PlayView::Game
    }
}
