//! What a shader reads and writes, and the bind group layouts that follow.
use crate::{Gpu, GraphicsResult, error};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use vulkanic_gal::naga as ir;
use vulkanic_gal::*;

/// What a shader declares at a `(group, binding)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderResource {
    Texture {
        dimension: TextureViewDimension,
        multisampled: bool,
        kind: TextureKind,
    },
    /// A storage texture.
    Image {
        dimension: TextureViewDimension,
        access: StorageTextureAccess,
    },
    Sampler,
    Uniform {
        /// The least number of bytes.
        size: u32,
    },
    Storage {
        read_only: bool,
        /// The least number of bytes.
        size: u32,
    },
}

/// What a shader gets when it reads a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureKind {
    Float,
    Depth,
    Sint,
    Uint,
}

/// A resource that a shader stage uses.
#[derive(Clone, Debug, PartialEq)]
pub struct UsedResource {
    pub group: u32,
    pub binding: u32,
    /// The name in the shader, or an empty text.
    pub name: String,
    pub resource: ShaderResource,
    /// The stage that uses it.
    pub stage: ShaderStages,
    /// For a sampler: the groups and bindings of the textures that this stage
    /// samples with it.
    pub sampled: Vec<(u32, u32)>,
}

/// What a game puts at a binding, as far as its layout depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingKind {
    /// A texture of this format, sampled or as a storage texture.
    Texture(TextureFormat),
    Sampler(SamplerBindingType),
    /// A buffer or a part of one.
    Buffer,
    /// A uniform buffer whose offset is given when the group is set.
    MovingUniform,
}

/// The resources that the entry points `entries` (indices into the module's)
/// use. `info` is what the validator found out about `module`. A resource
/// that several of them use is listed once for each.
pub fn used_resources(
    module: &ir::Module,
    info: &ir::valid::ModuleInfo,
    entries: impl IntoIterator<Item = usize>,
) -> GraphicsResult<Vec<UsedResource>> {
    let mut used = Vec::new();
    for entry in entries {
        let uses = info.get_entry_point(entry);
        let stage = match module.entry_points[entry].stage {
            ir::ShaderStage::Vertex => ShaderStages::VERTEX,
            ir::ShaderStage::Fragment => ShaderStages::FRAGMENT,
            ir::ShaderStage::Compute => ShaderStages::COMPUTE,
            other => return Err(error(format!("{other:?} stages are not supported"))),
        };
        for (handle, variable) in module.global_variables.iter() {
            let Some(at) = &variable.binding else {
                continue;
            };
            if uses[handle].is_empty() {
                continue;
            }
            let name = variable.name.clone().unwrap_or_default();
            let with = uses.sampling_set.iter().filter(|s| s.sampler == handle);
            let textures = with.map(|s| &module.global_variables[s.image]);
            let places = textures.filter_map(|t| t.binding.as_ref());
            let mut sampled: Vec<_> = places.map(|at| (at.group, at.binding)).collect();
            sampled.sort_unstable();
            used.push(UsedResource {
                resource: resource(module, variable).map_err(|e| {
                    error(format!("`{name}` at ({}, {}): {e}", at.group, at.binding))
                })?,
                group: at.group,
                binding: at.binding,
                name,
                stage,
                sampled,
            });
        }
    }
    Ok(used)
}

/// Whether textures of a format can be sampled with a linear filter.
pub fn filterable(gpu: &Gpu, format: TextureFormat) -> bool {
    !format.has_depth_aspect()
        && matches!(
            format.sample_type(None, Some(gpu.device.features())),
            Some(TextureSampleType::Float { filterable: true })
        )
}

/// "`name` at (group, binding)".
impl fmt::Display for UsedResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` at ({}, {})", self.name, self.group, self.binding)
    }
}

impl UsedResource {
    /// The type of the layout entry when the game puts a `kind` here.
    fn layout_type(&self, gpu: &Gpu, kind: BindingKind) -> GraphicsResult<BindingType> {
        let buffer = |ty| BindingType::Buffer {
            ty,
            has_dynamic_offset: kind == BindingKind::MovingUniform,
            min_binding_size: None,
        };
        Ok(match (self.resource, kind) {
            (
                ShaderResource::Texture {
                    dimension,
                    multisampled,
                    kind,
                },
                BindingKind::Texture(format),
            ) => BindingType::Texture {
                sample_type: match kind {
                    TextureKind::Depth => TextureSampleType::Depth,
                    TextureKind::Sint => TextureSampleType::Sint,
                    TextureKind::Uint => TextureSampleType::Uint,
                    TextureKind::Float => TextureSampleType::Float {
                        filterable: !multisampled && filterable(gpu, format),
                    },
                },
                view_dimension: dimension,
                multisampled,
            },
            (ShaderResource::Image { dimension, access }, BindingKind::Texture(format)) => {
                BindingType::StorageTexture {
                    access,
                    format,
                    view_dimension: dimension,
                }
            }
            (ShaderResource::Sampler, BindingKind::Sampler(ty)) => BindingType::Sampler(ty),
            (ShaderResource::Uniform { .. }, BindingKind::Buffer | BindingKind::MovingUniform) => {
                buffer(BufferBindingType::Uniform)
            }
            (ShaderResource::Storage { read_only, .. }, BindingKind::Buffer) => {
                buffer(BufferBindingType::Storage { read_only })
            }
            (resource, kind) => {
                return Err(error(format!(
                    "the shader has a {resource:?} here, the game a {kind:?}"
                )));
            }
        })
    }

    /// Checks that a part of a buffer (`what`) can be bound here.
    pub fn check_part(
        &self,
        limits: &Limits,
        what: &str,
        offset: BufferAddress,
        size: BufferAddress,
    ) -> GraphicsResult<()> {
        let (needs, align) = match self.resource {
            ShaderResource::Uniform { size } => (size, limits.min_uniform_buffer_offset_alignment),
            ShaderResource::Storage { size, .. } => {
                (size, limits.min_storage_buffer_offset_alignment)
            }
            _ => return Ok(()),
        };
        if size < u64::from(needs.max(1)) {
            return Err(error(format!(
                "{self}: the block has {needs} bytes, {what} {size}"
            )));
        }
        if !offset.is_multiple_of(u64::from(align)) {
            return Err(error(format!(
                "{self}: {what} starts at byte {offset}, which is no multiple of {align}"
            )));
        }
        Ok(())
    }
}

/// The bind group layout entries of a program, collected from its stages.
#[derive(Clone, Debug, Default)]
pub struct LayoutEntries(BTreeMap<(u32, u32), BindGroupLayoutEntry>);

impl LayoutEntries {
    /// Adds a resource that a stage uses and what the game puts there.
    /// Returns whether no other stage used it before.
    pub fn add(
        &mut self,
        gpu: &Gpu,
        used: &UsedResource,
        kind: BindingKind,
    ) -> GraphicsResult<bool> {
        let what = |e| error(format!("{used}: {e}"));
        let ty = used.layout_type(gpu, kind).map_err(what)?;
        match self.0.entry((used.group, used.binding)) {
            Entry::Occupied(mut entry) if entry.get().ty == ty => {
                entry.get_mut().visibility |= used.stage;
                Ok(false)
            }
            Entry::Occupied(_) => Err(what(error("the two stages have different things here"))),
            Entry::Vacant(entry) => {
                entry.insert(BindGroupLayoutEntry {
                    binding: used.binding,
                    visibility: used.stage,
                    ty,
                    count: None,
                });
                Ok(true)
            }
        }
    }

    /// The entries of each group from the first to the last one used, by
    /// binding number. Groups in between that nothing uses are empty.
    pub fn groups(&self) -> Vec<Vec<BindGroupLayoutEntry>> {
        let mut groups = Vec::new();
        for ((group, _), entry) in &self.0 {
            groups.resize_with(groups.len().max(*group as usize + 1), Vec::new);
            groups[*group as usize].push(*entry);
        }
        groups
    }
}

fn resource(module: &ir::Module, variable: &ir::GlobalVariable) -> GraphicsResult<ShaderResource> {
    let ty = &module.types[variable.ty].inner;
    Ok(match (variable.space, ty) {
        (ir::AddressSpace::Uniform, ty) => ShaderResource::Uniform {
            size: ty.size(module.to_ctx()),
        },
        (ir::AddressSpace::Storage { access }, ty) => ShaderResource::Storage {
            read_only: !access.contains(ir::StorageAccess::STORE),
            size: ty.size(module.to_ctx()),
        },
        (_, ir::TypeInner::Sampler { .. }) => ShaderResource::Sampler,
        (
            _,
            ir::TypeInner::Image {
                dim,
                arrayed,
                class,
            },
        ) => {
            let dimension = match (dim, arrayed) {
                (ir::ImageDimension::D1, _) => TextureViewDimension::D1,
                (ir::ImageDimension::D2, false) => TextureViewDimension::D2,
                (ir::ImageDimension::D2, true) => TextureViewDimension::D2Array,
                (ir::ImageDimension::D3, _) => TextureViewDimension::D3,
                (ir::ImageDimension::Cube, false) => TextureViewDimension::Cube,
                (ir::ImageDimension::Cube, true) => TextureViewDimension::CubeArray,
            };
            let (kind, multisampled) = match class {
                ir::ImageClass::Depth { multi } => (TextureKind::Depth, *multi),
                ir::ImageClass::Sampled { kind, multi } => (
                    match kind {
                        ir::ScalarKind::Sint => TextureKind::Sint,
                        ir::ScalarKind::Uint => TextureKind::Uint,
                        _ => TextureKind::Float,
                    },
                    *multi,
                ),
                ir::ImageClass::Storage { access, .. } => {
                    return Ok(ShaderResource::Image {
                        dimension,
                        access: storage_access(*access)?,
                    });
                }
                ir::ImageClass::External => {
                    return Err(error("programs can't use external textures"));
                }
            };
            ShaderResource::Texture {
                dimension,
                multisampled,
                kind,
            }
        }
        _ => return Err(error("programs can't use arrays of resources")),
    })
}

fn storage_access(access: ir::StorageAccess) -> GraphicsResult<StorageTextureAccess> {
    if access.contains(ir::StorageAccess::ATOMIC) {
        return Err(error("programs can't use atomic storage textures"));
    }
    let writes = access.contains(ir::StorageAccess::STORE);
    Ok(match (access.contains(ir::StorageAccess::LOAD), writes) {
        (true, true) => StorageTextureAccess::ReadWrite,
        (true, false) => StorageTextureAccess::ReadOnly,
        _ => StorageTextureAccess::WriteOnly,
    })
}
