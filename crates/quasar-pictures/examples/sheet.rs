//! Packs pictures of different sizes into one, and writes the sprite sheet
//! file that says where each of them is.
//!
//! ```sh
//! cargo run -p quasar-pictures --example sheet -- icons.png apple.png sword.png chest.png
//! ```
//!
//! Put `icons.png` and `icons.sprites.json` into the asset folder of a game,
//! and a `Sprite` with the image `icons.sprites.json` and the frame 1 shows
//! the sword.
use quasar_pictures::{PackOptions, Pixels, decode, pack};
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let mut files = std::env::args_os().skip(1).map(PathBuf::from);
    let out = files.next().ok_or("usage: sheet OUT.png PICTURE...")?;
    let mut pictures = Vec::new();
    for file in files {
        pictures.push(decode(&fs::read(file)?, 1 << 30)?);
    }

    let sizes: Vec<_> = pictures.iter().map(|p| (p.width, p.height)).collect();
    let options = PackOptions {
        padding: 1,
        ..Default::default()
    };
    let packed = pack(&sizes, &options)?;
    let (width, height) = packed.size;
    let mut sheet = Pixels {
        width,
        height,
        rgba: vec![0; width as usize * height as usize * 4],
    };
    for (picture, &place) in pictures.iter().zip(&packed.places) {
        draw(&mut sheet, picture, place, options.padding);
    }

    let colors = image::ColorType::Rgba8;
    image::save_buffer(&out, &sheet.rgba, width, height, colors)?;
    let areas: Vec<_> = (packed.places.iter().zip(&sizes))
        .map(|(place, size)| [place.0, place.1, size.0, size.1])
        .collect();
    let name = out.file_name().ok_or("no file name")?.to_string_lossy();
    let about = format!("{{ \"image\": {name:?}, \"areas\": {areas:?} }}\n");
    fs::write(out.with_extension("sprites.json"), about)?;
    println!("{} pictures in {width} by {height}", pictures.len());
    Ok(())
}

/// Copies a picture to its place and repeats its edge in the padding around
/// it, so that smooth drawing finds its own color there.
fn draw(sheet: &mut Pixels, picture: &Pixels, place: (u32, u32), padding: u32) {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (left, top) = (place.0 as usize, place.1 as usize);
    let padding = padding as usize;
    for y in 0..h + 2 * padding {
        let from = y.saturating_sub(padding).min(h - 1) * w;
        for x in 0..w + 2 * padding {
            let from = 4 * (from + x.saturating_sub(padding).min(w - 1));
            let to = (top + y - padding) * sheet.width as usize + left + x - padding;
            sheet.rgba[4 * to..][..4].copy_from_slice(&picture.rgba[from..][..4]);
        }
    }
}
