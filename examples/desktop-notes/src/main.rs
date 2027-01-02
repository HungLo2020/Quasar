use desktop_notes::app::{App, Settings};
#[cfg(feature = "desktop")]
use quasar_desktop::{Claim, Launch, SingleInstance};
use quasar_storage::{ProgramPaths, read_json, write_json};
use std::path::PathBuf;
use std::process::ExitCode;

type Error = Box<dyn std::error::Error>;

const HELP: &str = "\
desktop-notes [options] [FILE...]

Opens a copy of each FILE as a note. When the program is already open, its
window comes forward and opens them.

  --folder DIR         keep notes and settings in DIR, not in your own folders
  --do COMMAND         do this first (repeat for more): new, new N, select N,
                       start, write TEXT, save, delete, open, import FILE,
                       export, look dark|light|desktop, size N, settings, quit
  --headless           do the commands, print the notes and stop
  --screenshot FILE    draw the window to a PNG file and stop
  --size WxH           size of the picture in pixels (900x600)
  --scale N            scale of the picture (1)
  --measure SECONDS    print start-up time and what an idle window costs
  --help";

#[derive(Default)]
struct Args {
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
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
            _ if !word.starts_with("--") => args.files.push(word.into()),
            _ => return Err(format!("unknown option {word}; see --help").into()),
        }
    }
    Ok(Some(args))
}

/// Becomes the one open window, or gives the files to the one there is. Each
/// `--folder` has a window of its own.
#[cfg(feature = "desktop")]
fn claim(args: &Args) -> std::io::Result<Claim> {
    let launch = Launch {
        arguments: args.files.iter().map(Into::into).collect(),
        ..Launch::current()
    };
    match &args.folder {
        Some(folder) => {
            std::fs::create_dir_all(folder)?;
            SingleInstance::claim_in(folder, &launch)
        }
        None => SingleInstance::claim("quasar-desktop-notes", &launch),
    }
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
    #[cfg(feature = "desktop")]
    let instance = {
        let own_window = !args.headless && args.screenshot.is_none() && args.measure.is_none();
        match own_window.then(|| claim(&args)) {
            Some(Ok(Claim::HandedOver)) => return Ok(()),
            Some(Ok(Claim::First(instance))) => Some(instance),
            // Better a second window than none.
            Some(Err(error)) => {
                eprintln!("desktop-notes: {error}");
                None
            }
            None => None,
        }
    };
    let settings_file = paths.config.join("settings.json");
    let settings: Settings = read_json(&settings_file)?.unwrap_or_default();
    let mut app = App::new(paths.data.join("notes"), settings.clone())?;
    // A script has to know when a command did not do its work; a window shows
    // it.
    let mut failed = false;
    let mut check = |app: &mut App, command: &str| {
        if args.headless
            && let Some(problem) = app.take_failure()
        {
            eprintln!("desktop-notes: {command}: {problem}");
            failed = true;
        }
    };
    if !args.files.is_empty() {
        app.import(&args.files);
        check(&mut app, "open");
    }
    for command in &args.commands {
        if !app.act(command) {
            return Err(format!("there is no command \"{command}\"").into());
        }
        // A scripted picker answers at once.
        app.answer();
        check(&mut app, command);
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
        return match failed {
            true => Err("not every command did its work".into()),
            false => Ok(()),
        };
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
            instance,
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
