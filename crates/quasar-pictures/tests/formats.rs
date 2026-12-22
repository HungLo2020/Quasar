//! One file of each format, whole and damaged. The files show four quarters:
//! red and green above blue and yellow.
use quasar_pictures::{can_read, decode, size};
use std::io::Cursor;

const LIMIT: u64 = 1024 * 1024;
const QUARTERS: [[u8; 3]; 4] = [[200, 40, 30], [30, 160, 60], [40, 60, 200], [240, 220, 80]];

/// Reads a file, and checks its corners to within `off`.
fn check(file: &[u8], (width, height): (u32, u32), corners: [[u8; 3]; 4], off: u8) {
    let picture = decode(file, LIMIT).unwrap();
    assert_eq!((picture.width, picture.height), (width, height));
    assert_eq!(size(Cursor::new(file)).unwrap(), (width, height));
    let (right, below) = (width - 2, height - 2);
    for ((x, y), wanted) in [(1, 1), (right, 1), (1, below), (right, below)]
        .into_iter()
        .zip(corners)
    {
        let at = ((y * width + x) * 4) as usize;
        let pixel = &picture.rgba[at..at + 4];
        assert_eq!(pixel[3], 255);
        for (got, wanted) in pixel.iter().zip(wanted) {
            assert!(got.abs_diff(wanted) <= off, "{pixel:?} at {x},{y}");
        }
    }
    assert!(decode(file, 100).is_err(), "more than the limit");
}

/// Files cut short, and with each byte changed: an error or some picture, but
/// no crash.
fn damage(file: &[u8]) {
    for end in 0..file.len() {
        let _ = decode(&file[..end], LIMIT);
        let _ = size(Cursor::new(&file[..end]));
    }
    assert!(decode(&file[..file.len() / 3], LIMIT).is_err());
    let mut broken = file.to_vec();
    for at in 0..file.len() {
        for change in [0x01, 0x80, 0xff] {
            broken[at] ^= change;
            let _ = decode(&broken, LIMIT);
            let _ = size(Cursor::new(&broken));
            broken[at] ^= change;
        }
    }
}

#[test]
fn jpeg() {
    let file = include_bytes!("files/quarters.jpg");
    check(file, (12, 8), QUARTERS, 12);
    damage(file);
    // Taken with the camera on its side: a quarter turn to the right.
    let [a, b, c, d] = QUARTERS;
    let turned = include_bytes!("files/turned.jpg");
    check(turned, (8, 12), [c, a, d, b], 12);
}

#[cfg(feature = "webp")]
#[test]
fn webp() {
    let exact = include_bytes!("files/quarters.webp");
    check(exact, (12, 8), QUARTERS, 0);
    let lossy = include_bytes!("files/lossy.webp");
    check(lossy, (12, 8), QUARTERS, 24);
    damage(exact);
    damage(lossy);
}

#[cfg(feature = "gif")]
#[test]
fn gif_gives_the_first_picture() {
    let file = include_bytes!("files/moving.gif");
    check(file, (12, 8), QUARTERS, 0);
    damage(file);
}

#[cfg(feature = "bmp")]
#[test]
fn bmp() {
    let file = include_bytes!("files/quarters.bmp");
    check(file, (12, 8), QUARTERS, 0);
    damage(file);
}

#[test]
fn formats_that_are_off_say_which_feature_reads_them() {
    assert!(can_read("PNG") && can_read("jpeg") && !can_read("txt"));
    assert_eq!(can_read("webp"), cfg!(feature = "webp"));
    if !can_read("webp") {
        let error = decode(include_bytes!("files/quarters.webp"), LIMIT).unwrap_err();
        assert!(error.to_string().contains("feature `webp`"), "{error}");
    }
    assert!(decode(b"hello, this is text", LIMIT).is_err());
}
