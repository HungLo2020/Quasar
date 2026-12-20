//! Phase 2 gate (voxel half): this fixture's block registry passes
//! `quasar-voxel-world`'s light conformance kit.

use quasar_voxel::{BitPacking, PaletteGrowth, ThresholdPalette};
use quasar_voxel_world::conformance::{self, LightBlocks};
use quasar_voxel_world::{Bounds, LightConfig, SectionPolicy};
use voxel_blocks::content::Content;

#[test]
fn content_light_conforms() {
    let content = Content::new();
    let b = content.blocks;
    let ids = LightBlocks {
        air: quasar_voxel::AIR.into(),
        opaque: b.stone.into(),
        clear: b.glass.into(),
        filter: b.leaves.into(),
        emitter: b.torch.into(),
        opaque_emitter: b.glowstone.into(),
    };
    for light in [
        LightConfig::default(),
        LightConfig {
            bounds: Some(Bounds::height(0, 24)),
            ..LightConfig::default()
        },
    ] {
        let policy = SectionPolicy {
            light,
            ..SectionPolicy::new(
                "voxel-blocks",
                ThresholdPalette {
                    min_bits: 4,
                    max_indexed_bits: 8,
                    direct_bits: 16,
                    packing: BitPacking::NonSpanning,
                    growth: PaletteGrowth::KeepOrder,
                },
            )
        };
        let report = conformance::light(&policy, &content, ids);
        println!("{report}");
        report.assert_passed();
    }
}
