//! What the systems have in common that read files.
use quasar_assets::AssetFiles;

/// What `read` makes of the text of `path`. `what` is what the files are
/// called when one can't be used, which is printed once.
#[cfg(any(
    feature = "behaviour-trees",
    feature = "particles",
    feature = "sky",
    feature = "sprites",
    feature = "terrain"
))]
pub(crate) fn text<'a, T>(
    cache: &'a mut quasar_assets::AssetCache<T>,
    files: &AssetFiles,
    path: &str,
    what: &str,
    read: impl FnOnce(&AssetFiles, &str) -> Result<T, String>,
) -> Option<&'a T> {
    let found = cache.get(files, path, |files, path| {
        let text = files.read_text(path).map_err(|e| e.to_string())?;
        read(files, &text)
    });
    if let (Err(e), true) = (found.content, found.is_new) {
        eprintln!("{what}: {path}: {e}");
    }
    found.content.as_ref().ok()
}

/// The width and height of a picture, from the start of its file.
#[cfg(any(feature = "sprites", feature = "ui"))]
pub(crate) fn picture_size(files: &AssetFiles, path: &str) -> Result<[u32; 2], String> {
    let file = files.read(path).map_err(|e| e.to_string())?;
    if !file.starts_with(b"\x89PNG\r\n\x1a\n") {
        #[cfg(feature = "pictures")]
        return quasar_pictures::size(std::io::Cursor::new(file))
            .map(|(width, height)| [width, height])
            .map_err(|e| e.to_string());
        #[cfg(not(feature = "pictures"))]
        return Err("not a PNG".into());
    }
    let number = |at: usize| {
        file.get(at..at + 4)?
            .try_into()
            .ok()
            .map(u32::from_be_bytes)
    };
    let size = number(16).zip(number(20));
    size.map(|(w, h)| [w, h])
        .ok_or_else(|| "the file ends too early".into())
}
