//! The highest block of each column of a world, for rules of the game.
use super::{Column, EDGE, Voxels};
use quasar_math::IVec3;
use quasar_voxel::{Change, ColumnTops, Cube16, FxHashMap, TopRules};

#[derive(Default)]
pub(super) struct Tops {
    rules: Option<TopRules<Cube16, u16>>,
    columns: FxHashMap<Column, ColumnTops>,
}

impl Voxels {
    /// From now on, keeps the highest block of each loaded column of cells
    /// for up to 8 rules, for [`top`](Self::top). `fits` tells which rules a
    /// block fits: bit 0 for rule 0 and so on. A
    /// [whole](super::VoxelsConfig::whole) grid keeps none.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel_world::live::{BlockSet, Viewer, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"stone\"\ncolor = \"#888888\"").unwrap();
    /// # let mut world = Voxels::new(VoxelSetup::new(blocks), VoxelsConfig::default());
    /// # world.set_viewers(&[Viewer::new(quasar_math::Vec3::ZERO, 1)]);
    /// # world.settle();
    /// const STOPS_RAIN: usize = 0;
    /// world.keep_tops(|block| u8::from(block != 0) << STOPS_RAIN);
    /// assert_eq!(world.top(STOPS_RAIN, 2, 3), None);
    /// world.set(IVec3::new(2, 9, 3), "stone").unwrap();
    /// assert_eq!(world.top(STOPS_RAIN, 2, 3), Some(9));
    /// ```
    pub fn keep_tops(&mut self, fits: impl Fn(u16) -> u8) {
        if self.config.whole {
            return;
        }
        let layers = self.layers.clone();
        self.tops = Tops {
            rules: Some(TopRules::new(self.blocks.len(), layers, fits)),
            columns: FxHashMap::default(),
        };
        for (x, z) in self.columns() {
            self.add_tops(x, z);
        }
    }

    /// The height of the highest block at `x`, `z` that fits a rule given to
    /// [`keep_tops`](Self::keep_tops). `None` if there is none or its column
    /// isn't loaded.
    pub fn top(&self, rule: usize, x: i32, z: i32) -> Option<i32> {
        let column = (x.div_euclid(EDGE), z.div_euclid(EDGE));
        let rules = self.tops.rules.as_ref()?;
        let tops = self.tops.columns.get(&column)?;
        (rule < rules.count()).then(|| tops.get(rule, x, z))?
    }

    pub(super) fn add_tops(&mut self, x: i32, z: i32) {
        if let Some(rules) = &self.tops.rules {
            let tops = rules.build(self.volume.column(self.channels.block, x, z));
            self.tops.columns.insert((x, z), tops);
        }
    }

    pub(super) fn drop_tops(&mut self, at: Column) {
        self.tops.columns.remove(&at);
    }

    pub(super) fn change_tops(&mut self, changes: &[Change]) {
        let Some(rules) = &self.tops.rules else {
            return;
        };
        let block = self.channels.block;
        for change in changes
            .iter()
            .filter(|c| usize::from(c.channel) == block.index())
        {
            let at: IVec3 = change.voxel.div_euclid(IVec3::splat(EDGE));
            if let Some(tops) = self.tops.columns.get_mut(&(at.x, at.z)) {
                rules.changed(tops, change.voxel, self.volume.column(block, at.x, at.z));
            }
        }
    }
}
