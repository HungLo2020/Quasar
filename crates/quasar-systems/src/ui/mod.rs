//! The UI components for games on Quasar's runtime: [`UiPlugin`] runs the
//! entities that have a [`UiPanel`], [`UiButton`] or another component of
//! [`quasar_components::ui`].
//!
//! Every frame, before the game's ticks, it lays them out for the window,
//! gives them the mouse and keyboard, writes new values into the components
//! and sends [`UiAction`]s. What the UI uses, the game does not see: a
//! click on a button is taken out of the app's `Input`.
//!
//! `quasar-render-standard` adds this plugin and draws
//! the UI. A game with its own renderer adds the plugin and draws
//! [`UiScreen::draw`].
//!
//! ```
//! use quasar_systems::ui::*;
//! use quasar_runtime::prelude::*;
//! use quasar_input::InputCommand;
//! use std::time::Duration;
//!
//! let mut app = App::new();
//! app.add_plugins(UiPlugin);
//! let button = UiButton::new("Start", "start");
//! app.world_mut().spawn((button, UiPlace::at(UiAnchor::Center)));
//! #[derive(Resource, Default)]
//! struct Started(bool);
//! app.init_resource::<Started>();
//! app.add_systems(Frame, |mut actions: MessageReader<UiAction>, mut started: ResMut<Started>| {
//!     started.0 |= actions.read().any(|a| a.clicked("start"));
//! });
//! // A click in the middle of the screen, as a script or an AI plays it.
//! app.init_resource::<VirtualInput>();
//! for command in ["cursor 640 360", "click left"] {
//!     let command: InputCommand = command.parse().unwrap();
//!     app.world_mut().resource_mut::<VirtualInput>().apply(&command);
//! }
//! for _ in 0..3 {
//!     VirtualInput::fill(app.world_mut());
//!     app.frame(Duration::from_millis(16));
//! }
//! assert!(app.world().resource::<Started>().0);
//! ```
mod drag;
mod draw;
mod font;
mod tip;
mod tree;

pub use draw::{UiDrawing, UiMask, UiShape, UiShapeItem};
pub use font::{DEFAULT_FONT, LINE_HEIGHT, UiFont, UiPictureFont, layout as layout_text};
pub use quasar_components::ui::*;

use crate::files::picture_size;
use font::Measure;
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::{AssetRoot, CameraPicture, InLevel, ViewedLevel};
use quasar_ui::{
    Edges, NodeId, PaintMask, PaintTransform, Rect, Ui, UiBindings, UiEvent, UiInputEvent, UiKey,
    UiValue, Vec2, Widget,
};
// What the `SystemParam` derive writes paths with.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_ecs::query::AnyOf;
use quasar_ecs::system::SystemParam;
use quasar_input::{Button, FrameInput, GamepadButton, Key, MouseButton};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{
    App, FrameTime, Input, InputSchedule, Plugin, WindowRequests, WindowSize, WindowState,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use tree::{Kind, Spec};

/// Space at the ends of a text box, in points.
const TEXT_BOX_PADDING: f32 = 10.0;
/// Height of an option in an open choice, in points.
const ROW_HEIGHT: f32 = 34.0;

/// Runs the UI components, adds the [`UiScreen`] and [`UiSettings`]
/// resources and the [`UiAction`] message, and registers the components for
/// scenes and the editor.
pub struct UiPlugin;

/// The system that gives the UI its input, in `Input`. Systems in `Input`
/// that read the mouse or keyboard run after it.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UiSystems;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .init_resource::<AssetRoot>()
            .init_resource::<UiSettings>()
            .init_resource::<UiScreen>()
            .add_message::<UiAction>()
            .add_message::<UiDragged>()
            .add_systems(InputSchedule, respond.in_set(UiSystems));
        app.world_mut().add_observer(part_gone);
        app.world_mut().add_observer(order_gone);
        let mut registry = app.world_mut().resource_mut::<TypeRegistry>();
        macro_rules! register {
            ($($c:ty),*) => {$(
                registry.register_component::<$c>().with_default::<$c>();
            )*};
        }
        register!(
            UiPlace, UiPanel, UiLabel, UiButton, UiPicture, UiBar, UiSlider, UiToggle, UiTextBox,
            UiChoice, UiTip, UiEffect, UiDrag, UiDrop
        );
        registry
            .register_resource::<UiSettings>()
            .with_default::<UiSettings>();
    }
}

type Parts = AnyOf<(
    &'static UiPanel,
    &'static UiLabel,
    &'static UiButton,
    &'static UiPicture,
    &'static UiBar,
    &'static UiSlider,
    &'static UiToggle,
    &'static UiTextBox,
    &'static UiChoice,
)>;

type AnyPart = Or<(
    With<UiPanel>,
    With<UiLabel>,
    With<UiButton>,
    With<UiPicture>,
    With<UiBar>,
    With<UiSlider>,
    With<UiToggle>,
    With<UiTextBox>,
    With<UiChoice>,
)>;

type ChangedPart = Or<(
    Changed<UiPanel>,
    Changed<UiLabel>,
    Changed<UiButton>,
    Changed<UiPicture>,
    Changed<UiBar>,
    Changed<UiSlider>,
    Changed<UiToggle>,
    Changed<UiTextBox>,
    Changed<UiChoice>,
    Changed<UiPlace>,
    Changed<UiTip>,
    Changed<UiDrag>,
    Changed<UiDrop>,
)>;

/// Where something is among the others, or what it is called.
type Moved = Or<(
    Changed<ChildOf>,
    Changed<Children>,
    Changed<InLevel>,
    Changed<Name>,
)>;

/// What goes beside any part.
type More = (
    Option<&'static UiTip>,
    Option<&'static UiDrag>,
    Option<&'static UiDrop>,
);

/// A query only for whether it finds something.
type Any<'w, 's, F> = Query<'w, 's, (), F>;

/// Everything [`UiScreen`] shows (a system parameter).
#[derive(SystemParam)]
pub struct UiEntities<'w, 's> {
    shown: Query<'w, 's, (Entity, Option<&'static UiPlace>, Parts)>,
    levels: Query<'w, 's, &'static InLevel>,
    viewed: Option<Res<'w, ViewedLevel>>,
    places: Query<'w, 's, &'static UiPlace>,
    parents: Query<'w, 's, &'static ChildOf>,
    children: Query<'w, 's, &'static Children>,
    more: Query<'w, 's, More>,
    effects: Query<'w, 's, &'static UiEffect>,
    changed: Any<'w, 's, ChangedPart>,
    moved: Any<'w, 's, (Moved, AnyPart)>,
    moved_above: Any<'w, 's, Moved>,
    cameras: Query<'w, 's, &'static CameraPicture>,
}

impl UiEntities<'_, '_> {
    /// Whether an entity belongs to the screen now: it is in no level, or in
    /// the one the player sees.
    fn is_here(&self, entity: Entity) -> bool {
        let level = self.levels.get(entity).copied().unwrap_or_default();
        level == InLevel::MAIN || self.viewed.as_deref().is_none_or(|v| v.level() == level)
    }

    /// The level the player sees, and how many parts there are. Neither
    /// counts as a change of a component.
    fn seen(&self) -> (InLevel, usize) {
        let level = self.viewed.as_deref().map_or(InLevel::MAIN, |v| v.level());
        (level, self.shown.iter().count())
    }

    /// Whether a component of a part changed since the system that asks ran
    /// last. `above` are the entities that parts are below of.
    fn have_changed(&self, above: &HashSet<Entity>) -> bool {
        !self.changed.is_empty()
            || !self.moved.is_empty()
            || above.iter().any(|e| self.moved_above.contains(*e))
    }

    /// The size of the picture that a camera draws for `image`.
    fn camera_size(&self, image: &str) -> Option<Vec2> {
        let name = image.strip_prefix(CameraPicture::PREFIX)?;
        let found = self.cameras.iter().find(|c| c.name == name)?;
        let [width, height] = found.size.map(|s| s as f32);
        Some(Vec2::new(width, height))
    }

    fn effect(&self, spec: &Spec) -> Option<&UiEffect> {
        self.effects.get(spec.entity).ok()
    }
}

/// Something is no longer a part of the UI, or is another one.
#[allow(clippy::type_complexity)]
fn part_gone(
    _: On<
        Remove<(
            UiPanel,
            UiLabel,
            UiButton,
            UiPicture,
            UiBar,
            UiSlider,
            UiToggle,
            UiTextBox,
            UiChoice,
            UiPlace,
            UiTip,
            UiDrag,
            UiDrop,
        )>,
    >,
    screen: Option<ResMut<UiScreen>>,
) {
    if let Some(mut screen) = screen {
        screen.stale = true;
    }
}

/// Something has no parent or name any more.
fn order_gone(
    gone: On<Remove<(ChildOf, Name)>>,
    parts: Any<AnyPart>,
    screen: Option<ResMut<UiScreen>>,
) {
    if let Some(mut screen) = screen
        && !screen.stale
        && (parts.contains(gone.entity) || screen.above.contains(&gone.entity))
    {
        screen.stale = true;
    }
}

/// Values the UI writes back.
type Values<'w, 's> = (
    Query<'w, 's, &'static mut UiSlider>,
    Query<'w, 's, &'static mut UiToggle>,
    Query<'w, 's, &'static mut UiTextBox>,
    Query<'w, 's, &'static mut UiChoice>,
);

/// Who the mouse buttons held now belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Ui,
    Game,
}

/// An entity of the UI on the screen ([`UiScreen::parts`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiPart {
    pub entity: Entity,
    /// Where it is, in pixels.
    pub rect: Rect,
    /// What a panel that scrolls leaves of it.
    pub clip: Rect,
    /// Something shows, unlike a panel that only holds others.
    pub visible: bool,
    /// Its [`UiPlace`] says where it is, not the panel around it.
    pub free: bool,
}

/// The UI as it is on the screen (a resource).
#[derive(Resource)]
pub struct UiScreen {
    ui: Ui,
    specs: Vec<Spec>,
    /// What `specs` were found below of.
    above: HashSet<Entity>,
    seen: (InLevel, usize),
    /// The components have to be looked at again.
    stale: bool,
    /// The node of each spec.
    nodes: Vec<NodeId>,
    font: UiFont,
    /// The file `font` came from, and which making of it.
    font_from: Option<(String, u64)>,
    fonts: AssetCache<UiFont>,
    measure: Option<Measure>,
    /// The sizes of pictures.
    images: AssetCache<Vec2>,
    /// The sizes of those that cameras draw.
    cameras: HashMap<String, Option<Vec2>>,
    size: [u32; 2],
    scale: f32,
    press: Option<Press>,
    pointer_over: bool,
    /// The mouse is free and on the screen.
    pointer_over_any: bool,
    /// What is dragged, by its entity and kind.
    dragged: Option<(Entity, String)>,
    drag_kinds: tree::DragKinds,
    tip: tip::Tip,
    /// The keyboard was used last, not the mouse.
    keys: bool,
    want_focus: Option<Entity>,
    typing: bool,
    /// The cursor was let go of for a menu.
    released_cursor: bool,
    problems: BTreeMap<String, String>,
}

impl Default for UiScreen {
    fn default() -> Self {
        let mut drag_kinds = tree::DragKinds::default();
        let measure = &quasar_ui::MonospaceMeasure;
        let (ui, nodes) = tree::build(&[], &mut drag_kinds, measure, |_| Vec2::ZERO);
        Self {
            ui,
            specs: Vec::new(),
            above: HashSet::new(),
            seen: (InLevel::MAIN, 0),
            stale: true,
            nodes,
            font: UiFont::default(),
            font_from: None,
            fonts: AssetCache::default(),
            measure: None,
            images: AssetCache::default(),
            cameras: HashMap::new(),
            size: [0, 0],
            scale: 1.0,
            press: None,
            pointer_over: false,
            pointer_over_any: false,
            dragged: None,
            drag_kinds,
            tip: tip::Tip::default(),
            keys: false,
            want_focus: None,
            typing: false,
            released_cursor: false,
            problems: BTreeMap::new(),
        }
    }
}

impl UiScreen {
    /// Whether the mouse is over the UI, so what it does is not for the
    /// game.
    pub fn pointer_over(&self) -> bool {
        self.pointer_over
    }

    /// Whether someone is typing in a text box.
    pub fn typing(&self) -> bool {
        self.typing
    }

    /// The open menu that has the input: a [`UiPanel`] with `menu` set.
    pub fn menu(&self) -> Option<Entity> {
        self.ui.modal().and_then(|id| self.entity(id))
    }

    /// The control the keyboard works.
    pub fn focused(&self) -> Option<Entity> {
        self.ui.focused().and_then(|id| self.entity(id))
    }

    /// Gives the keyboard to a control: a text box to type in, or something
    /// in the open menu. It happens at the start of the next frame.
    ///
    /// Of a panel it is the first control in it.
    pub fn focus(&mut self, entity: Entity) {
        self.want_focus = Some(entity);
    }

    /// Where an entity is on the screen, in pixels, if it is shown.
    pub fn rect(&self, entity: Entity) -> Option<Rect> {
        let id = self.node(entity)?;
        let entry = self.ui.layout_entries().iter().find(|e| e.id == id)?;
        Some(entry.rect)
    }

    /// The entity in front at a pixel of the screen.
    pub fn at(&self, x: f32, y: f32) -> Option<Entity> {
        let point = Vec2::new(x, y);
        let entry = self.ui.layout_entries().iter().rev();
        let entry = entry
            .filter(|e| e.clip.contains(point))
            .find(|e| e.rect.contains(point))?;
        self.entity(entry.id)
    }

    /// Everything shown, back to front, for editors.
    pub fn parts(&self) -> impl Iterator<Item = UiPart> + '_ {
        let entries: HashMap<NodeId, _> =
            self.ui.layout_entries().iter().map(|e| (e.id, e)).collect();
        self.specs
            .iter()
            .zip(&self.nodes)
            .filter_map(move |(s, id)| {
                let entry = entries.get(id)?;
                let visible = match &s.kind {
                    Kind::Panel(p) => p.color[3] > 0.0 || p.border > 0.0,
                    _ => true,
                };
                let free = s.parent.is_none_or(
                    |p| matches!(&self.specs[p].kind, Kind::Panel(p) if p.layout == UiLayout::Free),
                );
                Some(UiPart {
                    entity: s.entity,
                    rect: entry.rect,
                    clip: entry.clip,
                    visible,
                    free,
                })
            })
    }

    /// Pixels to a point.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Cuts, copies and pastes text through `clipboard`. The standard
    /// renderer gives a game in a window the computer's before `Startup`.
    /// Without it, text can be moved between text boxes.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn quasar_ui::Clipboard>) {
        self.ui.set_clipboard(clipboard);
    }

    /// What is wrong at the moment: files that do not load.
    pub fn problems(&self) -> impl Iterator<Item = &str> {
        self.problems.values().map(String::as_str)
    }

    fn entity(&self, id: NodeId) -> Option<Entity> {
        let index = self.nodes.iter().position(|n| *n == id)?;
        self.specs.get(index).map(|s| s.entity)
    }

    fn node(&self, entity: Entity) -> Option<NodeId> {
        let index = self.specs.iter().position(|s| s.entity == entity)?;
        self.nodes.get(index).copied()
    }

    /// What the keyboard can work of an entity.
    fn control(&self, entity: Entity) -> Option<NodeId> {
        self.ui.first_focusable_in(self.node(entity)?)
    }

    fn note(&mut self, file: &str, problem: Option<String>) {
        match problem {
            Some(problem) => {
                let message = format!("{file}: {problem}");
                if self.problems.get(file) != Some(&message) {
                    eprintln!("ui: {message}");
                    self.problems.insert(file.to_owned(), message);
                }
            }
            None => {
                self.problems.remove(file);
            }
        }
    }

    /// Loads the font again if it is another one now.
    fn load_font(&mut self, settings: &UiSettings, files: &AssetFiles) -> bool {
        let name = &settings.font;
        let read = |files: &AssetFiles, name: &str| {
            if name.ends_with(".fnt") {
                let text = files.read_text(name).map_err(|e| e.to_string())?;
                let pictures = UiPictureFont::read(&text, name)?;
                return Ok(UiFont::Pictures(Arc::new(pictures)));
            }
            let bytes = files.read(name).map_err(|e| e.to_string())?;
            Ok(UiFont::File(Arc::from(bytes)))
        };
        let (font, revision) = if name.is_empty() {
            (Ok(UiFont::default()), 0)
        } else {
            let found = self.fonts.get(files, name, read);
            (found.content.clone(), found.revision)
        };
        if self.font_from.as_ref() == Some(&(name.clone(), revision)) {
            return false;
        }
        if let Some((old, _)) = self.font_from.replace((name.clone(), revision)) {
            self.fonts.retain(|font| font == name);
            self.note(&old, None);
        }
        let (font, engine) = match font.and_then(|f| Ok((f.engine()?, f))) {
            Ok((engine, font)) => (font, engine),
            Err(e) => {
                self.note(name, Some(e));
                let font = UiFont::default();
                let engine = font.engine().expect("Quasar's own font is valid");
                (font, engine)
            }
        };
        self.measure = Some(Measure::new(font.clone(), engine));
        self.font = font;
        true
    }

    /// Forgets what is wrong with pictures that `specs` don't have.
    fn drop_problems(&mut self, specs: &[Spec]) {
        if self.images.problems().next().is_none() {
            return;
        }
        let used = specs.iter().filter_map(|s| match &s.kind {
            Kind::Picture(p) => Some(&*p.image),
            _ => None,
        });
        let used: BTreeSet<&str> = used.collect();
        let problems = self.images.problems().map(|(file, _)| file.to_owned());
        for file in problems.collect::<Vec<_>>() {
            if !used.contains(&*file) {
                self.note(&file, None);
                // It is told again when it is used again.
                self.images.retain(|f| f != file);
            }
        }
    }

    /// Reads the sizes of the pictures in `specs`; whether one changed.
    fn load_images(&mut self, specs: &[Spec], entities: &UiEntities, files: &AssetFiles) -> bool {
        let mut any = false;
        let mut cameras = HashMap::new();
        for spec in specs {
            let Kind::Picture(UiPicture { image, .. }) = &spec.kind else {
                continue;
            };
            if image.is_empty() {
                continue;
            }
            if image.starts_with(CameraPicture::PREFIX) {
                cameras.insert(image.clone(), entities.camera_size(image));
                continue;
            }
            let read = |files: &AssetFiles, path: &str| {
                picture_size(files, path).map(|[w, h]| Vec2::new(w as f32, h as f32))
            };
            let found = self.images.get(files, image, read);
            if found.is_new {
                let problem = found.content.as_ref().err().cloned();
                self.note(image, problem);
                any = true;
            }
        }
        any |= cameras != self.cameras;
        self.cameras = cameras;
        any
    }

    /// Brings the tree up to date with the entities and lays it out.
    fn update(
        &mut self,
        entities: &UiEntities,
        settings: &UiSettings,
        files: &AssetFiles,
        size: [u32; 2],
    ) {
        let seen = entities.seen();
        let stale = std::mem::take(&mut self.stale) || self.seen != seen;
        self.seen = seen;
        let fresh = (stale || entities.have_changed(&self.above)).then(|| {
            let (specs, above) = tree::collect(entities);
            self.drop_problems(&specs);
            self.above = above;
            specs
        });
        let old = std::mem::take(&mut self.specs);
        let specs = fresh.as_ref().unwrap_or(&old);
        if specs.is_empty() && old.is_empty() {
            self.size = size;
            return;
        }
        let new_font = self.load_font(settings, files);
        let new_images = self.load_images(specs, entities, files);
        let fit = |axis: usize| {
            let fit = size[axis] as f32 / settings.size[axis];
            if fit.is_finite() { fit } else { 1.0 }
        };
        let scale = (fit(0).min(fit(1)) * settings.scale).clamp(0.01, 100.0);
        let resized = size != self.size || scale != self.scale;
        (self.size, self.scale) = (size, scale);
        let viewport = Rect::new(0.0, 0.0, size[0] as f32, size[1] as f32);
        let measure = self.measure.as_ref().expect("the font was loaded");
        let (images, cameras) = (&self.images, &self.cameras);
        let image = |path: &str| match path {
            "" => Vec2::ZERO,
            path => match cameras.get(path) {
                Some(size) => *size,
                None => images.peek(path).copied(),
            }
            .unwrap_or(Vec2::new(64.0, 64.0)),
        };
        let done = if new_font || new_images {
            None
        } else if fresh.is_none() {
            Some(false)
        } else {
            tree::adjust(&mut self.ui, &self.nodes, [&old, specs], measure, image)
        };
        if let Some(moves) = done {
            if moves || resized {
                self.ui.layout(viewport, scale, Edges::ZERO, measure);
            }
        } else {
            let (mut ui, nodes) = tree::build(specs, &mut self.drag_kinds, measure, image);
            let menu = specs
                .iter()
                .rposition(|s| matches!(&s.kind, Kind::Panel(p) if p.menu));
            ui.set_modal(menu.map(|i| nodes[i]));
            ui.layout(viewport, scale, Edges::ZERO, measure);
            ui.carry_from(&self.ui);
            for (from, to) in self.same_panels(&old, specs, &nodes) {
                let scroll = self.ui.node(from).map_or(Vec2::ZERO, |n| n.scroll);
                let _ = ui.set_scroll(to, scroll);
            }
            let unused = Box::new(quasar_ui::MemoryClipboard::default());
            ui.set_clipboard(self.ui.replace_clipboard(unused));
            (self.ui, self.nodes) = (ui, nodes);
            self.ui.layout(viewport, scale, Edges::ZERO, measure);
        }
        self.specs = fresh.unwrap_or(old);
        self.place_effects(entities);
        // Outside menus the keyboard is the game's, except while typing.
        if self.ui.modal().is_none() && !self.types() && self.ui.open_select().is_none() {
            self.ui.focus(None);
        }
    }

    /// Turns and masks the nodes as their entities say. The layout stays.
    fn place_effects(&mut self, entities: &UiEntities) {
        for (i, (spec, id)) in self.specs.iter().zip(&self.nodes).enumerate() {
            let effect = entities.effect(spec);
            let transform = effect.map(|e| PaintTransform {
                angle: e.angle.to_radians(),
                scale: Vec2::new(e.scale[0], e.scale[1]),
                pivot: Vec2::new(e.pivot[0], e.pivot[1]),
            });
            let transform = transform.filter(|t| *t != PaintTransform::default());
            // Something that isn't a number turns nothing.
            if self.ui.set_paint_transform(*id, transform).is_err() {
                let _ = self.ui.set_paint_transform(*id, None);
            }
            // The number leads back to the entity, which has the file.
            let mask = effect.filter(|e| !e.mask.is_empty());
            let _ = (self.ui).set_mask(*id, mask.map(|_| PaintMask::new(i as u64)));
        }
    }

    /// Scrolled panels that are still there: their old and new nodes.
    fn same_panels(&self, old: &[Spec], specs: &[Spec], nodes: &[NodeId]) -> Vec<(NodeId, NodeId)> {
        let scrolls = |s: &Spec| matches!(&s.kind, Kind::Panel(p) if p.scroll);
        let new = specs.iter().zip(nodes).filter(|(s, _)| scrolls(s));
        new.filter_map(|(s, to)| {
            let from = old.iter().position(|o| o.entity == s.entity)?;
            Some((*self.nodes.get(from)?, *to))
        })
        .collect()
    }

    /// Whether the focused control is a text box.
    fn types(&self) -> bool {
        let focused = self.ui.focused().and_then(|id| self.ui.node(id));
        focused.is_some_and(|n| matches!(n.widget, Widget::TextInput { .. }))
    }

    /// Whether a click at `point` is for the UI: on a control, or on a panel
    /// that can be seen.
    fn solid_at(&self, point: Vec2) -> bool {
        if self.ui.drag().is_some() || self.ui.modal().is_some() || self.ui.open_select().is_some()
        {
            return true;
        }
        self.ui.layout_entries().iter().any(|e| {
            e.clip.contains(point)
                && e.rect.contains(point)
                && (self.nodes.iter().position(|n| *n == e.id))
                    .is_some_and(|i| self.specs[i].is_solid())
        })
    }

    /// Lays the UI out for a screen of `size` pixels, if it is not already,
    /// and says what to draw. For renderers, in `Extract`.
    pub fn draw(
        &mut self,
        entities: &UiEntities,
        settings: &UiSettings,
        root: &AssetRoot,
        size: [u32; 2],
    ) -> UiDrawing {
        self.update(entities, settings, &root.0, size);
        let mut drawing = UiDrawing {
            size,
            font: self.font.clone(),
            shapes: Vec::new(),
        };
        let (Some(measure), false) = (&self.measure, self.specs.is_empty()) else {
            return drawing;
        };
        let mark = self.keys || self.types();
        let mut painter =
            draw::Painter::new(&self.ui, measure, self.scale, settings.focus_color, mark);
        let entries: HashMap<NodeId, _> =
            self.ui.layout_entries().iter().map(|e| (e.id, e)).collect();
        let specs: HashMap<NodeId, _> = self.nodes.iter().copied().zip(&self.specs).collect();
        let bars = self.ui.shown_scroll_bars();
        let mut under_bars = HashMap::new();
        let drag = self.ui.drag();
        // What is dragged, with everything in it, comes last.
        let mut lifted = Vec::new();
        let is_lifted = |id: NodeId| {
            let up = |id: &NodeId| self.ui.node(*id)?.parent;
            drag.is_some_and(|d| std::iter::successors(Some(id), up).any(|id| id == d.source))
        };
        for painted in self.ui.painted_nodes() {
            let id = painted.node.id;
            let Some(spec) = specs.get(&painted.node.id) else {
                continue;
            };
            let mask = painted.mask.and_then(|placed| {
                let effect = entities.effect(self.specs.get(placed.mask.image as usize)?)?;
                Some(UiMask {
                    image: effect.mask.clone(),
                    area: effect.mask_area,
                    rect: placed.rect,
                    matrix: placed.matrix,
                })
            });
            let blend = entities.effect(spec).map_or(UiBlend::Alpha, |e| e.blend);
            if bars.iter().any(|bar| bar.node == id) {
                under_bars.insert(id, (*spec, painted.clone(), mask.clone(), blend));
            }
            painter.lifted = is_lifted(id);
            let below = painter.shapes.len();
            painter.paint(spec, painted, mask, blend);
            for bar in bars.iter().filter(|bar| bar.after == id) {
                if let Some((spec, painted, mask, blend)) = under_bars.remove(&bar.node)
                    && let Kind::Panel(panel) = &spec.kind
                {
                    painter.scroll_bar(panel, bar, painted, mask, blend);
                }
            }
            if painter.lifted {
                lifted.extend(painter.shapes.drain(below..));
            }
        }
        painter.lifted = false;
        painter.in_front();
        if let Some(id) = self.ui.open_select()
            && let Some(i) = self.nodes.iter().position(|n| *n == id)
            && let Some(node) = self.ui.node(id)
        {
            painter.choices(&self.specs[i], node, self.ui.pointer());
        }
        // Beside the control the keyboard is on, or beside the mouse.
        let focused = (self.ui.focused()).filter(|_| self.keys);
        let place = match focused.and_then(|id| entries.get(&id)) {
            Some(entry) => Some(entry.rect),
            None => self.ui.pointer().map(|p| {
                let away = 14.0 * self.scale;
                Rect::new(p.x - away * 0.4, p.y + away, away * 1.4, 0.0)
            }),
        };
        if let Some((drag, from)) = drag.and_then(|d| Some((d, entries.get(&d.source)?.rect))) {
            painter.carry(lifted, from, drag.pointer);
        }
        if let (Some(tip), Some(place)) =
            (self.tip().and_then(|i| self.specs[i].tip.as_ref()), place)
        {
            painter.tip(tip, place);
        }
        drawing.shapes = painter.shapes;
        drawing
    }

    /// Gives the UI a frame's input and takes out what it used. Returns what
    /// happened.
    fn input(&mut self, input: &mut FrameInput, captured: bool, dt: f32) -> Vec<UiEvent> {
        let menu = self.ui.modal().is_some();
        let list = self.ui.open_select().is_some();
        let before = self.ui.focused();
        let typing = self.types();
        let mut events = quasar_ui::events_from_frame_input(input, &UiBindings::default());
        events.extend(gamepad_keys(input));
        let holding = self.ui.drag().is_some();
        if holding || self.focus_is_draggable() {
            events.extend(gamepad_drags(input));
        }
        if captured {
            events.insert(0, UiInputEvent::PointerLeft);
        }
        events.retain(|event| match event {
            UiInputEvent::PointerMoved(_) | UiInputEvent::Button { .. } => {
                self.keys &= captured;
                !captured
            }
            UiInputEvent::Scroll(_) | UiInputEvent::ScrollPixels(_) => !captured,
            UiInputEvent::Key { key, .. } => {
                let moves = matches!(
                    key,
                    UiKey::Up
                        | UiKey::Down
                        | UiKey::Left
                        | UiKey::Right
                        | UiKey::Next
                        | UiKey::Previous
                        | UiKey::Activate
                );
                if menu && !typing && !list && moves && !self.keys {
                    // The first key shows which control the keyboard is on.
                    self.keys = true;
                    return false;
                }
                menu || typing || list || holding && *key == UiKey::Cancel
            }
            UiInputEvent::Text(_) | UiInputEvent::Preedit { .. } => typing,
            _ => true,
        });
        // Up and down leave a closed choice; left and right change it.
        let focused = before.and_then(|id| self.ui.node(id));
        if !list && focused.is_some_and(|n| matches!(n.widget, Widget::Select { .. })) {
            for event in &mut events {
                if let UiInputEvent::Key { key, .. } = event {
                    *key = match *key {
                        UiKey::Up => UiKey::Previous,
                        UiKey::Down => UiKey::Next,
                        other => other,
                    };
                }
            }
        }
        let held = quasar_ui::modifiers(input.modifiers());
        events.insert(0, UiInputEvent::Modifiers(held));
        let viewport = Rect::new(0.0, 0.0, self.size[0] as f32, self.size[1] as f32);
        let Some(measure) = &self.measure else {
            return Default::default();
        };
        let frame = (self.ui).apply_events(&events, viewport, self.scale, Edges::ZERO, measure, dt);
        // A click elsewhere ends typing, and so does Enter outside a menu.
        let clicked = events.iter().any(|e| {
            matches!(e, UiInputEvent::Button { button, pressed: true }
                if *button == quasar_ui::PointerButton::Primary)
        });
        let submitted = (frame.events.iter()).any(|e| matches!(e, UiEvent::Submitted { .. }));
        if typing && self.ui.focused() == before && self.ui.modal().is_none() {
            let inside = self.ui.pointer().is_some_and(|p| {
                let mut entries = self.ui.layout_entries().iter();
                entries.any(|e| Some(e.id) == before && e.rect.contains(p))
            });
            if clicked && !inside || submitted {
                self.ui.focus(None);
            }
        }

        self.pointer_over_any = !captured && self.ui.pointer().is_some();
        self.pointer_over = !captured && self.ui.pointer().is_some_and(|p| self.solid_at(p));
        let buttons = [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Back,
            MouseButton::Forward,
        ];
        let held = buttons.iter().any(|b| input.mouse_held(*b));
        let pressed = buttons.iter().any(|b| input.mouse_pressed(*b));
        if self.press.is_none() && (held || pressed) {
            let ui = self.pointer_over || list;
            self.press = Some(if ui { Press::Ui } else { Press::Game });
        }
        let ours = match self.press {
            Some(press) => press == Press::Ui,
            None => self.pointer_over,
        };
        if !held {
            self.press = None;
        }
        // Escape and Start open and close menus, which is up to the game.
        let leaves = [
            Button::Key(Key::Escape),
            Button::Gamepad(GamepadButton::Start),
        ];
        let leave = !typing
            && !list
            && !holding
            && (leaves.iter()).any(|b| {
                input.button_held(*b) || input.button_pressed(*b) || input.button_released(*b)
            });
        if menu && !leave {
            input.consume_all();
        } else {
            if ours || menu {
                for button in buttons {
                    input.consume_button_and_actions(Button::Mouse(button));
                }
                input.consume_pointer();
                input.consume_scroll();
            }
            if menu {
                input.consume_relative_motion();
                input.consume_text();
            }
            if typing || list || holding && input.pressed(Key::Escape) {
                input.consume_keyboard();
                input.consume_text();
            }
            if typing || list {
                for (button, _) in GAMEPAD_KEYS {
                    input.consume_button_and_actions(Button::Gamepad(button));
                }
            }
        }
        self.update_tip(dt);
        frame.events
    }
}

/// The gamepad's directions, A and B as the keys that work a menu.
const GAMEPAD_KEYS: [(GamepadButton, UiKey); 6] = [
    (GamepadButton::DPadUp, UiKey::Up),
    (GamepadButton::DPadDown, UiKey::Down),
    (GamepadButton::DPadLeft, UiKey::Left),
    (GamepadButton::DPadRight, UiKey::Right),
    (GamepadButton::South, UiKey::Activate),
    (GamepadButton::East, UiKey::Cancel),
];

fn gamepad_keys(input: &FrameInput) -> Vec<UiInputEvent> {
    GAMEPAD_KEYS
        .into_iter()
        .filter(|(button, _)| input.button_pressed(Button::Gamepad(*button)))
        .map(|(_, key)| UiInputEvent::Key {
            key,
            modifiers: quasar_ui::Modifiers::NONE,
        })
        .collect()
}

/// X and Y pick things up and put them down as the right button and Shift do.
fn gamepad_drags(input: &FrameInput) -> Vec<UiInputEvent> {
    [
        (GamepadButton::West, quasar_ui::Modifiers::CONTROL),
        (GamepadButton::North, quasar_ui::Modifiers::SHIFT),
    ]
    .into_iter()
    .filter(|(button, _)| input.button_pressed(Button::Gamepad(*button)))
    .map(|(_, modifiers)| UiInputEvent::Key {
        key: UiKey::Activate,
        modifiers,
    })
    .collect()
}

/// The size of the screen in pixels: the window's, or without one the size
/// the UI is made for.
pub fn screen_size(window: Option<&WindowSize>, settings: &UiSettings) -> [u32; 2] {
    match window {
        Some(s) if s.width > 0 && s.height > 0 => [s.width, s.height],
        _ if settings.size.iter().all(|s| *s >= 1.0) => settings.size.map(|s| s as u32),
        _ => [1280, 720],
    }
}

/// `Input`: see the [module docs](self).
#[allow(clippy::too_many_arguments)]
fn respond(
    mut set: ParamSet<(UiEntities, Values)>,
    mut screen: ResMut<UiScreen>,
    settings: Res<UiSettings>,
    root: Res<AssetRoot>,
    time: Res<FrameTime>,
    mut input: ResMut<Input>,
    size: Option<Res<WindowSize>>,
    window: Option<Res<WindowState>>,
    mut requests: Option<ResMut<WindowRequests>>,
    mut actions: MessageWriter<UiAction>,
    mut drags: MessageWriter<UiDragged>,
) {
    let screen = &mut *screen;
    let size = screen_size(size.as_deref(), &settings);
    screen.update(&set.p0(), &settings, &root.0, size);
    if let Some(node) = screen.want_focus.take().and_then(|e| screen.control(e)) {
        screen.ui.focus(Some(node));
        screen.keys = true;
    }
    let captured = window.is_some_and(|w| w.cursor_captured);
    if screen.specs.is_empty() {
        screen.pointer_over = false;
        screen.press = None;
    } else {
        let dt = time.delta.as_secs_f32();
        let events = screen.input(&mut input.0, captured, dt);
        for event in &events {
            drags.write_batch(screen.drag_message(event));
        }
        let (sliders, toggles, boxes, choices) = &mut set.p1();
        // This system doesn't see what it changes itself.
        screen.stale |= !events.is_empty();
        for event in events {
            let (entity, kind) = match event {
                UiEvent::Pressed(action) => {
                    let Some(entity) = Entity::try_from_bits(action.0) else {
                        continue;
                    };
                    (entity, UiActionKind::Clicked)
                }
                UiEvent::Changed { id, value } => {
                    let Some(entity) = screen.entity(id) else {
                        continue;
                    };
                    match value {
                        UiValue::Float(v) => {
                            if let Ok(mut c) = sliders.get_mut(entity) {
                                c.value = v;
                            }
                        }
                        UiValue::Bool(v) => {
                            if let Ok(mut c) = toggles.get_mut(entity) {
                                c.on = v;
                            }
                        }
                        UiValue::UInt(v) => {
                            if let Ok(mut c) = choices.get_mut(entity) {
                                c.chosen = v;
                            }
                        }
                        UiValue::Text(_) | UiValue::Number(_) => {}
                    }
                    (entity, UiActionKind::Changed)
                }
                UiEvent::TextChanged { id, text } => {
                    let Some(entity) = screen.entity(id) else {
                        continue;
                    };
                    // From here on the component has the text.
                    screen.ui.set_edited(id, false);
                    if let Ok(mut c) = boxes.get_mut(entity) {
                        c.text = text;
                    }
                    (entity, UiActionKind::Changed)
                }
                UiEvent::Submitted { id, .. } => {
                    let Some(entity) = screen.entity(id) else {
                        continue;
                    };
                    (entity, UiActionKind::Submitted)
                }
                _ => continue,
            };
            let spec = screen.specs.iter().find(|s| s.entity == entity);
            actions.write(UiAction {
                entity,
                action: spec.map_or("", |s| s.kind.action()).to_owned(),
                kind,
            });
        }
    }
    drags.write_batch(screen.lost_drag());
    let typing = screen.types();
    if let Some(requests) = &mut requests {
        if typing != screen.typing {
            requests.ime_allowed = Some(typing);
        }
        // A menu needs the cursor; the game gets it back afterwards.
        let menu = screen.ui.modal().is_some();
        if menu && captured && !screen.released_cursor {
            requests.cursor_capture = Some(false);
            screen.released_cursor = true;
        } else if !menu && screen.released_cursor {
            requests.cursor_capture = Some(true);
            screen.released_cursor = false;
        }
    }
    screen.typing = typing;
}
