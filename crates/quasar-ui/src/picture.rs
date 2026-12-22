//! Pictures from files on [`Widget::Image`] nodes.
//!
//! A node names its picture; [`Ui::pictures`] lists those in view at the size
//! they are shown, and [`Ui::set_picture_state`] says how far each one is.
//! Feature `pictures` does both with `quasar-pictures`
//! ([`Ui::load_pictures`]), and `pictures-gpu` uploads what is ready
//! (`UiRenderer::prepare_pictures`).
use crate::math::{Rect, Vec2};
use crate::paint::PaintCommand;
use crate::theme::Color;
use crate::widget::NodeId;
use crate::{Ui, UiError, UiNode, UiResult, Widget};

/// How a picture goes into a node of another shape.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PictureFit {
    /// All of it, with room left at two sides.
    #[default]
    Contain,
    /// The node filled, with two sides of the picture cut off.
    Cover,
}

/// The picture of a [`Widget::Image`] ([`Ui::set_picture`]).
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Picture {
    /// The path of its file, or whatever name the loader knows it by.
    pub source: String,
    pub fit: PictureFit,
}

impl Picture {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            fit: PictureFit::default(),
        }
    }
    #[must_use]
    pub fn cover(mut self) -> Self {
        self.fit = PictureFit::Cover;
        self
    }
}

/// How far a node's picture is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PictureProgress {
    /// The node shows its placeholder.
    #[default]
    Loading,
    /// The node shows the renderer's texture `image`, of this many pixels.
    Ready { image: u64, width: u32, height: u32 },
    /// The node shows its placeholder for good.
    Failed,
}

/// A picture in view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WantedPicture {
    pub node: NodeId,
    pub picture: Picture,
    /// The node's size in physical pixels.
    pub size: (u32, u32),
}

impl Ui {
    /// Shows a picture from a file on a [`Widget::Image`]. Until it is ready
    /// the node is filled with the theme's track colour, under the widget's
    /// own `image` if the renderer has one by that id.
    pub fn set_picture(&mut self, id: NodeId, picture: Option<Picture>) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        if !matches!(node.widget, Widget::Image { .. }) {
            return Err(UiError::InvalidValue);
        }
        if node.picture != picture {
            node.picture = picture;
            node.picture_progress = PictureProgress::Loading;
        }
        Ok(())
    }

    /// Shows another part of the texture on a [`Widget::Image`], such as the
    /// next frame of an animation.
    pub fn set_image_source(&mut self, id: NodeId, part: Option<Rect>) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let Widget::Image { source, .. } = &mut node.widget else {
            return Err(UiError::InvalidValue);
        };
        *source = part;
        Ok(())
    }

    pub fn picture(&self, id: NodeId) -> Option<&Picture> {
        self.nodes.get(&id)?.picture.as_ref()
    }

    /// How far the node's picture is, or `None` if it has none.
    pub fn picture_progress(&self, id: NodeId) -> Option<PictureProgress> {
        let node = self.nodes.get(&id)?;
        node.picture.as_ref().map(|_| node.picture_progress)
    }

    pub fn set_picture_progress(&mut self, id: NodeId, progress: PictureProgress) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        node.picture_progress = progress;
        Ok(())
    }

    /// The pictures of the laid-out nodes that can be seen, in drawing order.
    /// Those scrolled out of view are left out.
    pub fn pictures(&self) -> Vec<WantedPicture> {
        self.layout_entries()
            .iter()
            .filter(|entry| entry.in_view())
            .filter_map(|entry| {
                let node = self.nodes.get(&entry.id).filter(|node| node.visible)?;
                let picture = node.picture.clone()?;
                let pixels = |length: f32| length.round().max(1.0) as u32;
                Some(WantedPicture {
                    node: entry.id,
                    picture,
                    size: (pixels(entry.rect.width), pixels(entry.rect.height)),
                })
            })
            .collect()
    }

    pub(crate) fn paint_picture(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        picture: &Picture,
        rect: Rect,
        placeholder: Color,
    ) {
        let (own, tint) = match &node.widget {
            Widget::Image {
                image,
                source,
                tint,
                ..
            } => (Some((*image, *source)), *tint),
            _ => (None, Color::WHITE),
        };
        let PictureProgress::Ready {
            image,
            width,
            height,
        } = node.picture_progress
        else {
            out.push(PaintCommand::Rect {
                rect,
                color: placeholder,
            });
            if let Some((image, source)) = own {
                out.push(PaintCommand::Sprite {
                    image,
                    rect,
                    source,
                    tint,
                });
            }
            return;
        };
        let size = Vec2::new(width as f32, height as f32);
        let (across, down) = (rect.width / size.x, rect.height / size.y);
        let (rect, source) = match picture.fit {
            PictureFit::Contain => {
                let scale = across.min(down);
                let (width, height) = (size.x * scale, size.y * scale);
                let middle = Rect::new(
                    (rect.x + (rect.width - width) / 2.0).round(),
                    (rect.y + (rect.height - height) / 2.0).round(),
                    width,
                    height,
                );
                (middle, None)
            }
            PictureFit::Cover => {
                let scale = across.max(down).max(f32::MIN_POSITIVE);
                let (width, height) = (rect.width / scale, rect.height / scale);
                // The loader has cut it to the node's shape already, unless
                // it is still at another size.
                let cut = size.x - width > 0.5 || size.y - height > 0.5;
                let source = Rect::new(
                    (size.x - width) / 2.0,
                    (size.y - height) / 2.0,
                    width,
                    height,
                );
                (rect, cut.then_some(source))
            }
        };
        out.push(PaintCommand::Sprite {
            image,
            rect,
            source,
            tint,
        });
    }
}

#[cfg(feature = "pictures")]
impl Ui {
    /// Asks `loader` for the pictures in view and shows what it has: one
    /// frame of the loader. Call it after the last [`Ui::update`] or
    /// [`Ui::layout`] of a frame, before painting. A program that sleeps
    /// also needs `PictureLoader::on_ready` to wake it.
    pub fn load_pictures(&mut self, loader: &mut quasar_pictures::PictureLoader) {
        use quasar_pictures::{Fit, PictureState};
        loader.begin_frame();
        for wanted in self.pictures() {
            let fit = match wanted.picture.fit {
                PictureFit::Contain => Fit::Contain,
                PictureFit::Cover => Fit::Cover,
            };
            let progress = match loader.want(&wanted.picture.source, wanted.size, fit) {
                PictureState::Loading => PictureProgress::Loading,
                PictureState::Failed => PictureProgress::Failed,
                PictureState::Ready(picture) => PictureProgress::Ready {
                    image: picture.id,
                    width: picture.width,
                    height: picture.height,
                },
            };
            if let Some(node) = self.nodes.get_mut(&wanted.node) {
                node.picture_progress = progress;
            }
        }
        loader.end_frame();
    }
}

#[cfg(feature = "pictures-gpu")]
type PictureTextures = std::collections::BTreeMap<u64, quasar_render_2d::DynamicTexture>;

/// The GPU copies of the loader's pictures.
#[cfg(feature = "pictures-gpu")]
#[derive(Default)]
pub(crate) struct LoadedPictures(PictureTextures);

#[cfg(feature = "pictures-gpu")]
impl crate::UiRenderer {
    /// Uploads the pictures `loader` has finished and frees those it has
    /// dropped. Call it before each drawing; without news it does no GPU
    /// work. One loader goes with one renderer, because the pixels move out
    /// of the loader. After the GPU is replaced, call
    /// `PictureLoader::clear`.
    pub fn prepare_pictures(
        &mut self,
        state: &mut quasar_render_2d::RenderState2D,
        gal: &quasar_render_2d::Gpu,
        textures: &mut quasar_render_2d::Textures,
        loader: &mut quasar_pictures::PictureLoader,
    ) -> quasar_render_2d::GraphicsResult<()> {
        for (image, pixels) in loader.take_pixels() {
            let (width, height) = (pixels.width, pixels.height);
            let texture = state.create_dynamic_texture(gal, textures, width, height)?;
            state.update_dynamic_texture_owned(texture, pixels.rgba)?;
            self.set_texture(image, texture.id());
            self.pictures.0.insert(image, texture);
        }
        for image in loader.take_removed() {
            if let Some(texture) = self.pictures.0.remove(&image) {
                self.remove_texture(image);
                state.destroy_dynamic_texture(gal, textures, texture)?;
            }
        }
        Ok(())
    }
}
