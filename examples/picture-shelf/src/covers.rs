//! The long work: drawing made-up covers into files, and finding them again.
use quasar_jobs::{JobContext, JobError, ProgressUnit};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Larger than any card, as real covers are.
const SIZE: (u32, u32) = (400, 600);
/// This one is cut short, to show that it does not harm the others.
pub const BROKEN: usize = 7;

/// Draws `count` covers into `folder`. They replace the ones there at the very
/// end and all at once, so cancelling leaves the old ones untouched.
pub fn make(context: &JobContext, folder: &Path, count: usize) -> io::Result<()> {
    let fresh = folder.with_extension("new");
    let made = draw_all(context, &fresh, count);
    if made.is_err() {
        // What is half done is of no use.
        let _ = fs::remove_dir_all(&fresh);
        return made;
    }
    // Between these steps there is no complete set in place.
    context.uncancellable(|| {
        context.step("Putting the covers in place");
        let old = folder.with_extension("old");
        if folder.exists() {
            fs::rename(folder, &old)?;
        }
        fs::rename(&fresh, folder)?;
        if old.exists() {
            fs::remove_dir_all(old)?;
        }
        Ok(())
    })
}

fn draw_all(context: &JobContext, folder: &Path, count: usize) -> io::Result<()> {
    context.step("Making room");
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    fs::create_dir_all(folder)?;
    context.step_of("Drawing covers", count as u64, ProgressUnit::Items);
    for index in 0..count {
        context.check_cancelled().map_err(io::Error::other)?;
        let mut file = draw(index)?;
        if index == BROKEN {
            file.truncate(file.len() / 2);
        }
        fs::write(folder.join(format!("{index:04}.png")), file)?;
        context.advance(1);
    }
    Ok(())
}

/// One cover: a sky, a sun and hills, all chosen by its number.
fn draw(index: usize) -> io::Result<Vec<u8>> {
    let number = |salt: u32, most: u32| {
        let mixed = (index as u32 + 1).wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
        ((mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D) >> 8) % most
    };
    let (width, height) = SIZE;
    let hue = number(1, 360) as f32;
    let sun = (80.0 + number(2, 240) as f32, 120.0 + number(3, 160) as f32);
    let sun_size = 30.0 + number(4, 50) as f32;
    let hills = [number(5, 100) as f32 / 16.0, number(6, 100) as f32 / 16.0];
    let steep = 50.0 + number(7, 40) as f32;
    let picture = image::RgbImage::from_fn(width, height, |x, y| {
        let (x, y) = (x as f32, y as f32);
        let down = y / height as f32;
        let ridge = |base: f32, shift: f32| base + (x / steep + shift).sin() * 28.0;
        let color = if y > ridge(480.0, hills[0]) {
            shade(hue + 200.0, 0.55, 0.22)
        } else if y > ridge(400.0, hills[1]) {
            shade(hue + 200.0, 0.45, 0.38)
        } else if (x - sun.0).hypot(y - sun.1) < sun_size {
            shade(hue + 50.0, 0.35, 1.0)
        } else {
            shade(hue + down * 50.0, 0.55, 0.55 + down * 0.4)
        };
        image::Rgb(color)
    });
    let mut file = io::Cursor::new(Vec::new());
    picture
        .write_to(&mut file, image::ImageFormat::Png)
        .map_err(io::Error::other)?;
    Ok(file.into_inner())
}

/// A colour from its hue in degrees, saturation and brightness.
fn shade(hue: f32, saturation: f32, value: f32) -> [u8; 3] {
    [5.0, 3.0, 1.0].map(|offset| {
        let k = (offset + hue / 60.0) % 6.0;
        let low = k.min(4.0 - k).clamp(0.0, 1.0);
        ((value - value * saturation * low) * 255.0) as u8
    })
}

/// The covers in `folder`, in order. Nobody knows beforehand how many.
pub fn find(context: &JobContext, folder: &Path) -> io::Result<Vec<PathBuf>> {
    context.step("Looking for covers");
    let mut covers = Vec::new();
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(covers),
        Err(error) => return Err(error),
    };
    for entry in entries {
        context.check_cancelled().map_err(io::Error::other)?;
        let path = entry?.path();
        if path.extension().is_some_and(|kind| kind == "png") {
            covers.push(path);
        }
        context.advance(1);
    }
    covers.sort();
    Ok(covers)
}

/// The words for a job that did not finish.
pub fn explain(error: &JobError) -> String {
    match error.kind() {
        quasar_jobs::JobErrorKind::Cancelled => "Cancelled".into(),
        _ => format!("That did not work: {error}"),
    }
}
