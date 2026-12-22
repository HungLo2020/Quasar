//! The numbers at the top, the crosshair and the hotbar
//! (`scenes/hud.scene.json`).
use crate::showcase;
use crate::world::{Player, Rules};
use quasar_components::ui::{UiAlign, UiLabel, UiLayout, UiPanel, UiPlace};
use quasar_components::{Elsewhere, InLevel, Origins, Transform};
use quasar_ecs::prelude::*;
use quasar_render_graph::standard::VoxelDrawing;
use quasar_systems::voxel::Voxels;

/// One slot of the hotbar.
#[derive(Component)]
pub(crate) struct Slot(usize);

/// What the player looks at.
fn describe(player: &Player, voxels: &Voxels, rules: &Rules) -> String {
    let Some(hit) = player.target else {
        return "Looking at nothing".into();
    };
    let (volume, ch) = (voxels.volume(), &rules.ch);
    let (cell, before) = (hit.voxel, hit.adjacent());
    let light: Vec<String> = ch
        .block_lights()
        .iter()
        .map(|&c| volume.get(c, before).to_string())
        .collect();
    let biome = ch.showcase.map_or(String::new(), |s| {
        let biome = volume.get(s.biome, cell);
        format!("   biome {}", showcase::biome_name(biome))
    });
    format!(
        "Looking at {} ({}, {}, {})   light {}   sky {}{biome}",
        voxels.name(cell),
        cell.x,
        cell.y,
        cell.z,
        light.join("/"),
        volume.get(ch.sky_light, before),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn update(
    drawing: Res<VoxelDrawing>,
    worlds: Query<(&Voxels, &Rules, &InLevel)>,
    players: Query<(&Player, &Transform, &InLevel), Without<Elsewhere>>,
    origins: Res<Origins>,
    mut labels: Query<(&Name, &mut UiLabel)>,
    mut slots: Query<(&Slot, &mut UiPanel)>,
    hotbars: Query<(Entity, &Name), With<UiPanel>>,
    mut commands: Commands,
) {
    let Some((player, at, level)) = players.iter().next() else {
        return;
    };
    let Some((voxels, rules, _)) = worlds.iter().find(|(.., l)| *l == level) else {
        return;
    };
    for (name, mut label) in &mut labels {
        let text = match name.as_str() {
            "numbers" => {
                let p = origins.to_world(*level, at.translation);
                let (s, drawn) = (voxels.stats(), drawing.stats());
                format!(
                    "At {:.1}, {:.1}, {:.1}   columns {}   chunks {}   meshed {}   waiting {}   quads {}   visible {}   draws {}   prepared in {:.0} us",
                    p.x,
                    p.y,
                    p.z,
                    s.columns,
                    s.chunks,
                    s.meshed,
                    s.pending_meshes,
                    s.quads,
                    drawn.visible_chunks,
                    drawn.pass.indirect_batches + drawn.pass.direct_draws,
                    drawn.prepare_micros,
                )
            }
            "aim" => describe(player, voxels, rules),
            _ => continue,
        };
        if label.text != text {
            label.text = text;
        }
    }
    for (slot, mut panel) in &mut slots {
        let border = if slot.0 == player.selected { 3.0 } else { 0.0 };
        if panel.border != border {
            panel.border = border;
        }
    }
    if !slots.is_empty() {
        return;
    }
    // How many there are depends on the content packs.
    let hotbar = hotbars.iter().find(|(_, name)| name.as_str() == "hotbar");
    let Some((hotbar, _)) = hotbar else { return };
    commands.entity(hotbar).with_children(|bar| {
        for (i, block) in rules.content.hotbar.iter().enumerate() {
            let panel = UiPanel {
                layout: UiLayout::Column,
                align: UiAlign::Center,
                gap: 2.0,
                padding: 5.0,
                border_color: [1.0, 1.0, 1.0, 0.9],
                ..UiPanel::default()
            };
            let place = UiPlace::default().with_size(62.0, 46.0);
            bar.spawn((Slot(i), panel, place)).with_children(|slot| {
                let dim = [0.6, 0.6, 0.6, 1.0];
                slot.spawn(
                    UiLabel::new((i + 1).to_string())
                        .with_size(11.0)
                        .with_color(dim),
                );
                slot.spawn(
                    UiLabel::new(rules.content.name(*block).replace('_', " ")).with_size(12.0),
                );
            });
        }
    });
}
