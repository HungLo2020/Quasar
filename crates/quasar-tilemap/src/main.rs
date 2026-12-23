use quasar_tilemap::*;
use serde_json::{Value, json};
use std::path::PathBuf;
struct Options {
    command: String,
    map: PathBuf,
    output: Option<PathBuf>,
    assets: bool,
    tiled: bool,
    size: [u32; 2],
    camera: [f64; 2],
    time: u64,
    layer: Option<u32>,
    cell: [i32; 2],
    gid: Option<u32>,
}
fn argument(args: &mut impl Iterator<Item = String>) -> Result<String> {
    args.next().ok_or_else(|| Error {
        code: "usage",
        message: "missing option argument".into(),
    })
}
fn parse_args() -> Result<Options> {
    let mut a = std::env::args().skip(1);
    let command = argument(&mut a)?;
    let map = argument(&mut a)?.into();
    let mut o = Options {
        command,
        map,
        output: None,
        assets: false,
        tiled: false,
        size: [320, 240],
        camera: [0., 0.],
        time: 0,
        layer: None,
        cell: [0, 0],
        gid: None,
    };
    let mut seen = std::collections::BTreeSet::new();
    while let Some(flag) = a.next() {
        if !seen.insert(flag.clone()) {
            return Err(Error {
                code: "usage",
                message: format!("duplicate option {flag}"),
            });
        }
        let invalid = |e: &dyn std::fmt::Display| Error {
            code: "usage",
            message: e.to_string(),
        };
        match flag.as_str() {
            "--output" => o.output = Some(argument(&mut a)?.into()),
            "--assets" => o.assets = true,
            "--tiled" => o.tiled = true,
            "--size" => {
                o.size = [
                    argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
                    argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
                ];
            }
            "--camera" => {
                o.camera = [
                    argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
                    argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
                ];
            }
            "--time" => o.time = argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
            "--layer" => o.layer = Some(argument(&mut a)?.parse().map_err(|e| invalid(&e))?),
            "--cell" => {
                o.cell = [
                    argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
                    argument(&mut a)?.parse().map_err(|e| invalid(&e))?,
                ]
            }
            "--gid" => o.gid = Some(argument(&mut a)?.parse().map_err(|e| invalid(&e))?),
            _ => {
                return Err(Error {
                    code: "usage",
                    message: format!("unknown option {flag}"),
                });
            }
        }
    }
    Ok(o)
}
fn run(o: Options) -> Result<Value> {
    let (mut map, root) = load(&o.map)?;
    let stored = |l: &Layer| match &l.content {
        LayerContent::Tiles { chunks } => chunks.iter().map(|c| c.cells.len()).sum(),
        LayerContent::Objects { .. } => 0usize,
    };
    let stored_cells: usize = map.layers.iter().map(stored).sum();
    if o.assets {
        validate_assets(&map, &root)?;
    }
    match o.command.as_str() {
        "validate" => Ok(
            json!({"ok":true,"version":map.quasar_version,"stored_cells":stored_cells,"assets_checked":o.assets}),
        ),
        "inspect" => Ok(
            json!({"ok":true,"version":map.quasar_version,"tile_size":[map.tile_width,map.tile_height],"size":[map.width,map.height],"infinite":map.infinite,"stored_cells":stored_cells,"tilesets":map.tilesets,"layers":map.layers.iter().map(|l|json!({"id":l.id,"name":l.name,"visible":l.visible,"properties":l.properties,"content":match &l.content{LayerContent::Tiles{chunks}=>json!({"kind":"tiles","chunks":chunks.len(),"cells":chunks.iter().map(|c|c.cells.len()).sum::<usize>()}),LayerContent::Objects{objects}=>json!({"kind":"objects","objects":objects})}})).collect::<Vec<_>>(),"properties":map.properties,"metadata":map.metadata}),
        ),
        "build" | "convert" | "set" => {
            if o.command == "set" {
                map.set_tile(
                    o.layer.ok_or_else(|| usage("set needs --layer"))?,
                    o.cell[0],
                    o.cell[1],
                    o.gid.ok_or_else(|| usage("set needs --gid"))?,
                )?;
            }
            #[cfg(feature = "png")]
            validate_assets(&map, &root)?;
            let output = o.output.ok_or_else(|| usage("command needs --output"))?;
            write_bundle(&map, &root, &output, o.tiled)?;
            Ok(json!({"ok":true,"output":output,"format":if o.tiled{"tiled-json"}else{"quasar-1"}}))
        }
        "preview" => preview(&o, &map, &root),
        _ => Err(usage(
            "commands: validate, inspect, build, convert, set, preview",
        )),
    }
}
fn usage(message: &str) -> Error {
    Error {
        code: "usage",
        message: message.into(),
    }
}
#[cfg(feature = "png")]
fn validate_assets(map: &Map, root: &AssetRoot) -> Result<()> {
    for path in map.asset_paths() {
        root.read(&path)?;
    }
    let mut textures = quasar_render_2d::Textures::default();
    render::LoadedTilesets::load(map, root, &mut textures)?;
    Ok(())
}
#[cfg(not(feature = "png"))]
fn validate_assets(_: &Map, _: &AssetRoot) -> Result<()> {
    Err(usage("asset PNG validation needs feature png"))
}
#[cfg(feature = "png")]
fn preview(o: &Options, map: &Map, root: &AssetRoot) -> Result<Value> {
    let output = o
        .output
        .as_ref()
        .ok_or_else(|| usage("preview needs --output"))?;
    let view = render::View {
        x: o.camera[0],
        y: o.camera[1],
        width: o.size[0],
        height: o.size[1],
        zoom: 1.,
    };
    let (pixels, tiles) = render::preview(map, root, view, o.time)?;
    quasar_render_2d::write_png(output, view.width, view.height, &pixels).map_err(|e| Error {
        code: "png",
        message: e.to_string(),
    })?;
    Ok(json!({"ok":true,"output":output,"tiles":tiles}))
}
#[cfg(not(feature = "png"))]
fn preview(_: &Options, _: &Map, _: &AssetRoot) -> Result<Value> {
    Err(usage("preview needs feature png"))
}
fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--help") {
        println!(
            "quasar-tilemap <validate|inspect|build|convert|set|preview> MAP [--assets] [--output FILE] [--tiled] [--size W H] [--camera X Y] [--time MS] [--layer ID --cell X Y --gid GID]\nAll results and errors are JSON; exit codes: 0 success, 1 invalid data, 2 usage."
        );
        return std::process::ExitCode::SUCCESS;
    }
    match parse_args().and_then(run) {
        Ok(value) => {
            println!("{}", serde_json::to_string(&value).unwrap());
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", json!({"ok":false,"error":e}));
            std::process::ExitCode::from(if e.code == "usage" { 2 } else { 1 })
        }
    }
}
