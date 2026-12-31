//! The command line, also for games with processors of their own.
use crate::{CookOptions, CookReport, CookSettings, CookState, Cooker, Target};
use std::process::ExitCode;

const USAGE: &str = "\
Prepares a game's assets before it ships. Settings are in cook.toml.

quasar-cook [cook]         make the output
quasar-cook why PATH       say what is done with an asset, and why
quasar-cook clean          remove the cache; the output stays

  --project DIR    the folder with cook.toml (default: this one)
  --target NAME    desktop, or any for graphics cards that can't read BC textures
  --output PATH    a folder, or a file that ends in .qbundle
  --jobs N         the most files at once (default: one for each processor)
  --rebuild        make everything again
  --verify         read the whole output, and repair files that something changed
  --dry-run        only say what would be done
  --validate       only look for mistakes, and leave the output as it is
  --check          fail unless the output is up to date and undamaged; change nothing
  --lenient        ship files with mistakes as they are
  --notes          also list what is worth knowing about each file
  --quiet          print only problems";

enum Command {
    Cook,
    Why(String),
    Clean,
}

/// Runs `cooker` as the command line in `args` says, without the name of the
/// program. A game with its own processors needs only this program:
///
/// ```no_run
/// fn main() -> std::process::ExitCode {
///     let cooker = quasar_cook::Cooker::new(); // .with(MyProcessor)
///     quasar_cook::cli(&cooker, std::env::args().skip(1))
/// }
/// ```
///
/// It ends with 0 if all went well, 1 if a file has a mistake or `--check`
/// finds work to do, and 2 if it couldn't start.
pub fn cli(cooker: &Cooker, args: impl Iterator<Item = String>) -> ExitCode {
    match run(cooker, args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("quasar-cook: {e}");
            ExitCode::from(2)
        }
    }
}

fn run(cooker: &Cooker, mut args: impl Iterator<Item = String>) -> Result<bool, String> {
    let mut command = Command::Cook;
    let mut project = ".".to_owned();
    let (mut target, mut output) = (None, None);
    let (mut check, mut notes, mut quiet) = (false, false, false);
    let mut options = CookOptions::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "cook" => {}
            "why" => command = Command::Why(value()?),
            "clean" => command = Command::Clean,
            "--project" => project = value()?,
            "--target" => {
                target = Some(match value()?.as_str() {
                    "desktop" => Target::Desktop,
                    "any" => Target::Any,
                    other => {
                        return Err(format!("no target {other}: there are desktop and any"));
                    }
                });
            }
            "--output" => output = Some(value()?),
            "--jobs" => {
                let count = value()?;
                let count = count.parse();
                options.threads = count.map_err(|_| "--jobs needs a number".to_owned())?;
            }
            "--rebuild" => options.rebuild = true,
            "--dry-run" => options.dry_run = true,
            "--verify" => options.verify = true,
            "--check" => {
                check = true;
                (options.dry_run, options.verify) = (true, true);
            }
            "--validate" => options.only_check = true,
            "--lenient" => options.lenient = true,
            "--notes" => notes = true,
            "--quiet" => quiet = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(true);
            }
            other => return Err(format!("unknown argument {other}; see --help")),
        }
    }
    let mut settings = CookSettings::load(project)?;
    settings.target = target.unwrap_or(settings.target);
    settings.output = output.map_or(settings.output, Into::into);
    match command {
        Command::Why(path) => {
            print!("{}", cooker.explain(&settings, &path)?);
            return Ok(true);
        }
        Command::Clean => {
            let cache = settings.project.join(&settings.cache);
            // Only what is a cache is removed.
            if cache.join("index.json").exists() {
                std::fs::remove_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
            }
            return Ok(true);
        }
        Command::Cook => {}
    }
    let tell = |done: usize, all: usize, path: &str| println!("[{done}/{all}] {path}");
    if !quiet {
        options.on_file = Some(&tell);
    }
    let report = cooker.cook(&settings, &options)?;
    let failed = print(&report, &options, notes, quiet);
    if check && !report.is_current() {
        eprintln!("the output is not up to date");
        return Ok(false);
    }
    Ok(!failed || options.lenient)
}

/// Returns whether something has a mistake.
fn print(report: &CookReport, options: &CookOptions<'_>, notes: bool, quiet: bool) -> bool {
    let kind = if options.lenient { "warning" } else { "error" };
    let mut failed = false;
    for file in &report.files {
        if let Some(error) = &file.error {
            failed = true;
            error
                .lines()
                .for_each(|line| eprintln!("{kind}: {}: {line}", file.path));
        }
        if notes {
            let all = file.notes.iter();
            all.for_each(|note| println!("note: {}: {note}", file.path));
        }
    }
    if quiet {
        return failed;
    }
    let made = if options.dry_run { "to make" } else { "made" };
    println!(
        "{} {made}, {} as before, {} copied, {} left out, {} with mistakes",
        report.count(CookState::Made),
        report.count(CookState::Reused),
        report.count(CookState::Copied),
        report.count(CookState::LeftOut),
        report.count(CookState::Failed),
    );
    if options.dry_run {
        report
            .written
            .iter()
            .for_each(|path| println!("  would write {path}"));
        report
            .removed
            .iter()
            .for_each(|path| println!("  would remove {path}"));
        if report.list_written {
            println!("  would write {}", crate::MANIFEST);
        }
    } else if options.only_check || (failed && !options.lenient) {
        eprintln!("the output stays as it was");
    } else {
        let (from, to) = report.bytes();
        println!(
            "{} files written, {} removed; {:.1} MB became {:.1} MB in {:.2} s",
            report.written.len(),
            report.removed.len(),
            from as f64 / 1e6,
            to as f64 / 1e6,
            report.took.as_secs_f64()
        );
    }
    failed
}
