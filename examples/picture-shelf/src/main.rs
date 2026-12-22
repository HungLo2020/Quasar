use picture_shelf::app::App;
use std::path::PathBuf;
use std::process::ExitCode;

type Error = Box<dyn std::error::Error>;

const HELP: &str = "\
picture-shelf [options]

  --folder DIR         keep the covers in DIR, not in your own cache folder
  --do COMMAND         do this first (repeat for more): make, make N, find
  --headless           do the commands, print how it went and stop
  --screenshot FILE    draw the window to a PNG file and stop
  --size WxH           size of the picture in pixels (900x600)
  --scale N            scale of the picture (1)
  --scroll FRAMES      scroll through all covers in that many frames without a
                       window, and print how long a frame took and the memory
                       (with --headless nothing is drawn and no GPU is needed)
  --help";

struct Args {
    folder: Option<PathBuf>,
    commands: Vec<String>,
    headless: bool,
    screenshot: Option<PathBuf>,
    size: (u32, u32),
    scale: f32,
    scroll: Option<u32>,
}

fn parse(mut words: impl Iterator<Item = String>) -> Result<Option<Args>, Error> {
    let mut args = Args {
        folder: None,
        commands: Vec::new(),
        headless: false,
        screenshot: None,
        size: (900, 600),
        scale: 1.0,
        scroll: None,
    };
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
                args.size = (width.parse()?, height.parse()?);
            }
            "--scale" => args.scale = value()?.parse()?,
            "--scroll" => args.scroll = Some(value()?.parse()?),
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
        None => quasar_storage::ProgramPaths::discover("quasar-picture-shelf")?.cache,
    };
    let scripted = args.headless || args.screenshot.is_some() || args.scroll.is_some();
    let mut app = App::new(folder.join("covers"), if scripted { 0 } else { 2 })?;
    for command in &args.commands {
        if scripted {
            app.finish();
        }
        if !app.act(command) {
            return Err(format!("there is no command \"{command}\"").into());
        }
    }
    if scripted {
        app.finish();
        println!("{}", app.status);
    }
    if args.headless && args.scroll.is_none() {
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    {
        use picture_shelf::window;
        let done = if let Some(file) = &args.screenshot {
            window::screenshot(app, args.size, args.scale, file)
        } else if let Some(frames) = args.scroll {
            // From here on with workers, as in the window.
            let app = App::new(folder.join("covers"), 2)?;
            window::scroll(app, args.size, args.scale, frames, !args.headless)
        } else {
            window::run(app)
        };
        done.map_err(|error| error.to_string().into())
    }
    #[cfg(not(feature = "desktop"))]
    Err("this build has no window; use --headless".into())
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("picture-shelf: {error}");
            ExitCode::FAILURE
        }
    }
}
