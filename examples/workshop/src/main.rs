use quasar_storage::{ProgramPaths, read_json};
use std::path::PathBuf;
use std::process::ExitCode;
use workshop::app::{App, Saved};

type Error = Box<dyn std::error::Error>;

const HELP: &str = "\
workshop [options]

  --do COMMAND       do this first (repeat for more): search TEXT, kind NAME,
                     part ID,ID, fit, piece ID,ID, set FIELD VALUE, find TEXT,
                     paint, remove, undo, redo, fold PANE, panes, quit
  --folder DIR       keep the vehicle and the panes in DIR
  --headless         do the commands, print the vehicle and stop
  --screenshot FILE  draw the window to a PNG file and stop
  --size WxH         size of the picture in pixels (1200x720)
  --scale N          scale of the picture (1)
  --help";

struct Args {
    commands: Vec<String>,
    folder: Option<PathBuf>,
    headless: bool,
    screenshot: Option<PathBuf>,
    size: (u32, u32),
    scale: f32,
}

fn parse(mut words: impl Iterator<Item = String>) -> Result<Option<Args>, Error> {
    let mut args = Args {
        commands: Vec::new(),
        folder: None,
        headless: false,
        screenshot: None,
        size: (1200, 720),
        scale: 1.0,
    };
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or(format!("{word} needs a value"));
        match word.as_str() {
            "--do" => args.commands.push(value()?),
            "--folder" => args.folder = Some(value()?.into()),
            "--headless" => args.headless = true,
            "--screenshot" => args.screenshot = Some(value()?.into()),
            "--size" => {
                let size = value()?;
                let (width, height) = size.split_once('x').ok_or("--size wants 1200x720")?;
                args.size = (width.parse()?, height.parse()?);
            }
            "--scale" => args.scale = value()?.parse()?,
            "--help" => return Ok(None),
            _ => return Err(format!("unknown option {word}; see --help").into()),
        }
    }
    Ok(Some(args))
}

fn start() -> Result<(), Error> {
    let Some(args) = parse(std::env::args().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };
    let folder = match args.folder {
        Some(folder) => folder,
        None => ProgramPaths::discover("quasar-workshop")?.state,
    };
    let file = folder.join("workshop.json");
    // Pictures and scripts start with the same vehicle each time.
    let own_window = !args.headless && args.screenshot.is_none();
    let saved = own_window.then(|| read_json::<Saved>(&file)).transpose()?;
    let mut app = App::new(saved.flatten().unwrap_or_default())?;
    for command in &args.commands {
        if !app.act(command) {
            return Err(format!("\"{command}\" is no command, or can't be done").into());
        }
    }
    if args.headless {
        for piece in &app.vehicle.pieces {
            let parent = piece.parent.map_or("-".into(), |id| id.to_string());
            println!("{} on {parent}: {}", piece.id, piece.name);
        }
        println!("{}", app.status);
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    return match args.screenshot {
        Some(picture) => workshop::window::screenshot(&mut app, args.size, args.scale, &picture),
        None => workshop::window::run(app, file),
    };
    #[cfg(not(feature = "desktop"))]
    Err("this build has no window; use --headless".into())
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("workshop: {error}");
            ExitCode::FAILURE
        }
    }
}
