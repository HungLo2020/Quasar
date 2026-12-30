//! The shop's catalogue: 12,000 parts made up from a few words.

/// A part in the shop.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    pub mass: f64,
    /// What it gives, or takes if it is below 0, in kilowatts.
    pub power: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Frame,
    Engine,
    Battery,
    Wheel,
    Seat,
    Lamp,
    Tool,
    Cargo,
}

impl Kind {
    pub const ALL: [Self; 8] = [
        Self::Frame,
        Self::Engine,
        Self::Battery,
        Self::Wheel,
        Self::Seat,
        Self::Lamp,
        Self::Tool,
        Self::Cargo,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Frame => "Frames",
            Self::Engine => "Engines",
            Self::Battery => "Batteries",
            Self::Wheel => "Wheels",
            Self::Seat => "Seats",
            Self::Lamp => "Lamps",
            Self::Tool => "Tools",
            Self::Cargo => "Cargo",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Frame => "panel",
            Self::Engine => "settings",
            Self::Battery => "package",
            Self::Wheel => "circle",
            Self::Seat => "user",
            Self::Lamp => "light",
            Self::Tool => "edit",
            Self::Cargo => "cube",
        }
    }

    /// Length and width, mass and power of a middling one.
    fn usual(self) -> ([f64; 2], f64, f64, &'static [&'static str]) {
        match self {
            Self::Frame => (
                [3.2, 1.2],
                240.0,
                0.0,
                &["Ladder frame", "Tube frame", "Rail"],
            ),
            Self::Engine => (
                [0.9, 0.8],
                160.0,
                90.0,
                &["Petrol engine", "Diesel", "Turbine"],
            ),
            Self::Battery => (
                [0.6, 0.5],
                45.0,
                6.0,
                &["Battery", "Fuel cell", "Capacitor"],
            ),
            Self::Wheel => (
                [0.8, 0.3],
                22.0,
                0.0,
                &["Steel wheel", "Mud wheel", "Slick"],
            ),
            Self::Seat => (
                [0.6, 0.6],
                18.0,
                0.0,
                &["Bucket seat", "Bench", "Gunner's seat"],
            ),
            Self::Lamp => (
                [0.2, 0.2],
                2.0,
                -0.2,
                &["Headlamp", "Searchlight", "Beacon"],
            ),
            Self::Tool => ([0.7, 0.3], 35.0, -4.0, &["Winch", "Crane arm", "Drill"]),
            Self::Cargo => ([1.0, 0.9], 30.0, 0.0, &["Crate", "Water tank", "Roof rack"]),
        }
    }

    pub fn size(self) -> [f64; 2] {
        self.usual().0
    }
}

const MAKERS: [&str; 20] = [
    "Acorn", "Bristow", "Cobalt", "Dunmore", "Ember", "Foxglove", "Granite", "Halcyon", "Ironside",
    "Juniper", "Kestrel", "Larkin", "Meridian", "Northway", "Osprey", "Pike", "Quill", "Rook",
    "Sable", "Tern",
];

/// The whole catalogue. A part's id is its place in it.
pub fn catalogue() -> Vec<Part> {
    let part = |id: u32| {
        let kind = Kind::ALL[id as usize % 8];
        let (_, mass, power, names) = kind.usual();
        let n = id as usize / 8;
        let (name, maker, mark) = (names[n % 3], MAKERS[n / 3 % 20], n / 60 + 1);
        // Later marks are lighter and stronger.
        let better = 1.0 + mark as f64 * 0.02;
        Part {
            id,
            name: format!("{maker} {name} {mark}"),
            kind,
            mass: (mass / better * 10.0).round() / 10.0,
            power: (power * better * 10.0).round() / 10.0,
        }
    };
    (0..12_000).map(part).collect()
}
