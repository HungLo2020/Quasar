#![allow(dead_code)]
use std::time::Instant;
const N: usize = 50_000;
const REPS: usize = 21;
const CHURN_EVERY: usize = 7;

fn median(mut v: Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }
fn time<F: FnMut()>(mut f: F) -> f64 { let mut s = Vec::new(); for _ in 0..REPS { let t = Instant::now(); f(); s.push(t.elapsed().as_nanos() as f64); } median(s) }
fn report(name: &str, lin: f64, ord: f64, churn: f64, in_order: bool, n: usize) {
    println!("{name:10} linear {:6.2} ns/ent | tick-order {:6.2} ns/ent | churn {:7.1} us per {} despawn+spawn | native order == spawn order after churn: {in_order}",
        lin / n as f64, ord / n as f64, churn / 1000.0, N / CHURN_EVERY);
}


// Generic microbenchmark: 50,000 entities in four archetypes, 1 in 7
// despawned and replaced before measuring. "Tick order" walks an
// insertion-ordered list and updates each entity through a lookup.
mod bev {
    use quasar_ecs::prelude::*;
    #[derive(Component, Clone, Copy)] pub struct Pos(pub [f32; 3]);
    #[derive(Component, Clone, Copy)] pub struct Vel(pub [f32; 3]);
    #[derive(Component, Clone, Copy)] pub struct Seq(pub u64);
    #[derive(Component)] pub struct K0; #[derive(Component)] pub struct K1;
    #[derive(Component)] pub struct K2; #[derive(Component)] pub struct K3;
    #[derive(Component)] pub struct Big(pub [u8; 64]);
    pub struct Tick;
    fn spawn(w: &mut World, i: u64) -> Entity {
        let b = (Pos([0.0; 3]), Vel([1.0, 0.5, 0.25]), Seq(i), InOrder::<Tick>::new());
        match i % 4 { 0 => w.spawn((b, K0)).id(), 1 => w.spawn((b, K1, Big([0; 64]))).id(), 2 => w.spawn((b, K2)).id(), _ => w.spawn((b, K3, Big([0; 64]))).id() }
    }
    pub fn run() {
        let mut w = World::new();
        w.init_resource::<EntityOrder<Tick>>();
        let mut order: Vec<Entity> = (0..super::N as u64).map(|i| spawn(&mut w, i)).collect();
        let mut next = super::N as u64;
        let mut q = w.query::<(&mut Pos, &Vel)>();
        let churn = super::time(|| {
            let mut kept = Vec::with_capacity(order.len());
            for (i, e) in order.iter().enumerate() { if i % super::CHURN_EVERY == 0 { w.despawn(*e); } else { kept.push(*e); } }
            let removed = order.len() - kept.len();
            for _ in 0..removed { kept.push(spawn(&mut w, next)); next += 1; }
            order = kept;
        });
        let lin = super::time(|| { for (mut p, v) in q.iter_mut(&mut w) { p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } });
        let ord = super::time(|| { for e in &order { let (mut p, v) = q.get_mut(&mut w, *e).unwrap(); p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } });
        let many = super::time(|| {
            let list = w.resource::<EntityOrder<Tick>>().to_vec();
            let mut it = q.iter_many_mut(&mut w, list.iter().copied());
            while let Some(Ok((mut p, v))) = it.fetch_next() { p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; }
        });
        println!("quasar-ecs tick-order via EntityOrder + iter_many_mut {:6.2} ns/ent", many / order.len() as f64);
        let major = super::time(|| {
            run_in_order::<Tick>(&mut w, |w, e| { let mut em = w.entity_mut(e); let v = *em.get::<Vel>().unwrap(); let mut p = em.get_mut::<Pos>().unwrap(); p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; });
        });
        println!("quasar-ecs entity-major run_in_order {:6.2} ns/ent", major / order.len() as f64);
        let listed: Vec<u64> = w.resource::<EntityOrder<Tick>>().iter().map(|e| w.get::<Seq>(e).unwrap().0).collect();
        println!("quasar-ecs EntityOrder keeps spawn order after churn: {}", listed.windows(2).all(|p| p[0] < p[1]));
        let mut sq = w.query::<&Seq>();
        let seqs: Vec<u64> = sq.iter(&w).map(|s| s.0).collect();
        super::report("bevy_ecs", lin, ord, churn, seqs.windows(2).all(|p| p[0] < p[1]), order.len());
    }
}

#[cfg(feature = "compare")]
mod hec {
    use hecs::*;
    #[derive(Clone, Copy)] pub struct Pos(pub [f32; 3]);
    #[derive(Clone, Copy)] pub struct Vel(pub [f32; 3]);
    pub struct Seq(pub u64); pub struct K0; pub struct K1; pub struct K2; pub struct K3; pub struct Big(pub [u8; 64]);
    fn spawn(w: &mut World, i: u64) -> Entity {
        let (a, b, c) = (Pos([0.0; 3]), Vel([1.0, 0.5, 0.25]), Seq(i));
        match i % 4 { 0 => w.spawn((a, b, c, K0)), 1 => w.spawn((a, b, c, K1, Big([0; 64]))), 2 => w.spawn((a, b, c, K2)), _ => w.spawn((a, b, c, K3, Big([0; 64]))) }
    }
    pub fn run() {
        let mut w = World::new();
        let mut order: Vec<Entity> = (0..super::N as u64).map(|i| spawn(&mut w, i)).collect();
        let mut next = super::N as u64;
        let churn = super::time(|| {
            let mut kept = Vec::with_capacity(order.len());
            for (i, e) in order.iter().enumerate() { if i % super::CHURN_EVERY == 0 { w.despawn(*e).unwrap(); } else { kept.push(*e); } }
            let removed = order.len() - kept.len();
            for _ in 0..removed { kept.push(spawn(&mut w, next)); next += 1; }
            order = kept;
        });
        let lin = super::time(|| { for (p, v) in w.query_mut::<(&mut Pos, &Vel)>() { p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } });
        let ord = super::time(|| { for e in &order { let (p, v) = w.query_one_mut::<(&mut Pos, &Vel)>(*e).unwrap(); p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } });
        let view = super::time(|| { let mut vw = w.view_mut::<(&mut Pos, &Vel)>(); for e in &order { let (p, v) = vw.get_mut(*e).unwrap(); p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } });
        println!("hecs       tick-order via view_mut {:6.2} ns/ent", view / order.len() as f64);
        let seqs: Vec<u64> = w.query_mut::<&Seq>().into_iter().map(|s| s.0).collect();
        super::report("hecs", lin, ord, churn, seqs.windows(2).all(|p| p[0] < p[1]), order.len());
    }
}

#[cfg(feature = "compare")]
mod ship {
    use shipyard::*;
    #[derive(Component, Clone, Copy)] pub struct Pos(pub [f32; 3]);
    #[derive(Component, Clone, Copy)] pub struct Vel(pub [f32; 3]);
    #[derive(Component)] pub struct Seq(pub u64);
    #[derive(Component)] pub struct Big(pub [u8; 64]);
    fn spawn(w: &mut World, i: u64) -> EntityId {
        let (a, b, c) = (Pos([0.0; 3]), Vel([1.0, 0.5, 0.25]), Seq(i));
        if i % 2 == 1 { w.add_entity((a, b, c, Big([0; 64]))) } else { w.add_entity((a, b, c)) }
    }
    pub fn run() {
        let mut w = World::new();
        let mut order: Vec<EntityId> = (0..super::N as u64).map(|i| spawn(&mut w, i)).collect();
        let mut next = super::N as u64;
        let churn = super::time(|| {
            let mut kept = Vec::with_capacity(order.len());
            for (i, e) in order.iter().enumerate() { if i % super::CHURN_EVERY == 0 { w.delete_entity(*e); } else { kept.push(*e); } }
            let removed = order.len() - kept.len();
            for _ in 0..removed { kept.push(spawn(&mut w, next)); next += 1; }
            order = kept;
        });
        let lin = super::time(|| { w.run(|mut p: ViewMut<Pos>, v: View<Vel>| { for (p, v) in (&mut p, &v).iter() { p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } }); });
        let ord = super::time(|| { w.run(|mut p: ViewMut<Pos>, v: View<Vel>| { for e in &order { let (mut p, v) = (&mut p, &v).get(*e).unwrap(); p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; } }); });
        let seqs: Vec<u64> = w.run(|s: View<Seq>| s.iter().map(|s| s.0).collect());
        super::report("shipyard", lin, ord, churn, seqs.windows(2).all(|p| p[0] < p[1]), order.len());
    }
}

#[cfg(feature = "compare")]
mod flec {
    use flecs_ecs::prelude::*;
    #[derive(Component, Clone, Copy)] pub struct Pos(pub [f32; 3]);
    #[derive(Component, Clone, Copy)] pub struct Vel(pub [f32; 3]);
    #[derive(Component, Clone, Copy)] pub struct Seq(pub u64);
    #[derive(Component, Clone, Copy)] pub struct Big(pub [u8; 64]);
    #[derive(Component)] pub struct K0; #[derive(Component)] pub struct K1; #[derive(Component)] pub struct K2; #[derive(Component)] pub struct K3;
    fn spawn(w: &World, i: u64) -> Entity {
        let e = w.entity().set(Pos([0.0; 3])).set(Vel([1.0, 0.5, 0.25])).set(Seq(i));
        match i % 4 { 0 => e.add(K0), 1 => e.add(K1).set(Big([0; 64])), 2 => e.add(K2), _ => e.add(K3).set(Big([0; 64])) };
        e.id()
    }
    pub fn run() {
        let w = World::new();
        let mut order: Vec<Entity> = (0..super::N as u64).map(|i| spawn(&w, i)).collect();
        let mut next = super::N as u64;
        let churn = super::time(|| {
            let mut kept = Vec::with_capacity(order.len());
            for (i, e) in order.iter().enumerate() { if i % super::CHURN_EVERY == 0 { w.entity_from_id(*e).destruct(); } else { kept.push(*e); } }
            let removed = order.len() - kept.len();
            for _ in 0..removed { kept.push(spawn(&w, next)); next += 1; }
            order = kept;
        });
        let q = w.new_query::<(&mut Pos, &Vel)>();
        let lin = super::time(|| { q.each(|(p, v)| { p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; }); });
        let ord = super::time(|| { for e in &order { w.entity_from_id(*e).get::<(&mut Pos, &Vel)>(|(p, v)| { p.0[0] += v.0[0]; p.0[1] += v.0[1]; p.0[2] += v.0[2]; }); } });
        let mut seqs = Vec::new();
        w.new_query::<&Seq>().each(|s| seqs.push(s.0));
        super::report("flecs", lin, ord, churn, seqs.windows(2).all(|p| p[0] < p[1]), order.len());
    }
}

mod custom {
    // MattMC-style: records in insertion order with tombstones, compacted after churn.
    pub struct Ent { pub pos: [f32; 3], pub vel: [f32; 3], pub seq: u64, pub kind: u8, pub big: Option<Box<[u8; 64]>> }
    fn mk(i: u64) -> Ent { Ent { pos: [0.0; 3], vel: [1.0, 0.5, 0.25], seq: i, kind: (i % 4) as u8, big: if i % 2 == 1 { Some(Box::new([0; 64])) } else { None } } }
    pub fn run() {
        let mut v: Vec<Option<Ent>> = (0..super::N as u64).map(|i| Some(mk(i))).collect();
        let mut next = super::N as u64;
        let churn = super::time(|| {
            let mut removed = 0;
            for (i, e) in v.iter_mut().enumerate() { if i % super::CHURN_EVERY == 0 { *e = None; removed += 1; } }
            v.retain(|e| e.is_some());
            for _ in 0..removed { v.push(Some(mk(next))); next += 1; }
        });
        let t = super::time(|| { for e in v.iter_mut().flatten() { e.pos[0] += e.vel[0]; e.pos[1] += e.vel[1]; e.pos[2] += e.vel[2]; } });
        let ok = v.iter().flatten().map(|e| e.seq).collect::<Vec<_>>().windows(2).all(|p| p[0] < p[1]);
        let _ = v.iter().flatten().map(|e| e.kind as u64 + e.big.is_some() as u64).sum::<u64>();
        super::report("Vec<Ent>", t, t, churn, ok, v.len());
    }
}

// MattMC-shaped tick: 5,000 mobs in insertion order after churn, each tick
// running an entity-major update that reads and writes several components,
// draws from its own Java-style LCG and checks a ground plane. Compares
// plain records (MattMC today) with quasar-ecs's run_in_order.
mod mattmc {
    use quasar_ecs::prelude::*;
    pub const MOBS: usize = 5_000;
    fn lcg(seed: &mut u64) -> u32 { *seed = (seed.wrapping_mul(0x5DEECE66D).wrapping_add(0xB)) & ((1 << 48) - 1); (*seed >> 16) as u32 }
    #[derive(Clone)] pub struct Rec { pos: [f64; 3], vel: [f64; 3], rng: u64, age: u32, health: f32, on_ground: bool }
    fn mk(i: u64) -> Rec { Rec { pos: [i as f64, 64.0, 0.0], vel: [0.0; 3], rng: i ^ 0x5DEECE66D, age: 0, health: 20.0, on_ground: false } }
    fn step(pos: &mut [f64; 3], vel: &mut [f64; 3], rng: &mut u64, age: &mut u32, health: &mut f32, ground: &mut bool) {
        *age += 1;
        let r = lcg(rng);
        if r % 40 == 0 { vel[0] += ((lcg(rng) % 100) as f64 - 50.0) * 0.002; vel[2] += ((lcg(rng) % 100) as f64 - 50.0) * 0.002; }
        vel[1] -= 0.08; vel[1] *= 0.98;
        for k in 0..3 { pos[k] += vel[k]; }
        if pos[1] < 64.0 { pos[1] = 64.0; vel[1] = 0.0; *ground = true; } else { *ground = false; }
        let f = if *ground { 0.546 } else { 0.91 };
        vel[0] *= f; vel[2] *= f;
        if *health < 20.0 && *age % 80 == 0 { *health += 1.0; }
    }
    #[derive(Component)] struct Pos([f64; 3]);
    #[derive(Component)] struct Vel([f64; 3]);
    #[derive(Component)] struct Rng(u64);
    #[derive(Component)] struct Life { age: u32, health: f32, ground: bool }
    struct Ticking;
    pub fn run() {
        // Plain records.
        let mut recs: Vec<Option<Rec>> = (0..MOBS as u64).map(|i| Some(mk(i))).collect();
        for (i, r) in recs.iter_mut().enumerate() { if i % 7 == 0 { *r = None; } }
        recs.retain(Option::is_some);
        let mut next = MOBS as u64;
        while recs.len() < MOBS { recs.push(Some(mk(next))); next += 1; }
        let plain = super::time(|| { for r in recs.iter_mut().flatten() { step(&mut r.pos, &mut r.vel, &mut r.rng, &mut r.age, &mut r.health, &mut r.on_ground); } });
        // quasar-ecs.
        let mut w = World::new();
        w.init_resource::<EntityOrder<Ticking>>();
        let spawn = |w: &mut World, i: u64| { let r = mk(i); w.spawn((Pos(r.pos), Vel(r.vel), Rng(r.rng), Life { age: 0, health: 20.0, ground: false }, InOrder::<Ticking>::new())).id() };
        let es: Vec<Entity> = (0..MOBS as u64).map(|i| spawn(&mut w, i)).collect();
        for (i, e) in es.iter().enumerate() { if i % 7 == 0 { w.despawn(*e); } }
        let mut next = MOBS as u64;
        while w.resource::<EntityOrder<Ticking>>().len() < MOBS { spawn(&mut w, next); next += 1; }
        let ecs = super::time(|| {
            run_in_order::<Ticking>(&mut w, |w, e| {
                let mut em = w.entity_mut(e);
                let mut pos = em.get::<Pos>().unwrap().0; let mut vel = em.get::<Vel>().unwrap().0; let mut rng = em.get::<Rng>().unwrap().0;
                let l = em.get::<Life>().unwrap(); let (mut age, mut health, mut ground) = (l.age, l.health, l.ground);
                step(&mut pos, &mut vel, &mut rng, &mut age, &mut health, &mut ground);
                em.get_mut::<Pos>().unwrap().0 = pos; em.get_mut::<Vel>().unwrap().0 = vel; em.get_mut::<Rng>().unwrap().0 = rng;
                *em.get_mut::<Life>().unwrap() = Life { age, health, ground };
            });
        });
        let mut q = w.query::<(&mut Pos, &mut Vel, &mut Rng, &mut Life)>();
        let many = super::time(|| {
            let list = w.resource::<EntityOrder<Ticking>>().to_vec();
            let mut it = q.iter_many_mut(&mut w, list.iter().copied());
            while let Some(Ok((mut p, mut v, mut r, mut l))) = it.fetch_next() { let l = &mut *l; step(&mut p.0, &mut v.0, &mut r.0, &mut l.age, &mut l.health, &mut l.ground); }
        });
        let per = |t: f64| t / MOBS as f64;
        println!("\nMattMC-shaped tick, {MOBS} mobs (entity-major, per-entity LCG):");
        println!("  plain Vec<Rec>                  {:7.2} ns/mob  {:7.3} ms/tick", per(plain), plain / 1e6);
        println!("  quasar-ecs run_in_order         {:7.2} ns/mob  {:7.3} ms/tick", per(ecs), ecs / 1e6);
        println!("  quasar-ecs EntityOrder + query  {:7.2} ns/mob  {:7.3} ms/tick", per(many), many / 1e6);
        let budget = 50e6;
        println!("  ordered overhead vs plain: run_in_order {:.3}% of a 50 ms tick, query walk {:.3}%", (ecs - plain).max(0.0) / budget * 100.0, (many - plain).max(0.0) / budget * 100.0);
    }
}

fn main() {
    bev::run();
    #[cfg(feature = "compare")]
    { hec::run(); ship::run(); flec::run(); }
    custom::run();
    mattmc::run();
}
