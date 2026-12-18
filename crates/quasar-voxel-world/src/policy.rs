//! Section policies: how a voxel section stores blocks and light.

use quasar_voxel::{BitPacking, ChannelId, PalettePolicy, Schema, StorageKind, ThresholdPalette};
use std::sync::Arc;

/// The channels a section policy creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionChannels {
    /// Block state ids, paletted by the policy.
    pub block: ChannelId<u32>,
    /// Block light, 0 to 15 (derived: rebuilt by the light engine).
    pub block_light: ChannelId<u8>,
    /// Sky light, 0 to 15 (derived).
    pub sky_light: ChannelId<u8>,
}

/// How sections store blocks and light. Sections are 16x16x16 with cells in
/// `x`, then `z`, then `y` order (use `quasar_voxel::Cube16`).
#[derive(Debug, Clone, Copy)]
pub struct SectionPolicy {
    pub name: &'static str,
    /// Block palette widths and the switch to direct (global) ids.
    pub palette: ThresholdPalette,
    /// Light stored as 4-bit nibbles (true) or a byte per cell (false).
    pub nibble_light: bool,
}

impl SectionPolicy {
    /// Minecraft's block-state sections (1.16 and later): one value means a
    /// single-value palette (0 bits), up to 16 values use 4 bits, then 5 to 8
    /// bits, past 256 values global ids of `ceil(log2(registry_states))`
    /// bits; entries never span 64-bit words; light is nibble arrays with
    /// the even index in the low nibble.
    pub fn minecraft(registry_states: u32) -> Self {
        let global = (u32::BITS - registry_states.max(2).saturating_sub(1).leading_zeros()) as u8;
        Self {
            name: "minecraft",
            palette: ThresholdPalette {
                min_bits: 4,
                max_indexed_bits: 8,
                direct_bits: global,
                packing: BitPacking::NonSpanning,
            },
            nibble_light: true,
        }
    }

    /// Bits per entry for a section with `distinct` block states: 0 for a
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

    /// Whether `distinct` states use global ids instead of a palette.
    pub fn is_direct(&self, distinct: usize) -> bool {
        distinct > 1
            && matches!(
                self.palette.layout(distinct, 32),
                quasar_voxel::PaletteLayout::Direct { .. }
            )
    }

    /// 64-bit words for 4,096 entries of `bits` bits.
    pub fn words_for(&self, bits: u8) -> usize {
        words_for(4096, bits, self.palette.packing)
    }

    /// A schema with this policy's block and light channels. Games add
    /// their own channels to the returned schema.
    pub fn schema(&self) -> (Schema, SectionChannels) {
        let mut schema = Schema::new();
        let channels = self.add_channels(&mut schema);
        (schema, channels)
    }

    /// Adds the policy's channels to an existing schema.
    pub fn add_channels(&self, schema: &mut Schema) -> SectionChannels {
        let block = schema.channel_with_policy(
            "block",
            StorageKind::Paletted,
            0u32,
            Arc::new(self.palette),
        );
        let light = if self.nibble_light {
            StorageKind::Nibble
        } else {
            StorageKind::Dense
        };
        SectionChannels {
            block,
            block_light: schema.derived_channel("block_light", light, 0u8),
            sky_light: schema.derived_channel("sky_light", light, 0u8),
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
