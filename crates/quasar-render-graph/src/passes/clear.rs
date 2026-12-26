//! Clears of a step without a program, in as few render passes as they fit in.
use vulkanic_gal::*;

/// A texture and the value that it is cleared to.
pub(super) struct Clear<'a> {
    pub view: &'a TextureView,
    /// Whether the view is of the texture's largest level. A view of the game
    /// doesn't tell its level.
    pub is_full: bool,
    pub color: Color,
}

impl Clear<'_> {
    /// Its size and samples, as far as they are known.
    fn extent(&self) -> Option<(u32, u32, u32)> {
        let texture = self.view.texture();
        self.is_full.then(|| {
            let samples = texture.sample_count();
            (texture.width(), texture.height(), samples)
        })
    }
}

/// Takes what one render pass can clear out of `left`, which is not empty: the
/// first, and those of its size as far as `limits` allow. A texture that is
/// cleared twice waits for a later pass, so that the last value stays.
pub(super) fn take_pass<'a>(left: &mut Vec<Clear<'a>>, limits: &Limits) -> Vec<Clear<'a>> {
    let most = limits.max_color_attachment_bytes_per_sample;
    let extent = left[0].extent();
    let mut seen: Vec<&Texture> = Vec::new();
    let (mut count, mut bytes) = (0, 0_u32);
    left.extract_if(.., |clear| {
        let texture = clear.view.texture();
        let is_new = !seen.contains(&texture);
        seen.push(texture);
        let format = texture.format();
        let align = format.target_component_alignment().unwrap_or(1);
        let cost = format.target_pixel_byte_cost().unwrap_or(most);
        let with = bytes.next_multiple_of(align) + cost;
        let fits = is_new
            && extent.is_some()
            && clear.extent() == extent
            && count < limits.max_color_attachments
            && with <= most;
        let taken = count == 0 || fits;
        if taken {
            (count, bytes) = (count + 1, with);
        }
        taken
    })
    .collect()
}
