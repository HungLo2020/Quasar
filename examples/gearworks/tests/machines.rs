//! Machines, belts, power and pipes, watched and unwatched.
use gearworks::machines::*;

fn rules() -> MachineRules {
    MachineRules::from_json(
        r#"{
        "recipes": {
            "dig": { "makes": { "ore": 1 }, "ticks": 10 },
            "smelt": { "takes": { "ore": 2 }, "makes": { "iron": 1 }, "ticks": 30 },
            "gear": { "takes": { "iron": 2 }, "makes": { "gear": 1 }, "ticks": 10 },
            "burn": { "takes": { "coal": 1 }, "ticks": 100 },
            "pump": { "makes": { "water": 100 }, "ticks": 10 },
            "grow": { "takes": { "water": 50 }, "makes": { "food": 1 }, "ticks": 20 }
        },
        "machines": {
            "drill": { "recipes": ["dig"] },
            "electric_drill": { "recipes": ["dig"], "power": 10 },
            "furnace": { "recipes": ["smelt"] },
            "assembler": { "recipes": ["gear", "smelt"], "power": 20 },
            "generator": { "recipes": ["burn"], "gives": 30 },
            "panel": { "gives": 10 },
            "battery": { "battery": 1000 },
            "pole": {},
            "pump": { "recipes": ["pump"] },
            "farm": { "recipes": ["grow"] },
            "tank": { "tank": 1000 },
            "chest": { "holds": 50 }
        }
    }"#,
    )
    .unwrap()
}

fn new() -> Machines {
    Machines::new(&rules()).unwrap()
}

fn ticks(m: &mut Machines, n: u32) {
    for _ in 0..n {
        m.tick();
    }
}

#[test]
fn a_drill_fills_up_and_waits() {
    let mut m = new();
    let drill = m.add("drill").unwrap();
    ticks(&mut m, 16);
    assert_eq!((m.has(drill, "ore"), m.doing(drill)), (1, Doing::Working));
    assert!(
        (m.progress(drill) - 0.5).abs() < 0.11,
        "{}",
        m.progress(drill)
    );
    ticks(&mut m, 100);
    assert_eq!((m.has(drill, "ore"), m.doing(drill)), (2, Doing::Full));
    let before = m.happened();
    ticks(&mut m, 1000);
    assert_eq!(m.happened(), before);
    assert_eq!(m.take(drill, "ore", 5), 2);
    ticks(&mut m, 11);
    assert_eq!((m.has(drill, "ore"), m.done(drill)), (1, 3));
}

#[test]
fn belts_carry_and_queue_up() {
    let mut m = new();
    let from = m.add("chest").unwrap();
    let to = m.add("chest").unwrap();
    assert_eq!(m.put(from, "ore", 80), 50);
    let kind = BeltKind {
        ticks: 40,
        gap: 10,
        ..BeltKind::default()
    };
    let belt = m.belt(from, to, kind).unwrap();
    ticks(&mut m, 41);
    assert_eq!(m.has(to, "ore"), 1);
    ticks(&mut m, 100);
    assert_eq!(m.has(to, "ore"), 11);
    let places: Vec<f32> = m.on_belt(belt).map(|t| t.2).collect();
    assert_eq!(places.len(), 4);
    assert!(
        places.windows(2).all(|p| (p[0] - p[1] - 0.25).abs() < 0.01),
        "{places:?}"
    );
    // It fills up at the other end.
    m.put(to, "junk", 36);
    ticks(&mut m, 300);
    assert_eq!((m.has(to, "ore"), m.on_belt(belt).count()), (14, 4));
    let places: Vec<f32> = m.on_belt(belt).map(|t| t.2).collect();
    assert_eq!(places, [1.0, 0.75, 0.5, 0.25]);
    m.take(to, "junk", 2);
    ticks(&mut m, 30);
    assert_eq!(m.has(to, "ore"), 16);
    let all = m.has(from, "ore") + m.has(to, "ore") + m.on_belt(belt).count() as u32;
    assert_eq!(all, 50);
    // Everything comes back.
    let left = m.remove(from);
    assert_eq!(left, [("ore".to_owned(), 34)]);
    assert_eq!((m.len(), m.belts().count()), (1, 0));
    assert!(!m.contains(from));
}

#[test]
fn things_are_shared_out_and_only_where_they_are_of_use() {
    let mut m = new();
    let chest = m.add("chest").unwrap();
    m.put(chest, "junk", 5);
    m.put(chest, "ore", 40);
    let furnaces = [(); 4].map(|()| m.add("furnace").unwrap());
    for f in furnaces {
        m.belt(
            chest,
            f,
            BeltKind {
                ticks: 5,
                gap: 5,
                ..BeltKind::default()
            },
        )
        .unwrap();
    }
    ticks(&mut m, 400);
    let done: Vec<u64> = furnaces.iter().map(|f| m.done(*f)).collect();
    assert_eq!(done, [2, 2, 2, 2]);
    assert_eq!(m.has(chest, "junk"), 5);
    let filtered = m.add("chest").unwrap();
    let only = Some("junk".to_owned());
    m.belt(
        chest,
        filtered,
        BeltKind {
            only,
            load: 100,
            ..BeltKind::default()
        },
    )
    .unwrap();
    ticks(&mut m, 100);
    assert_eq!(m.holds(filtered), [("junk".to_owned(), 5)]);
}

#[test]
fn too_little_power_makes_all_slower() {
    let mut m = new();
    let drills = [(); 4].map(|()| m.add("electric_drill").unwrap());
    let panels = [(); 2].map(|()| m.add("panel").unwrap());
    let pole = m.add("pole").unwrap();
    ticks(&mut m, 50);
    assert_eq!(m.doing(drills[0]), Doing::NoPower);
    for one in drills.into_iter().chain(panels) {
        m.wire(pole, one).unwrap();
        m.wire(pole, one).unwrap();
    }
    let chest = m.add("chest").unwrap();
    for d in drills {
        m.belt(
            d,
            chest,
            BeltKind {
                ticks: 1,
                gap: 1,
                ..BeltKind::default()
            },
        )
        .unwrap();
    }
    // New wires count from the next tick on.
    ticks(&mut m, 201);
    let power = m.power(pole).unwrap();
    assert_eq!((power.supply, power.demand, power.speed), (20, 40, 0.5));
    assert_eq!(m.made_and_used("ore").0, 40);
    // At night.
    m.set_gives(panels[0], 0);
    m.set_gives(panels[1], 0);
    ticks(&mut m, 100);
    assert_eq!(m.made_and_used("ore").0, 40);
    m.set_gives(panels[1], 100);
    ticks(&mut m, 21);
    assert_eq!(m.made_and_used("ore").0, 48);
    // A cut wire.
    m.unwire(pole, drills[0]);
    assert_eq!(m.power(drills[0]).unwrap().supply, 0);
    ticks(&mut m, 20);
    assert_eq!(m.power(pole).unwrap().demand, 30);
    let done: Vec<u64> = drills.iter().map(|d| m.done(*d)).collect();
    assert_eq!(done, [12, 14, 14, 14]);
}

#[test]
fn batteries_last_through_the_night() {
    let mut m = new();
    let panel = m.add("panel").unwrap();
    let battery = m.add("battery").unwrap();
    let drill = m.add("electric_drill").unwrap();
    m.set_gives(panel, 30);
    m.wire(panel, battery).unwrap();
    m.wire(battery, drill).unwrap();
    let chest = m.add("chest").unwrap();
    m.belt(drill, chest, BeltKind::default()).unwrap();
    ticks(&mut m, 100);
    assert_eq!(m.power(battery).unwrap().charge, 1000);
    m.set_gives(panel, 0);
    ticks(&mut m, 60);
    let power = m.power(battery).unwrap();
    assert_eq!(power.speed, 1.0);
    assert!((390..=420).contains(&power.charge), "{power:?}");
    ticks(&mut m, 100);
    assert_eq!(m.doing(drill), Doing::NoPower);
    assert!(m.power(battery).unwrap().charge < 10);
}

#[test]
fn generators_burn_while_there_is_fuel() {
    let mut m = new();
    let generator = m.add("generator").unwrap();
    let drill = m.add("electric_drill").unwrap();
    let chest = m.add("chest").unwrap();
    m.belt(drill, chest, BeltKind::default()).unwrap();
    m.wire(generator, drill).unwrap();
    assert_eq!(m.put(generator, "coal", 9), 2);
    ticks(&mut m, 500);
    assert_eq!(m.doing(generator), Doing::Lacks);
    assert_eq!(m.doing(drill), Doing::NoPower);
    assert!((19..=20).contains(&m.done(drill)), "{}", m.done(drill));
}

#[test]
fn pipes_share_what_is_in_them() {
    let mut m = new();
    let pump = m.add("pump").unwrap();
    let tank = m.add("tank").unwrap();
    let farms = [(); 3].map(|()| m.add("farm").unwrap());
    m.pipe(pump, tank, "water", 100).unwrap();
    for f in farms {
        m.pipe(tank, f, "water", 100).unwrap();
    }
    ticks(&mut m, 55);
    assert!(
        farms.iter().all(|f| m.done(*f) >= 1),
        "{:?}",
        farms.map(|f| m.done(f))
    );
    ticks(&mut m, 1000);
    // The farms are full, and so are the pipes.
    assert_eq!(m.piped(tank, "water"), Some((1400, 1400)));
    assert_eq!(m.doing(pump), Doing::Full);
    assert_eq!(m.doing(farms[0]), Doing::Full);
    m.take(farms[0], "food", 2);
    ticks(&mut m, 30);
    assert_eq!(m.done(farms[0]), 3);
    // Two halves, each with its part.
    m.unpipe(tank, farms[2], "water");
    assert_eq!(m.piped(farms[2], "water"), None);
    let (amount, room) = m.piped(tank, "water").unwrap();
    assert_eq!(room, 1300);
    assert!(amount <= 1300);
    m.remove(tank);
    assert_eq!(m.piped(pump, "water"), None);
}

/// A base with some of everything.
fn base(m: &mut Machines, size: u32) {
    for i in 0..size {
        let pole = m.add("pole").unwrap();
        let generator = m.add("generator").unwrap();
        let coal = m.add("chest").unwrap();
        m.put(coal, "coal", 10 + i % 7);
        m.belt(coal, generator, BeltKind::default()).unwrap();
        let battery = m.add("battery").unwrap();
        for one in [generator, battery] {
            m.wire(pole, one).unwrap();
        }
        let end = m.add("chest").unwrap();
        let gears = m.add("assembler").unwrap();
        m.wire(pole, gears).unwrap();
        m.set_recipe(gears, Some("gear")).unwrap();
        for _ in 0..3 {
            let furnace = m.add("furnace").unwrap();
            let kind = BeltKind {
                ticks: 15 + i % 11,
                gap: 3,
                ..BeltKind::default()
            };
            m.belt(furnace, gears, kind.clone()).unwrap();
            for _ in 0..2 {
                let drill = m.add("electric_drill").unwrap();
                m.wire(pole, drill).unwrap();
                m.belt(drill, furnace, kind.clone()).unwrap();
            }
        }
        m.belt(gears, end, BeltKind::default()).unwrap();
    }
}

#[test]
fn it_is_the_same_unwatched_saved_and_loaded() {
    let mut watched = new();
    base(&mut watched, 20);
    let mut away = watched.clone();
    let mut saved = watched.clone();
    for i in 0..5000 {
        watched.tick();
        for id in watched.iter().take(5) {
            let _ = (watched.progress(id), watched.doing(id), watched.power(id));
        }
        saved.tick();
        if i % 700 == 0 {
            saved = Machines::from_json(&rules(), &saved.to_json()).unwrap();
        }
    }
    while away.run(5000 - away.now(), 1000) > 0 {}
    assert!(
        watched.made_and_used("gear").0 > 100,
        "{:?}",
        watched.made_and_used("gear")
    );
    assert_eq!(watched.to_json(), saved.to_json());
    assert_eq!(watched.fingerprint(), away.fingerprint());
}

#[test]
fn nothing_gets_lost_when_all_is_torn_down_at_random() {
    let mut m = new();
    base(&mut m, 6);
    let mut seed = 7u32;
    let mut ids: Vec<_> = m.iter().collect();
    while !ids.is_empty() {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let at = (seed >> 8) as usize % ids.len();
        let id = ids.swap_remove(at);
        let ore = |m: &Machines| {
            let (made, used) = m.made_and_used("ore");
            made - used
        };
        let there = |m: &Machines| -> u64 {
            let inside: u64 = m
                .iter()
                .flat_map(|i| [m.holds(i), m.stock(i)])
                .flatten()
                .filter(|c| c.0 == "ore")
                .map(|c| u64::from(c.1))
                .sum();
            let on: u64 = m
                .belts()
                .map(|b| m.on_belt(b.0).filter(|t| t.0 == "ore").count() as u64)
                .sum();
            inside + on
        };
        ticks(&mut m, 40);
        let gone = ore(&m) - there(&m);
        // Of what it worked on it was used already.
        let working = m.doing(id) == Doing::Working && m.recipe(id) == Some("smelt");
        let back = m
            .remove(id)
            .iter()
            .filter(|c| c.0 == "ore")
            .map(|c| u64::from(c.1))
            .sum::<u64>();
        assert_eq!(
            ore(&m) - there(&m) - gone + if working { 2 } else { 0 },
            back
        );
    }
    assert!(m.is_empty());
    let before = m.happened();
    ticks(&mut m, 2);
    ticks(&mut m, 500);
    assert!(m.happened() - before < 3000);
}

#[test]
fn rules_can_change() {
    let mut m = new();
    base(&mut m, 3);
    ticks(&mut m, 333);
    let mut rules = rules();
    rules.machines.remove("generator");
    rules.recipes.get_mut("dig").unwrap().ticks = 5;
    rules.machines.get_mut("electric_drill").unwrap().power = 0;
    rules.machines.get_mut("furnace").unwrap().power = 3;
    rules
        .machines
        .insert("a_new_one".to_owned(), MachineKind::default());
    let count = m.len();
    let mut other = Machines::from_json(&rules, &m.to_json()).unwrap();
    m.set_rules(&rules).unwrap();
    assert_eq!(m.len(), count - 3);
    m.run(400, u64::MAX);
    other.run(400, u64::MAX);
    assert_eq!(m.fingerprint(), other.fingerprint());
    let furnace = m.iter().find(|i| m.kind(*i) == Some("furnace")).unwrap();
    assert!(m.power(furnace).is_some());
}

#[test]
fn mistakes_are_named() {
    let bad = r#"{ "machines": { "drill": { "recipes": ["dg"] } } }"#;
    let error = MachineRules::from_json(bad).unwrap_err().to_string();
    assert_eq!(
        error,
        "machine rules: machine 'drill': there is no recipe 'dg'"
    );
    let mut m = new();
    assert_eq!(m.add("dril"), Err(MachineError::Unknown("dril".to_owned())));
    let drill = m.add("drill").unwrap();
    assert_eq!(m.wire(drill, drill), Err(MachineError::Itself));
    assert!(m.set_recipe(drill, Some("smelt")).is_err());
    let text = m.to_json().replace("\"kind\":3", "\"kind\":300");
    assert!(Machines::from_json(&rules(), &text).is_err());
}
