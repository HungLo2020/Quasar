/// Some of the 256 [variants](crate::EncodedLayer::variant) of a layer.
///
/// ```
/// use quasar_render_voxel::VariantSet;
///
/// let sides: VariantSet = [0, 1, 4].into_iter().collect();
/// assert!(sides.contains(4) && !sides.contains(2));
/// assert_eq!(VariantSet::from(7), VariantSet::NONE.with(7));
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct VariantSet([u64; 4]);

impl VariantSet {
    pub const NONE: Self = Self([0; 4]);
    pub const ALL: Self = Self([u64::MAX; 4]);

    /// This set and `variant`.
    #[must_use]
    #[inline]
    pub const fn with(mut self, variant: u8) -> Self {
        self.0[(variant >> 6) as usize] |= 1 << (variant & 63);
        self
    }

    #[inline]
    pub const fn contains(self, variant: u8) -> bool {
        self.0[(variant >> 6) as usize] >> (variant & 63) & 1 == 1
    }
}

impl From<u8> for VariantSet {
    #[inline]
    fn from(variant: u8) -> Self {
        Self::NONE.with(variant)
    }
}

impl FromIterator<u8> for VariantSet {
    fn from_iter<I: IntoIterator<Item = u8>>(variants: I) -> Self {
        variants.into_iter().fold(Self::NONE, Self::with)
    }
}
