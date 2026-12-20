//! Section policies: how a block world's chunks store blocks and light.

use crate::light::{LightChannels, LightConfig};
use quasar_voxel::{BitPacking, ChannelId, PalettePolicy, Schema, StorageKind, ThresholdPalette};
use std::sync::Arc;

/// The channels a section policy creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionChannels {
    /// Block ids, paletted by the policy.
    pub block: ChannelId<u32>,
    /// Light channels (derived: rebuilt by the light engine).
    pub light: LightChannels,
}

/// How chunks store blocks and light. The game picks the palette widths,
/// the word packing and the light storage; nothing here is tied to one game.
///
/// ```
/// use quasar_voxel::{BitPacking, PaletteGrowth, ThresholdPalette};
/// use quasar_voxel_world::{LightConfig, SectionPolicy};
///
/// let policy = SectionPolicy {
///     name: "my-game",
///     palette: ThresholdPalette {
///         min_bits: 4,
///         max_indexed_bits: 8,
///         direct_bits: 15,
///         packing: BitPacking::NonSpanning,
///         growth: PaletteGrowth::KeepOrder,
///     },
///     light: LightConfig::default(),
///     nibble_light: true,
/// };
/// let (schema, channels) = policy.schema();
/// assert_eq!(channels.light.block_light.len(), 1);
/// assert!(channels.light.sky_light.is_some());
/// # let _ = schema;
/// ```
#[derive(Debug, Clone, Copy)]
pub struct SectionPolicy {
    pub name: &'static str,
    /// Block palette widths and the switch to direct (global) ids.
    pub palette: ThresholdPalette,
    /// Which light channels to create: one per block light colour, plus sky
    /// light when the config has a sky.
    pub light: LightConfig,
    /// Light stored as 4-bit nibbles (true; needs `max_level <= 15`) or a
    /// byte per cell (false).
    pub nibble_light: bool,
}

impl SectionPolicy {
    /// A policy with `palette`, default light (white block light and a sky,
    /// 0 to 15) in nibbles.
    pub fn new(name: &'static str, palette: ThresholdPalette) -> Self {
        Self {
            name,
            palette,
            light: LightConfig::default(),
            nibble_light: true,
        }
    }

    /// Bits per entry for a chunk with `distinct` block values: 0 for a
    /// single value, otherwise the palette policy's width.
    pub fn bits_for(&self, distinct: usize) -> u8 {
        if distinct <= 1 {
            return 0;
        }
        match self.palette.layout(distinct, 32) {
            quasar_voxel::PaletteLayout::Indexed { bits } => bits,
            quasar_voxel::PaletteLayout::Direct { bits } => bits,
        }
    }

    /// Whether `distinct` values use direct ids instead of a palette.
    pub fn is_direct(&self, distinct: usize) -> bool {
        distinct > 1
            && matches!(
                self.palette.layout(distinct, 32),
                quasar_voxel::PaletteLayout::Direct { .. }
            )
    }

    /// 64-bit words for `cells` entries of `bits` bits.
    pub fn words_for(&self, cells: usize, bits: u8) -> usize {
        words_for(cells, bits, self.palette.packing)
    }

    /// A schema with this policy's block and light channels. Games add
    /// their own channels to the returned schema.
    pub fn schema(&self) -> (Schema, SectionChannels) {
        let mut schema = Schema::new();
        let channels = self.add_channels(&mut schema);
        (schema, channels)
    }

    /// Adds the policy's channels to an existing schema.
    ///
    /// # Panics
    ///
    /// If `nibble_light` is set and the light's `max_level` is above 15.
    pub fn add_channels(&self, schema: &mut Schema) -> SectionChannels {
        assert!(
            !self.nibble_light || self.light.max_level <= 15,
            "nibble light holds levels up to 15, not {}",
            self.light.max_level
        );
        let block = schema.channel_with_policy(
            "block",
            StorageKind::Paletted,
            0u32,
            Arc::new(self.palette),
        );
        let kind = if self.nibble_light {
            StorageKind::Nibble
        } else {
            StorageKind::Dense
        };
        let block_light = match self.light.block_channels {
            1 => vec![schema.derived_channel("block_light", kind, 0u8)],
            n => (0..n)
                .map(|i| {
                    let name = match i {
                        0 => "block_light_r".to_owned(),
                        1 => "block_light_g".to_owned(),
                        2 => "block_light_b".to_owned(),
                        i => format!("block_light_{i}"),
                    };
                    schema.derived_channel(&name, kind, 0u8)
                })
                .collect(),
        };
        let sky_light = self
            .light
            .sky
            .map(|_| schema.derived_channel("sky_light", kind, 0u8));
        SectionChannels {
            block,
            light: LightChannels {
                block,
                block_light,
                sky_light,
            },
        }
    }
}

/// Words needed for `len` entries of `bits` bits.
pub fn words_for(len: usize, bits: u8, packing: BitPacking) -> usize {
    if bits == 0 {
        return 0;
    }
    match packing {
        BitPacking::NonSpanning => len.div_ceil(64 / bits as usize),
        BitPacking::Spanning => (len * bits as usize).div_ceil(64),
    }
}
