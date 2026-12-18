//! Phase 2 gate (voxel half): the Minecraft-policy conformance kit passes
//! against this fixture's block registry.

use quasar_voxel_world::SectionPolicy;
use quasar_voxel_world::conformance::{self, LightBlocks};
use voxel_blocks::content::Content;

fn policy(content: &Content) -> (SectionPolicy, u32) {
    let states = content.catalog.defs().len() as u32;
    (SectionPolicy::minecraft(states), states)
}

#[test]
fn sections_conform_to_the_minecraft_policy() {
    let content = Content::new();
    let (policy, states) = policy(&content);
    let report = conformance::sections(&policy, states);
    println!("{report}");
    report.assert_passed();
}

#[test]
fn light_conforms_to_minecraft_rules() {
    let content = Content::new();
    let b = content.blocks;
    let ids = LightBlocks {
        air: quasar_voxel::AIR.into(),
        stone: b.stone.into(),
        glass: b.glass.into(),
        leaves: b.leaves.into(),
        torch: b.torch.into(),
        glowstone: b.glowstone.into(),
    };
    let (policy, _) = policy(&content);
    let report = conformance::light(&policy, &content, ids);
    println!("{report}");
    report.assert_passed();
}
