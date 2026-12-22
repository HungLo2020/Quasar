use desktop_notes::app::{App, Settings};
use quasar_storage::{ProgramPaths, read_json, write_json};
use std::path::PathBuf;
use std::process::ExitCode;

type Error = Box<dyn std::error::Error>;

const HELP: &str = "\
desktop-notes [options]

  --folder DIR         keep notes and settings in DIR, not in your own folders
  --do COMMAND         do this first (repeat for more): new, new N, select N,
                       start, write TEXT, save, delete, open, export,
                       look dark|light|desktop, size N, settings, quit
  --headless           do the commands, print the notes and stop
  --screenshot FILE    draw the window to a PNG file and stop
  --size WxH           size of the picture in pixels (900x600)
  --scale N            scale of the picture (1)
  --measure SECONDS    print start-up time and what an idle window costs
  --help";

#[derive(Default)]
struct Args {
    folder: Option<PathBuf>,
    commands: Vec<String>,
    headless: bool,
    screenshot: Option<PathBuf>,
    size: Option<(u32, u32)>,
    scale: Option<f32>,
    measure: Option<f32>,
}

fn parse(mut words: impl Iterator<Item = String>) -> Result<Option<Args>, Error> {
    let mut args = Args::default();
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or(format!("{word} needs a value"));
        match word.as_str() {
            "--folder" => args.folder = Some(value()?.into()),
            "--do" => args.commands.push(value()?),
            "--headless" => args.headless = true,
            "--screenshot" => args.screenshot = Some(value()?.into()),
            "--size" => {
                let size = value()?;
                let (width, height) = size.split_once('x').ok_or("--size wants 900x600")?;
                args.size = Some((width.parse()?, height.parse()?));
            }
            "--scale" => args.scale = Some(value()?.parse()?),
            "--measure" => args.measure = Some(value()?.parse()?),
            "--help" => return Ok(None),
            _ => return Err(format!("unknown option {word}; see --help").into()),
        }
    }
    Ok(Some(args))
}

fn start() -> Result<(), Error> {
    #[cfg(feature = "desktop")]
    let started = std::time::Instant::now();
    let Some(args) = parse(std::env::args().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };
    let paths = match &args.folder {
        Some(folder) => ProgramPaths {
            config: folder.clone(),
            data: folder.clone(),
            state: folder.clone(),
            cache: folder.clone(),
        },
        None => ProgramPaths::discover("quasar-desktop-notes")?,
    };
    let settings_file = paths.config.join("settings.json");
    let settings: Settings = read_json(&settings_file)?.unwrap_or_default();
    let mut app = App::new(paths.data.join("notes"), settings.clone())?;
    for command in &args.commands {
        if !app.act(command) {
            return Err(format!("there is no command \"{command}\"").into());
        }
        // A scripted picker answers at once.
        app.answer();
    }
    if args.headless {
        println!("{}", app.status);
        for (index, note) in app.notes.list.iter().enumerate() {
            let open = if app.selected == Some(index) {
                "*"
            } else {
                " "
            };
            println!("{open} {index} {}", note.title());
        }
        if app.settings != settings {
            write_json(&settings_file, &app.settings)?;
        }
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    {
        use desktop_notes::window;
        if let Some(file) = &args.screenshot {
            let size = args.size.unwrap_or((900, 600));
            let scale = args.scale.unwrap_or(1.0);
            return window::screenshot(&mut app, size, scale, file)
                .map_err(|error| error.to_string().into());
        }
        let options = window::Options {
            placement: paths.state.join("window.json"),
            settings: settings_file,
            started,
            measure: args.measure,
        };
        window::run(app, options).map_err(|error| error.to_string().into())
    }
    #[cfg(not(feature = "desktop"))]
    Err("this build has no window; use --headless".into())
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("desktop-notes: {error}");
            ExitCode::FAILURE
        }
    }
}
