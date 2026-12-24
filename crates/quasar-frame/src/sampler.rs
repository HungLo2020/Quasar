//! Samplers described as data.
use crate::Gpu;
use vulkanic_gal::*;

/// How a texture is sampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PassSampler {
    pub filter: FilterMode,
    /// Filtering between mip levels; `None` samples the first level only.
    pub mips: Option<MipmapFilterMode>,
    pub wrap: AddressMode,
    /// For shadow samplers (`sampler2DShadow`, `sampler_comparison`).
    pub compare: Option<CompareFunction>,
}

impl PassSampler {
    pub const NEAREST: Self = Self {
        filter: FilterMode::Nearest,
        mips: None,
        wrap: AddressMode::ClampToEdge,
        compare: None,
    };
    pub const LINEAR: Self = Self {
        filter: FilterMode::Linear,
        ..Self::NEAREST
    };
    /// Linear, between mip levels too.
    pub const MIPMAPPED: Self = Self {
        mips: Some(MipmapFilterMode::Linear),
        ..Self::LINEAR
    };
    pub const fn wrap(mut self, wrap: AddressMode) -> Self {
        self.wrap = wrap;
        self
    }
    pub const fn compare(mut self, compare: CompareFunction) -> Self {
        self.compare = Some(compare);
        self
    }

    /// The nearest that works with a texture that may not be filterable
    /// ([`filterable`](crate::filterable)).
    pub fn on(self, filterable: bool) -> Self {
        if filterable || self.compare.is_some() {
            return self;
        }
        Self {
            filter: FilterMode::Nearest,
            mips: self.mips.map(|_| MipmapFilterMode::Nearest),
            ..self
        }
    }

    /// What a bind group layout says about it.
    pub fn binding_type(self) -> SamplerBindingType {
        if self.compare.is_some() {
            SamplerBindingType::Comparison
        } else if self.filter == FilterMode::Linear || self.mips == Some(MipmapFilterMode::Linear) {
            SamplerBindingType::Filtering
        } else {
            SamplerBindingType::NonFiltering
        }
    }

    pub fn create(self, gpu: &Gpu) -> Sampler {
        gpu.device.create_sampler(&SamplerDescriptor {
            label: Some("pass sampler"),
            address_mode_u: self.wrap,
            address_mode_v: self.wrap,
            address_mode_w: self.wrap,
            mag_filter: self.filter,
            min_filter: self.filter,
            mipmap_filter: self.mips.unwrap_or(MipmapFilterMode::Nearest),
            lod_max_clamp: if self.mips.is_some() { 32.0 } else { 0.0 },
            compare: self.compare,
            ..Default::default()
        })
    }
}
