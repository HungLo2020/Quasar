# quasar-pictures

Loads and scales pictures in the background for [Quasar](../../README.md), for lists
of covers, thumbnails and screenshots. Only what you ask for each frame is loaded,
and recent pictures are kept up to a memory limit.

```rust
use quasar_pictures::{Fit, PictureConfig, PictureLoader, PictureState};

let mut pictures = PictureLoader::new(PictureConfig::default())?;

// Each frame, ask for the pictures in view:
pictures.begin_frame();
match pictures.want("covers/pong.png", (200, 300), Fit::Cover) {
    PictureState::Ready(picture) => println!("{} by {}", picture.width, picture.height),
    PictureState::Loading => {} // draw a placeholder
    PictureState::Failed => {}  // pictures.failures() says why
}
pictures.end_frame();
```

`decode` and `shrink` do the same for a single picture, without threads.

```toml
quasar-pictures = { git = "https://github.com/HungLo2020/Quasar" }
```

`pack` finds places for pictures of different sizes in one texture, and `Packer` does
so one at a time. Neither needs a feature. [`examples/sheet.rs`](examples/sheet.rs)
packs picture files into a sprite sheet:

```sh
cargo run -p quasar-pictures --example sheet -- icons.png apple.png sword.png chest.png
```

`PackedPicture` (feature `packed`) is a picture that graphics cards read as it is, in
BC1, BC3, BC4, BC5 or BC7, with its smaller copies. It reads and writes KTX2 files, and
unpacks them for cards that can't read them. [`quasar-cook`](../quasar-cook/README.md)
makes them.

PNG and JPEG always work. The features `webp`, `gif` and `bmp` add those formats; of
an animation, the first frame is used. In the `quasar` crate, use the `pictures`
feature, which also shows these pictures in `quasar-ui`'s `Image` widgets.

Guides: [Desktop programs](../../docs/desktop-programs.md#pictures-from-files),
[Packing a sprite sheet](../../docs/rendering-2d.md#one-sheet-from-many-pictures),
[Cooking assets](../../docs/cooking.md)
