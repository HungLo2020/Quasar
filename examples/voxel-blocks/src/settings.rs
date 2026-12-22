//! Command-line configuration.
use crate::BlocksError;
use quasar_config::{next_parsed as number, next_value as value};
use quasar_diagnostics::Level;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Settings {
    pub headless: bool,
    /// Run the 20 Hz server simulation (mobs, ordered tick) on the runtime.
    pub server: bool,
    pub ticks: u64,
    /// Another scene file than the game's own.
    pub scene: Option<PathBuf>,
    /// Where scripts and the editor may watch and control the game.
    pub remote: Option<String>,
    /// Begin with the main menu.
    pub menu: bool,
    /// Where saved worlds are, instead of the game's own folder.
    pub saves: Option<PathBuf>,
    /// The saved world to play, by the name of its folder. It is made if it
    /// isn't there, and saved at the end.
    pub world: Option<String>,
    /// Creatures for every piece of land (64 by 64 blocks).
    pub creatures: Option<u32>,
    pub seed: u64,
    pub width: u32,
    pub height: u32,
    pub radius: i32,
    /// Far terrain LOD levels beyond the loaded area (0 = off).
    pub far_levels: u32,
    /// Far terrain from layered columns (tree crowns over the ground).
    pub far_layered: bool,
    /// A shader-pack pipeline file to draw the world through.
    pub pipeline: Option<PathBuf>,
    pub workers: usize,
    pub screenshot: Option<PathBuf>,
    pub autoplay: bool,
    /// Fly straight ahead so new terrain streams in every tick (stress).
    pub travel: bool,
    pub occlusion: bool,
    /// Bevelled stone and valley mist instead of the classic look.
    pub sculpted: bool,
    /// A MattMC-sized world: 384 blocks tall with mountains (stress runs).
    pub tall: bool,
    /// Show off the optional voxel features: coloured light, water, plant
    /// variants, biomes, a custom vertex format and layered far terrain.
    pub showcase: bool,
    /// A night sky, so block light shows.
    pub night: bool,
    pub benchmark: bool,
    pub benchmark_frames: usize,
    pub benchmark_file: Option<PathBuf>,
    pub log_level: Level,
    /// Networked play (`--listen`, `--serve`, `--connect`).
    pub net: Option<NetMode>,
    /// Clients a `--serve` server waits for before ticking.
    pub clients: usize,
    /// Client name for `--connect` (`player` drives the player; others are bots).
    pub name: String,
    /// Data pack directories layered over the base content, lowest first.
    pub packs: Vec<PathBuf>,
}

/// How a headless networked run plays.
#[derive(Clone, Debug, PartialEq)]
pub enum NetMode {
    /// Server and player in one process over the in-memory link.
    Listen,
    /// A dedicated TCP server on this address.
    Serve(String),
    /// A headless client connecting to this address.
    Connect(String),
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            headless: false,
            server: false,
            ticks: 600,
            scene: None,
            remote: None,
            menu: false,
            saves: None,
            world: None,
            creatures: None,
            seed: 0xb10c,
            width: 1280,
            height: 720,
            radius: 8,
            far_levels: 0,
            far_layered: false,
            pipeline: None,
            workers: 0,
            screenshot: None,
            autoplay: false,
            travel: false,
            occlusion: true,
            sculpted: false,
            tall: false,
            showcase: false,
            night: false,
            benchmark: false,
            benchmark_frames: 240,
            benchmark_file: None,
            log_level: Level::Info,
            net: None,
            clients: 1,
            name: "player".into(),
            packs: Vec::new(),
        }
    }
}

impl Settings {
    /// The content these settings ask for: data packs, the sculpted style
    /// and the showcase.
    pub fn content(&self) -> Result<crate::content::Content, BlocksError> {
        crate::content::Content::from_settings(&self.packs, self.sculpted)
            .map(|content| content.with_showcase(self.showcase))
            .map_err(|e| BlocksError::invalid(e.to_string()))
    }

    /// The world shape these settings ask for.
    pub fn shape(&self) -> crate::terrain::Shape {
        if self.tall {
            crate::terrain::Shape::tall()
        } else {
            crate::terrain::Shape::classic()
        }
    }

    /// Where worlds are saved: `--saves`, or the game's own folder for it.
    pub fn saves_folder(&self) -> PathBuf {
        self.saves.clone().unwrap_or_else(|| {
            let home = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let paths = quasar_storage::GamePaths::discover(Some(home));
            paths.map_or_else(|_| home.join("save"), |p| p.save)
        })
    }

    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, BlocksError> {
        let mut settings = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--help" | "-h" => {
                    print!("{}", Self::help());
                    std::process::exit(0);
                }
                "--version" => {
                    println!("voxel-blocks {}", env!("CARGO_PKG_VERSION"));
                    std::process::exit(0);
                }
                "--headless" => settings.headless = true,
                "--server" => {
                    settings.server = true;
                    settings.headless = true;
                }
                "--listen" => {
                    settings.net = Some(NetMode::Listen);
                    settings.headless = true;
                }
                "--serve" => {
                    settings.net = Some(NetMode::Serve(value(&mut arguments, "--serve")?));
                    settings.headless = true;
                }
                "--connect" => {
                    settings.net = Some(NetMode::Connect(value(&mut arguments, "--connect")?));
                    settings.headless = true;
                }
                "--pack" => settings
                    .packs
                    .push(PathBuf::from(value(&mut arguments, "--pack")?)),
                "--clients" => settings.clients = number(&mut arguments, "--clients")?,
                "--name" => settings.name = value(&mut arguments, "--name")?,
                "--autoplay" => settings.autoplay = true,
                "--travel" => settings.travel = true,
                "--no-occlusion" => settings.occlusion = false,
                "--sculpted" => settings.sculpted = true,
                "--tall" => settings.tall = true,
                "--showcase" => settings.showcase = true,
                "--night" => settings.night = true,
                "--benchmark" => settings.benchmark = true,
                "--ticks" => settings.ticks = number(&mut arguments, "--ticks")?,
                "--scene" => {
                    settings.scene = Some(PathBuf::from(value(&mut arguments, "--scene")?))
                }
                "--saves" => {
                    settings.saves = Some(PathBuf::from(value(&mut arguments, "--saves")?))
                }
                "--world" => settings.world = Some(value(&mut arguments, "--world")?),
                "--creatures" => settings.creatures = Some(number(&mut arguments, "--creatures")?),
                "--remote" => settings.remote = Some(value(&mut arguments, "--remote")?),
                "--seed" => settings.seed = number(&mut arguments, "--seed")?,
                "--width" => settings.width = number(&mut arguments, "--width")?,
                "--height" => settings.height = number(&mut arguments, "--height")?,
                "--radius" => settings.radius = number(&mut arguments, "--radius")?,
                "--far" => settings.far_levels = number(&mut arguments, "--far")?,
                "--far-layered" => settings.far_layered = true,
                "--pipeline" => {
                    settings.pipeline = Some(PathBuf::from(value(&mut arguments, "--pipeline")?))
                }
                "--workers" => settings.workers = number(&mut arguments, "--workers")?,
                "--screenshot" => {
                    settings.screenshot =
                        Some(PathBuf::from(value(&mut arguments, "--screenshot")?))
                }
                "--benchmark-frames" => {
                    settings.benchmark_frames = number(&mut arguments, "--benchmark-frames")?
                }
                "--benchmark-file" => {
                    settings.benchmark_file =
                        Some(PathBuf::from(value(&mut arguments, "--benchmark-file")?))
                }
                "--warn" => settings.log_level = Level::Warn,
                "--debug" => settings.log_level = Level::Debug,
                other => {
                    return Err(BlocksError::invalid(format!(
                        "unknown argument '{other}'; use --help"
                    )));
                }
            }
        }
        if !(64..=7680).contains(&settings.width) || !(64..=4320).contains(&settings.height) {
            return Err(BlocksError::invalid("window dimensions are out of range"));
        }
        if settings.showcase && settings.far_levels == 0 {
            // The showcase includes layered far terrain.
            settings.far_levels = 3;
            settings.far_layered = true;
        }
        if settings.far_levels > 8 {
            return Err(BlocksError::invalid("--far must be in 0..=8"));
        }
        if !(1..=48).contains(&settings.radius) {
            return Err(BlocksError::invalid("--radius must be in 1..=48"));
        }
        if settings.ticks == 0 || settings.benchmark_frames == 0 {
            return Err(BlocksError::invalid(
                "--ticks and --benchmark-frames must be at least 1",
            ));
        }
        Ok(settings)
    }

    pub fn help() -> &'static str {
        "\
Voxel Blocks - a block world on Quasar's voxel stack (MattMC-style defaults)

USAGE:
    voxel-blocks [OPTIONS]

OPTIONS:
    --headless                 Run deterministic ticks without a window
    --server                   Run the 20 Hz server (mobs, ordered tick) headless
    --listen                   Singleplayer in listen mode (server + player over an in-memory link)
    --serve ADDR               Dedicated TCP server (waits for --clients N, default 1)
    --connect ADDR             Headless TCP client; --name player drives the player, others are bots
    --pack DIR                 Layer a data pack over the base blocks (repeatable)
    --ticks N                  Headless tick budget (default 600)
    --scene FILE               Play another scene file (default: scenes/main.scene.json)
    --world NAME               Play a saved world without the menu; it is made if it isn't
                               there, and saved at the end (also headless)
    --saves DIR                Where worlds are saved (default: the game's save folder)
    --creatures N              Creatures for every 64 x 64 blocks (default 3 in the window,
                               0 headless)
    --remote ADDR              Let a script, an AI agent or the editor watch and control the
                               game in the window, for example --remote 127.0.0.1:7777
    --seed N                   World seed
    --radius N                 View radius in chunks (default 8)
    --far N                    Far terrain LOD levels beyond the view radius (0-8, default 0)
    --far-layered              Far terrain from layered columns (tree crowns overhang the ground)
    --pipeline FILE            Draw the world through a shader-pack pipeline (JSON + WGSL)
    --workers N                Generation/meshing threads (default: all cores)
    --autoplay                 Drive the scripted player (walk, dig, build, fly)
    --travel                   Fly straight ahead so terrain streams every tick (stress;
                               headless meshes in the background like the window does)
    --no-occlusion             Draw every chunk (disable connectivity culling)
    --sculpted                 Bevelled, chipped stone and valley mist
    --tall                     MattMC-sized world: 384 blocks tall, mountains (stress runs)
    --showcase                 Show off optional voxel features: coloured light, water,
                               plant variants, biomes and layered far terrain (--far 3)
    --night                    A night sky, so lamps and coloured light show (N toggles)
    --width N --height N       Window or screenshot dimensions
    --screenshot PATH          Write a PNG after the run
    --benchmark                Native: collect frame data, then exit
    --benchmark-frames N       Frames to keep before exiting (default 240)
    --benchmark-file PATH      Write machine-readable JSON (native and headless)
    --warn | --debug           Diagnostics level
    -h, --help                 Show this help
    --version                  Show version
"
    }
}
