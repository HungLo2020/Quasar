//! A level to test agents of [`crowd3d`](super) in.
use super::*;
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;

pub const RADIUS: f32 = 0.4;

pub struct Level {
    pub world: PhysicsWorld,
    pub crowd: Crowd<u32>,
    pub agents: Vec<Agent<u32>>,
    pub status: Vec<Status>,
    /// What the last tick told them.
    pub told: Vec<Told<u32>>,
    pub blocks: Vec<(ColliderHandle, [Vec2; 2])>,
    pub jobs: JobPool,
    pub settings: CrowdSettings,
}

impl Level {
    pub fn new(size: f32) -> Self {
        let mut level = Self {
            world: PhysicsWorld::default(),
            crowd: Crowd::default(),
            agents: Vec::new(),
            status: Vec::new(),
            told: Vec::new(),
            blocks: Vec::new(),
            jobs: JobPool::manual(),
            settings: CrowdSettings {
                fixed_delay: 1,
                ..Default::default()
            },
        };
        level.floor(Vec3::ZERO, size);
        level
    }

    /// A square floor with its top at `at`.
    pub fn floor(&mut self, at: Vec3, size: f32) {
        let shape = ColliderBuilder::cuboid(size / 2.0, 0.5, size / 2.0);
        let shape = shape.translation(Vector::new(at.x, at.y - 0.5, at.z));
        self.world.insert_collider(shape, None);
    }

    pub fn block(&mut self, at: Vec2, half: Vec2) {
        let shape = ColliderBuilder::cuboid(half.x, 1.5, half.y);
        let shape = shape.translation(Vector::new(at.x, 1.5, at.y));
        let handle = self.world.insert_collider(shape, None);
        self.blocks.push((handle, [at, half]));
    }

    pub fn remove(&mut self, index: usize) {
        let (handle, _) = self.blocks.swap_remove(index);
        self.world.remove_collider(handle);
    }

    pub fn agent(&mut self, at: Vec2, to: Vec2) {
        self.agents.push(Agent {
            id: self.agents.len() as u32,
            at: Vec3::new(at.x, 0.0, at.y),
            goal: Some(Vec3::new(to.x, 0.0, to.y)),
            can: Abilities {
                radius: RADIUS,
                avoid: false,
                ..Default::default()
            },
            falls: None,
        });
        self.status.push(Status::Idle);
    }

    pub fn tick(&mut self) {
        if self.crowd.is_due(&self.settings) {
            self.crowd.look_3d(&self.world, &|_| Thing::Ground);
        }
        let crowd = &mut self.crowd;
        self.told = crowd.update(&self.agents, &self.settings, &self.jobs, 0.05);
        for told in self.told.iter().filter(|told| told.steers) {
            let agent = &mut self.agents[told.id as usize];
            agent.at = self.crowd.place_after(agent, told.velocity, 0.05);
        }
        for told in &self.told {
            self.status[told.id as usize] = told.status;
        }
    }

    pub fn at(&self, agent: usize) -> Vec2 {
        Vec2::new(self.agents[agent].at.x, self.agents[agent].at.z)
    }

    pub fn asked(&self, agent: u32) -> Option<u64> {
        self.crowd.walkers[&agent].asked
    }
}
