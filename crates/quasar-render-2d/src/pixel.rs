//! Eight reusable per-pixel mask bits. GPU realization uses native stencil state;
//! the reference renderer implements the same compare/replace rules in a byte plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PixelState {
    /// Pass when (stored & read_mask) == (reference & read_mask).
    pub read_mask: u8,
    pub reference: u8,
    /// Replace these bits with reference after coverage and comparison pass.
    pub write_mask: u8,
    pub color_write: bool,
    /// Inclusive threshold on sampled alpha * tint alpha, in bytes.
    pub alpha_min: u8,
    /// Also drop pixels whose sampled alpha * tint alpha is exactly zero, as
    /// a shader's `if (color.a <= 0.0) discard;` does. `alpha_min: 1` drops
    /// faint pixels below half a level too, which still blend visibly.
    pub discard_zero_alpha: bool,
    /// Exclude this raw index from coverage, independent of palette color/alpha.
    pub exclude_index: Option<u8>,
}
impl Default for PixelState {
    fn default() -> Self {
        Self {
            read_mask: 0,
            reference: 0,
            write_mask: 0,
            color_write: true,
            alpha_min: 0,
            discard_zero_alpha: false,
            exclude_index: None,
        }
    }
}
