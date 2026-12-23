//! A small factory game seen from above. What the machines can do is in
//! `assets/machines.json`, the first factory and the land are in
//! `scenes/gearworks.scene.json`, and what is left for code is building,
//! and showing what goes on.
use factory::*;
use quasar::math::{Quat, Vec3};
use quasar::prelude::*;
use quasar::scene::{AssetFiles, Scene};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub mod factory;
pub mod machines;
pub mod measure;

/// Ground with something to dig for.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Field {
    /// `iron` or `coal`.
    pub of: String,
    pub radius: f32,
}

/// What a click does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Drill,
    Furnace,
    Assembler,
    Generator,
    Chest,
    Battery,
    Pole,
    Belt,
    Remove,
}

impl Tool {
    pub const ALL: [Self; 9] = [
        Self::Drill,
        Self::Furnace,
        Self::Assembler,
        Self::Generator,
        Self::Chest,
        Self::Battery,
        Self::Pole,
        Self::Belt,
        Self::Remove,
    ];

    /// The kind of machine that it places.
    fn kind(self, ground: Option<&str>) -> Option<&'static str> {
        match self {
            Self::Drill => match ground? {
                "iron" => Some("iron drill"),
                _ => Some("coal drill"),
            },
            Self::Furnace => Some("furnace"),
            Self::Assembler => Some("assembler"),
            Self::Generator => Some("generator"),
            Self::Chest => Some("chest"),
            Self::Battery => Some("battery"),
            Self::Pole => Some("pole"),
            Self::Belt | Self::Remove => None,
        }
    }

    fn says(self) -> &'static str {
        match self {
            Self::Drill => "Drill: place it on ore or coal",
            Self::Furnace => "Furnace: 2 ore to a plate",
            Self::Assembler => "Assembler: 2 plates to a gear",
            Self::Generator => "Generator: burns coal",
            Self::Chest => "Chest",
            Self::Battery => "Battery: fills up when there is power left",
            Self::Pole => "Pole: gives power to all that is near",
            Self::Belt => "Belt: click where it starts, then where it ends",
            Self::Remove => "Remove",
        }
    }
}

/// What the player is up to (a resource).
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct Hands {
    pub tool: Tool,
    /// Where the mouse points.
    pub at: Vec3,
    /// Where a belt starts.
    pub from: Option<Entity>,
}

/// How far a pole reaches, and how long a belt may be.
const REACH: f32 = 9.0;
const LONGEST: f32 = 16.0;

/// The game, without its scene.
#[derive(Clone)]
pub struct Gearworks;

/// A picture of a belt, or of a wire.
#[derive(Component)]
struct Line;

/// A picture of something on a belt.
#[derive(Component)]
struct Cargo;

/// Belts that are drawn, with their ends (a resource).
#[derive(Resource, Default)]
struct Drawn {
    changes: Option<(Entity, u64, usize)>,
    belts: Vec<(BeltId, Vec3, Vec3)>,
}

impl Plugin for Gearworks {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin)
            .insert_resource(AssetRoot::folder(assets()))
            .add_plugins((MachinesPlugin, StandardRenderPlugin::default()))
            .init_resource::<Hands>()
            .init_resource::<Drawn>()
            .add_systems(Startup, paint_fields)
            .add_systems(Frame, (look, choose, build, tell).chain())
            .add_systems(FixedTick, pan)
            .add_systems(PostTick, (dress, draw_lines, carry).chain());
        app.set_clock(Clock::new(60.0, 8));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Field>()
            .with_default::<Field>();
    }
}

pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

/// The game with its scene loaded, or as it was left in the folder `saves`.
pub fn app(saves: Option<&Path>) -> Result<App, String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/scenes/gearworks.scene.json");
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let scene = Scene::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
    let mut app = App::new();
    app.add_plugins(Gearworks);
    let assets = AssetFiles::folder(assets());
    quasar::scene::ecs::instantiate(app.world_mut(), &scene, &assets).map_err(|e| e.to_string())?;
    if let Some(folder) = saves {
        app.add_plugins(SavesPlugin::new(folder))
            .add_systems(Frame, save);
        let known = app.world().resource::<Saves>().list();
        if known.iter().any(|s| s.slot == "factory") {
            quasar::systems::saves::load_now(app.world_mut(), "factory")?;
        } else {
            let mut saves = app.world_mut().resource_mut::<Saves>();
            saves.start("factory", "Factory");
        }
    }
    Ok(app)
}

/// F5 saves.
fn save(input: Res<Input>, mut saves: ResMut<Saves>) {
    if input.0.pressed(Key::F5) {
        saves.save();
    }
}

/// The belt that fits between two places: four units a second, two things
/// a unit.
pub fn belt_between(a: Vec3, b: Vec3) -> BeltKind {
    BeltKind {
        ticks: (a.distance(b) * 15.0).max(8.0) as u32,
        gap: 8,
        ..BeltKind::default()
    }
}

/// The part of `things.png` with a machine or a thing in it.
fn picture(name: &str) -> [f32; 4] {
    const NAMES: [&str; 12] = [
        "iron drill",
        "coal drill",
        "furnace",
        "assembler",
        "generator",
        "chest",
        "battery",
        "pole",
        "ore",
        "coal",
        "plate",
        "gear",
    ];
    let at = NAMES.iter().position(|n| *n == name).unwrap_or(5);
    [(at % 8 * 16) as f32, (at / 8 * 16) as f32, 16.0, 16.0]
}

/// `Startup`: speckles where there is something to dig for.
fn paint_fields(fields: Query<(&Field, &Transform)>, mut commands: Commands) {
    for (field, at) in &fields {
        let far = field.radius.ceil() as i32;
        for (x, y) in (-far..=far).flat_map(|x| (-far..=far).map(move |y| (x, y))) {
            // A ragged edge, always the same.
            let rough = ((x * 7 + y * 13).rem_euclid(5)) as f32 * 0.25;
            if ((x * x + y * y) as f32).sqrt() > field.radius - rough {
                continue;
            }
            let shade = 0.85 + ((x * 3 + y * 5).rem_euclid(4)) as f32 * 0.06;
            let color = if field.of == "iron" {
                [0.4, 0.48, 0.58]
            } else {
                [0.17, 0.17, 0.2]
            };
            let [r, g, b] = color.map(|c| c * shade);
            let sprite = Sprite {
                tint: [r, g, b, 1.0],
                ..Sprite::default()
            };
            let place = at.translation + Vec3::new(x as f32, y as f32, 0.0);
            commands.spawn((sprite, Transform::from_translation(place)));
        }
    }
}

type Eyes<'w, 's> = Query<'w, 's, (&'static mut Camera, &'static GlobalTransform)>;

/// `FixedTick`: moves the camera.
fn pan(input: Res<Input>, clock: Res<Clock>, mut cameras: Query<(&mut Transform, &Camera)>) {
    let held = |keys: [Key; 2]| f32::from(keys.iter().any(|k| input.0.held(*k)));
    let x = held([Key::KeyD, Key::ArrowRight]) - held([Key::KeyA, Key::ArrowLeft]);
    let y = held([Key::KeyW, Key::ArrowUp]) - held([Key::KeyS, Key::ArrowDown]);
    let time = clock.step_duration().as_secs_f32();
    for (mut place, camera) in &mut cameras {
        if let Projection::Orthographic { height, .. } = camera.projection
            && (x, y) != (0.0, 0.0)
        {
            place.translation += Vec3::new(x, y, 0.0) * time * height * 0.8;
        }
    }
}

/// `Frame`: brings the camera closer, and finds out where the mouse points.
fn look(
    input: Res<Input>,
    size: Option<Res<WindowSize>>,
    mut cameras: Eyes,
    mut hands: ResMut<Hands>,
) {
    let input = &input.0;
    let size = size.map_or([1280.0, 720.0], |s| {
        [s.width.max(1) as f32, s.height.max(1) as f32]
    });
    for (mut camera, at) in &mut cameras {
        if let Projection::Orthographic { height, .. } = &mut camera.projection {
            let wheel = input.scroll_lines().1 as f32;
            if wheel != 0.0 {
                *height = (*height * 0.9f32.powf(wheel)).clamp(10.0, 90.0);
            }
        }
        if let Some((x, y)) = input.cursor_physical() {
            let point = camera.ray(at, [x as f32, y as f32], size).0;
            hands.at = Vec3::new(point.x.round(), point.y.round(), 0.0);
        }
    }
}

fn choose(input: Res<Input>, mut hands: ResMut<Hands>) {
    const KEYS: [Key; 9] = [
        Key::Digit1,
        Key::Digit2,
        Key::Digit3,
        Key::Digit4,
        Key::Digit5,
        Key::Digit6,
        Key::Digit7,
        Key::Digit8,
        Key::Digit9,
    ];
    for (key, tool) in KEYS.into_iter().zip(Tool::ALL) {
        if input.0.pressed(key) {
            hands.tool = tool;
            hands.from = None;
        }
    }
}

type Built<'a> = (Entity, &'a Machine, &'a InFactory, &'a Transform);

/// The machine at a place, if there is one.
fn there<'a>(built: &'a Query<Built>, at: Vec3, near: f32) -> Option<Built<'a>> {
    let far = |t: &Transform| (t.translation - at).abs().max_element();
    built.iter().find(|(.., t)| far(t) < near)
}

type Marks<'w, 's> = Query<
    'w,
    's,
    (&'static Name, &'static mut Transform, &'static mut Sprite),
    (Without<Machine>, Without<Field>),
>;

/// `Frame`: a click places, connects or removes.
fn build(
    input: Res<Input>,
    mut hands: ResMut<Hands>,
    built: Query<Built>,
    fields: Query<(&Field, &Transform)>,
    mut factories: Query<&mut Factory>,
    mut marks: Marks,
    mut commands: Commands,
) {
    let at = hands.at;
    let ground = fields
        .iter()
        .find(|(f, t)| t.translation.distance(at) < f.radius);
    let kind = hands.tool.kind(ground.map(|(f, _)| f.of.as_str()));
    let on = there(&built, at, 1.5);
    let is_free = there(&built, at, 1.9).is_none();
    let from = hands.from.and_then(|e| built.get(e).ok());
    let reaches = from.is_none_or(|(.., t)| t.translation.distance(at) <= LONGEST);
    let fits = match hands.tool {
        Tool::Remove => on.is_some(),
        Tool::Belt => on.is_some_and(|o| Some(o.0) != hands.from) && reaches,
        _ => kind.is_some() && is_free,
    };
    for (name, mut place, mut sprite) in &mut marks {
        if name.as_str() == "aim" {
            place.translation = on
                .filter(|_| kind.is_none())
                .map_or(at, |o| o.3.translation);
            sprite.tint = if fits {
                [0.6, 1.0, 0.6, 0.35]
            } else {
                [1.0, 0.4, 0.3, 0.3]
            };
        } else if name.as_str() == "thread" {
            sprite.size[0] = 0.0;
            if let Some((.., t)) = from {
                stretch(&mut place, &mut sprite, t.translation, at);
            }
        }
    }
    let Ok(mut factory) = factories.single_mut() else {
        return;
    };
    if input.0.mouse_pressed(MouseButton::Right) {
        hands.from = None;
    }
    if !input.0.mouse_pressed(MouseButton::Left) || !fits {
        return;
    }
    if let Some(kind) = kind {
        let place = Transform::from_translation(at);
        commands.spawn((Machine::new(kind), place, Persistent));
        return;
    }
    let Some((entity, _, end, place)) = on else {
        return;
    };
    match (hands.tool, from) {
        (Tool::Remove, _) => commands.entity(entity).despawn(),
        (_, None) => hands.from = Some(entity),
        (_, Some((_, _, start, t))) => {
            let belt = belt_between(t.translation, place.translation);
            if let Err(e) = factory.belt(start.0, end.0, belt) {
                eprintln!("a belt: {e}");
            }
            hands.from = None;
        }
    }
}

/// `PostTick`: gives new machines their looks and their power, and shows
/// how all of them are.
fn dress(
    new: Query<Built, Added<InFactory>>,
    all: Query<Built>,
    mut factories: Query<&mut Factory>,
    mut looks: Query<(&MachineState, &mut Sprite), With<Machine>>,
    mut commands: Commands,
) {
    for (entity, machine, id, at) in &new {
        let sprite = Sprite {
            image: "things.png".into(),
            area: picture(&machine.kind),
            smooth: false,
            size: [2.0, 2.0],
            layer: 5,
            ..Sprite::default()
        };
        commands.entity(entity).insert(sprite);
        let Ok(mut factory) = factories.single_mut() else {
            continue;
        };
        // From a scene or a save it has its wires.
        if factory.wires().any(|(a, b)| a == id.0 || b == id.0) {
            continue;
        }
        let mut near: Vec<_> = all
            .iter()
            .filter(|(e, m, ..)| *e != entity && (machine.kind == "pole" || m.kind == "pole"))
            .map(|(_, m, id, t)| (t.translation.distance(at.translation), m, id.0))
            .filter(|n| n.0 <= REACH)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        if machine.kind != "pole" {
            // The closest pole is enough.
            near.truncate(1);
        }
        for (_, other, other_id) in near {
            let needs = ["chest", "coal drill"];
            if [&machine.kind, &other.kind]
                .iter()
                .any(|k| needs.contains(&k.as_str()))
            {
                continue;
            }
            let has_wire = other.kind != "pole"
                && factory.wires().any(|(a, b)| a == other_id || b == other_id);
            if !has_wire && let Err(e) = factory.wire(id.0, other_id) {
                eprintln!("a wire: {e}");
            }
        }
    }
    for (state, mut sprite) in &mut looks {
        let light = match state.doing {
            Doing::Working => 0.9 + 0.1 * (state.progress * std::f32::consts::TAU).cos(),
            Doing::NoPower => 0.35,
            Doing::Stands => 1.0,
            _ => 0.65,
        };
        let tint = [light, light, light, 1.0];
        if sprite.tint != tint {
            sprite.tint = tint;
        }
    }
}

/// Lays a sprite from one place to another.
fn stretch(place: &mut Transform, sprite: &mut Sprite, a: Vec3, b: Vec3) {
    let way = b - a;
    place.translation = (a + b) / 2.0;
    place.rotation = Quat::from_rotation_z(way.y.atan2(way.x));
    sprite.size[0] = way.length();
}

/// `PostTick`: draws belts and wires again when some came or went.
fn draw_lines(
    factories: Query<(Entity, &Factory)>,
    machines: Query<(&InFactory, &Transform)>,
    old: Query<Entity, With<Line>>,
    mut drawn: ResMut<Drawn>,
    mut commands: Commands,
) {
    let Ok((entity, factory)) = factories.single() else {
        return;
    };
    let now = Some((entity, factory.changes(), machines.iter().len()));
    if drawn.changes == now {
        return;
    }
    drawn.changes = now;
    drawn.belts.clear();
    for line in &old {
        commands.entity(line).despawn();
    }
    let places: HashMap<_, _> = machines
        .iter()
        .map(|(id, t)| (id.0, t.translation))
        .collect();
    let ends = |a, b| Some((*places.get(&a)?, *places.get(&b)?));
    let mut line = |a: Vec3, b: Vec3, width: f32, tint: [f32; 4], layer: i32| {
        let (mut place, mut sprite) = (Transform::IDENTITY, Sprite::default());
        (sprite.size[1], sprite.tint, sprite.layer) = (width, tint, layer);
        stretch(&mut place, &mut sprite, a, b);
        commands.spawn((Line, sprite, place));
    };
    for (id, from, to) in factory.belts() {
        if let Some((a, b)) = ends(from, to) {
            line(a, b, 0.9, [0.16, 0.16, 0.18, 1.0], 1);
            line(a, b, 0.66, [0.3, 0.3, 0.33, 1.0], 2);
            drawn.belts.push((id, a, b));
        }
    }
    for (from, to) in factory.wires() {
        if let Some((a, b)) = ends(from, to) {
            line(a, b, 0.09, [0.85, 0.5, 0.25, 0.9], 6);
        }
    }
}

type Moved<'w, 's> = Query<'w, 's, (&'static mut Transform, &'static mut Sprite), With<Cargo>>;

/// `PostTick`: shows what is on the belts.
fn carry(factories: Query<&Factory>, drawn: Res<Drawn>, mut cargo: Moved, mut commands: Commands) {
    let Ok(factory) = factories.single() else {
        return;
    };
    let things = drawn.belts.iter().flat_map(|(id, a, b)| {
        let on = factory.on_belt(*id);
        on.map(move |(item, _, part)| (picture(item), a.lerp(*b, part)))
    });
    let mut pictures = cargo.iter_mut();
    for (area, at) in things {
        if let Some((mut place, mut sprite)) = pictures.next() {
            place.translation = at;
            if sprite.area != area || sprite.size[0] == 0.0 {
                sprite.area = area;
                sprite.size = [0.8, 0.8];
            }
        } else {
            let sprite = Sprite {
                image: "things.png".into(),
                area,
                smooth: false,
                size: [0.8, 0.8],
                layer: 3,
                ..Sprite::default()
            };
            commands.spawn((Cargo, sprite, Transform::from_translation(at)));
        }
    }
    for (_, mut sprite) in pictures {
        if sprite.size[0] != 0.0 {
            sprite.size = [0.0, 0.0];
        }
    }
}

/// `Frame`: writes what there is to know.
fn tell(
    hands: Res<Hands>,
    factories: Query<&Factory>,
    built: Query<Built>,
    mut labels: Query<(&Name, &mut UiLabel)>,
) {
    let Ok(factory) = factories.single() else {
        return;
    };
    // All nets together.
    let mut nets = HashMap::new();
    for (_, m, id, _) in &built {
        if m.kind == "pole"
            && let Some(power) = factory.power(id.0)
        {
            nets.insert((power.supply, power.demand, power.charge), power.speed);
        }
    }
    let supply: u64 = nets.keys().map(|n| n.0).sum();
    let demand: u64 = nets.keys().map(|n| n.1).sum();
    let minutes = factory.now() as f32 / 3600.0;
    let gears = factory.made_and_used("gear").0;
    let mut state = format!(
        "{gears} gears, {:.1} a minute\nPower {supply} of {demand} needed",
        gears as f32 / minutes.max(0.1)
    );
    if let Some((_, machine, id, _)) = there(&built, hands.at, 1.1) {
        let doing = match factory.doing(id.0) {
            Doing::Off => "is off",
            Doing::Working => "works",
            Doing::NoPower => "has no power",
            Doing::Lacks => "waits for something",
            Doing::Full => "is full",
            Doing::Stands => "",
        };
        state += &format!("\n\n{} {doing}", machine.kind);
        for (item, n) in factory.stock(id.0).into_iter().chain(factory.holds(id.0)) {
            state += &format!("\n{n} {item}");
        }
    }
    let at = Tool::ALL.iter().position(|t| *t == hands.tool).unwrap_or(0) + 1;
    let tools = format!("{at}  {}", hands.tool.says());
    for (name, mut label) in &mut labels {
        let text = match name.as_str() {
            "state" => &state,
            "tools" => &tools,
            _ => continue,
        };
        if label.text != *text {
            label.text.clone_from(text);
        }
    }
}
