//! What a game gives its own shaders, as data: [`ProgramBindings`]. And what
//! a renderer needs to bind it: [`ProgramBinder`].
use crate::{
    BindingKind, Gpu, GraphicsResult, LayoutEntries, PassSampler, ShaderResource, UsedResource,
    error, validation_scope,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use vulkanic_gal::*;

/// The textures, samplers and buffers that a game's own program reads, by
/// group and binding number. The renderer that runs the program finds out
/// what the shader declares there and makes the layouts and bind groups.
///
/// ```
/// # use quasar_frame::{PassSampler, ProgramBindings};
/// # use vulkanic_gal::{Buffer, TextureView};
/// # fn f(noise: &TextureView, lights: &Buffer, seconds: f32) -> ProgramBindings {
/// ProgramBindings::new()
///     .texture(1, 0, noise)
///     .sampler(1, 1, PassSampler::LINEAR)
///     .buffer(1, 2, lights.slice(..))
///     .block(1, 3, &seconds.to_ne_bytes())
/// # }
/// ```
///
/// Make the list anew in every frame or keep it, as you like: a renderer
/// compares what is in it. As long as that stays the same it makes nothing
/// new, and the bytes of a [`block`](Self::block) may change all the time.
/// The list may hold more than a program uses, so one can serve many
/// programs. What a program uses and the list lacks is an error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgramBindings {
    list: Vec<Listed>,
}

#[derive(Clone, Debug, PartialEq)]
struct Listed {
    group: u32,
    binding: u32,
    value: Value,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Texture(TextureView),
    Sampler(PassSampler),
    /// With offset and size.
    Buffer(Buffer, u64, u64),
    Block(Vec<u8>),
}

impl ProgramBindings {
    pub fn new() -> Self {
        Self::default()
    }
    /// A texture that the program samples, loads from or, if the shader
    /// declares a storage texture, writes.
    pub fn texture(self, group: u32, binding: u32, view: &TextureView) -> Self {
        self.with(group, binding, Value::Texture(view.clone()))
    }
    pub fn sampler(self, group: u32, binding: u32, sampler: PassSampler) -> Self {
        self.with(group, binding, Value::Sampler(sampler))
    }
    /// A buffer of the game's, or a part of it, for a uniform or a storage
    /// block. A part starts at a multiple of the device's
    /// `min_uniform_buffer_offset_alignment` or
    /// `min_storage_buffer_offset_alignment` (at most 256).
    pub fn buffer(self, group: u32, binding: u32, part: BufferSlice<'_>) -> Self {
        let value = Value::Buffer(part.buffer().clone(), part.offset(), part.size());
        self.with(group, binding, value)
    }
    /// The bytes of a uniform block, in the shader's layout. The renderer
    /// keeps the buffer. Each draw sees the bytes it was given, also when
    /// several draws of a frame give different ones. A program can have
    /// eight such blocks on most devices.
    pub fn block(mut self, group: u32, binding: u32, bytes: &[u8]) -> Self {
        self.set_block(group, binding, bytes);
        self
    }
    /// Like [`block`](Self::block), in a list that is kept.
    pub fn set_block(&mut self, group: u32, binding: u32, bytes: &[u8]) {
        if let Some(Listed {
            value: Value::Block(old),
            ..
        }) = self.at_mut(group, binding)
        {
            old.clear();
            old.extend_from_slice(bytes);
        } else {
            self.set(group, binding, Value::Block(bytes.to_vec()));
        }
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    fn with(mut self, group: u32, binding: u32, value: Value) -> Self {
        self.set(group, binding, value);
        self
    }
    fn set(&mut self, group: u32, binding: u32, value: Value) {
        match self.at_mut(group, binding) {
            Some(listed) => listed.value = value,
            None => self.list.push(Listed {
                group,
                binding,
                value,
            }),
        }
    }
    fn at_mut(&mut self, group: u32, binding: u32) -> Option<&mut Listed> {
        self.list
            .iter_mut()
            .find(|l| (l.group, l.binding) == (group, binding))
    }
    /// The index in the list of what a program uses.
    fn index_of(&self, used: &UsedResource) -> GraphicsResult<usize> {
        self.list
            .iter()
            .position(|l| (l.group, l.binding) == (used.group, used.binding))
            .ok_or_else(|| error(format!("{used}: the game gave nothing at this binding")))
    }
}

/// What a value is for the layout of a program that uses it as `used`.
fn kind(value: &Value, used: &UsedResource) -> BindingKind {
    match value {
        Value::Texture(view) => {
            let format = view.texture().format();
            BindingKind::Texture(match used.resource {
                // Shaders can't write sRGB, only a plain view of it.
                ShaderResource::Image { .. } => format.remove_srgb_suffix(),
                _ => format,
            })
        }
        Value::Sampler(sampler) => BindingKind::Sampler(sampler.binding_type()),
        Value::Buffer(..) => BindingKind::Buffer,
        Value::Block(_) => BindingKind::MovingUniform,
    }
}

/// Bind group layouts, one for each list of entries, so that equal programs
/// share them. Clones share the layouts, also between threads.
#[derive(Clone, Default)]
pub struct LayoutCache(Arc<Mutex<HashMap<Vec<BindGroupLayoutEntry>, BindGroupLayout>>>);

impl LayoutCache {
    pub fn get(
        &self,
        gpu: &Gpu,
        entries: Vec<BindGroupLayoutEntry>,
    ) -> GraphicsResult<BindGroupLayout> {
        let mut layouts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(layout) = layouts.get(&entries) {
            return Ok(layout.clone());
        }
        let layout = validation_scope(gpu, || {
            gpu.device
                .create_bind_group_layout(&BindGroupLayoutDescriptor {
                    label: Some("program bindings"),
                    entries: &entries,
                })
        })?;
        layouts.insert(entries, layout.clone());
        Ok(layout)
    }
}

/// What a compiled program uses, with the layouts it was bound with so far.
pub struct ProgramInterface {
    used: Vec<UsedResource>,
    layouts: Mutex<Vec<(LayoutKey, Arc<ProgramLayouts>)>>,
}

/// The first group, and what is at each resource used.
type LayoutKey = (u32, Vec<BindingKind>);

/// The layouts of the game's groups of a program.
pub struct ProgramLayouts {
    /// The number of the first of them.
    pub first: u32,
    /// Of this group and those that follow.
    pub groups: Vec<BindGroupLayout>,
    /// The binding numbers in each group.
    bindings: Vec<Vec<u32>>,
}

impl ProgramInterface {
    /// `used` is what all stages use ([`used_resources`](crate::used_resources)).
    pub fn new(used: Vec<UsedResource>) -> Self {
        Self {
            used,
            layouts: Mutex::default(),
        }
    }

    /// The layouts of groups `first` and up when the program is drawn with
    /// `bindings`. Groups before that are not the bindings' to give.
    pub fn layouts(
        &self,
        gpu: &Gpu,
        cache: &LayoutCache,
        bindings: &ProgramBindings,
        first: u32,
    ) -> GraphicsResult<Arc<ProgramLayouts>> {
        if let Some(l) = bindings.list.iter().find(|l| l.group < first) {
            return Err(error(format!(
                "bindings at ({}, {}): the bindings start at group {first} here",
                l.group, l.binding
            )));
        }
        let mut kinds = Vec::with_capacity(self.used.len());
        for used in self.used_from(first) {
            kinds.push(kind(&bindings.list[bindings.index_of(used)?].value, used));
        }
        let key = (first, kinds);
        let mut made = self.layouts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, layouts)) = made.iter().find(|(k, _)| *k == key) {
            return Ok(layouts.clone());
        }
        let mut entries = LayoutEntries::default();
        for (used, kind) in self.used_from(first).zip(&key.1) {
            entries.add(gpu, used, *kind)?;
        }
        let groups: Vec<_> = entries.groups().into_iter().skip(first as usize).collect();
        let numbers = |g: &Vec<BindGroupLayoutEntry>| g.iter().map(|e| e.binding).collect();
        let layouts = Arc::new(ProgramLayouts {
            first,
            bindings: groups.iter().map(numbers).collect(),
            groups: groups
                .into_iter()
                .map(|entries| cache.get(gpu, entries))
                .collect::<GraphicsResult<_>>()?,
        });
        made.push((key, layouts.clone()));
        Ok(layouts)
    }

    fn used_from(&self, first: u32) -> impl Iterator<Item = &UsedResource> {
        self.used.iter().filter(move |u| u.group >= first)
    }
}

/// What a bind group holds at a binding.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BoundValue {
    Texture(TextureView),
    Sampler(Sampler),
    /// With offset and size.
    Buffer(Buffer, BufferAddress, BufferAddress),
}

impl BoundValue {
    fn resource(&self) -> BindingResource<'_> {
        match self {
            Self::Texture(view) => BindingResource::TextureView(view),
            Self::Sampler(sampler) => BindingResource::Sampler(sampler),
            Self::Buffer(buffer, offset, size) => BindingResource::Buffer(BufferBinding {
                buffer,
                offset: *offset,
                size: BufferSize::new(*size),
            }),
        }
    }
}

/// How long a bind group is kept that nothing uses. It keeps its textures
/// in memory.
const KEPT: Duration = Duration::from_secs(2);

/// Bind groups by what is in them. One that was not used for two seconds is
/// let go, with the textures and buffers in it.
#[derive(Default)]
pub struct BindGroups {
    groups: HashMap<GroupKey, (BindGroup, Instant)>,
    /// Reused for looking up.
    key: Option<GroupKey>,
    /// When [`sweep`](Self::sweep) was last called, and when it last looked.
    now: Option<Instant>,
    swept: Option<Instant>,
    made: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GroupKey {
    layout: BindGroupLayout,
    values: Vec<(u32, BoundValue)>,
}

impl BindGroups {
    /// The bind group with `values` by binding number, made if there is none
    /// yet.
    pub fn get(
        &mut self,
        gpu: &Gpu,
        layout: &BindGroupLayout,
        values: impl IntoIterator<Item = (u32, BoundValue)>,
    ) -> GraphicsResult<BindGroup> {
        let mut key = self.key.take().unwrap_or_else(|| GroupKey {
            layout: layout.clone(),
            values: Vec::new(),
        });
        key.layout.clone_from(layout);
        key.values.clear();
        key.values.extend(values);
        let now = *self.now.get_or_insert_with(Instant::now);
        if let Some((group, used)) = self.groups.get_mut(&key) {
            *used = now;
            let group = group.clone();
            key.values.clear();
            self.key = Some(key);
            return Ok(group);
        }
        let entries: Vec<_> = key
            .values
            .iter()
            .map(|(binding, value)| BindGroupEntry {
                binding: *binding,
                resource: value.resource(),
            })
            .collect();
        let group = validation_scope(gpu, || {
            gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("program bindings"),
                layout,
                entries: &entries,
            })
        })?;
        self.made += 1;
        self.groups.insert(key, (group.clone(), now));
        Ok(group)
    }

    /// Lets go of what was not used for a while. Call it before the groups of
    /// a frame are asked for.
    pub fn sweep(&mut self) {
        let now = Instant::now();
        self.now = Some(now);
        if self.swept.is_none_or(|at| now - at >= KEPT / 2) {
            self.swept = Some(now);
            self.groups.retain(|_, (_, used)| now - *used < KEPT);
        }
    }

    pub fn clear(&mut self) {
        self.groups.clear();
    }
    /// Bind groups made so far, those let go included.
    pub fn made(&self) -> usize {
        self.made
    }
    pub fn len(&self) -> usize {
        self.groups.len()
    }
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

/// The least size of a [`Page`].
const PAGE: u64 = 64 * 1024;

/// A buffer with the blocks of many draws.
struct Page {
    buffer: Buffer,
    /// What the buffer holds once `dirty` is written.
    bytes: Vec<u8>,
    dirty: Range<usize>,
    used: usize,
    /// Held by everything recorded from it, until the GPU has run that.
    users: Arc<()>,
}

impl Page {
    fn new(gpu: &Gpu, size: usize) -> Self {
        let size = (size as u64).next_power_of_two().max(PAGE);
        Self {
            buffer: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("program blocks"),
                size,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            bytes: vec![0; size as usize],
            dirty: 0..0,
            used: 0,
            users: Arc::default(),
        }
    }

    /// Takes `size` bytes if they fit.
    fn take(&mut self, size: usize) -> Option<usize> {
        if Arc::strong_count(&self.users) == 1 {
            self.used = 0;
        }
        let at = self.used;
        (at + size <= self.bytes.len()).then(|| {
            self.used += size;
            at
        })
    }

    fn write(&mut self, at: usize, bytes: &[u8]) {
        let range = at..at + bytes.len();
        if self.bytes[range.clone()] == *bytes {
            return;
        }
        self.bytes[range.clone()].copy_from_slice(bytes);
        self.dirty = if self.dirty.is_empty() {
            range
        } else {
            self.dirty.start.min(range.start)..self.dirty.end.max(range.end)
        };
    }
}

/// A program's bindings, ready to be set.
pub struct BoundProgram {
    pub layouts: Arc<ProgramLayouts>,
    /// For group [`ProgramLayouts::first`] and those that follow: the bind
    /// group and its dynamic offsets.
    pub groups: Vec<(BindGroup, Vec<DynamicOffset>)>,
}

/// What was recorded still reads blocks: hold this until the GPU has run it
/// (`on_submitted_work_done` of the pass or encoder), or until it is dropped.
#[must_use = "the blocks are overwritten once this is dropped"]
pub struct BlocksInUse(#[allow(dead_code, reason = "held for its count")] Vec<Arc<()>>);

/// Turns [`ProgramBindings`] into bind groups, for a renderer that runs
/// programs of a game's own. Between [`start`](Self::start) and
/// [`finish`](Self::finish) it prepares one recording.
#[derive(Default)]
pub struct ProgramBinder {
    layouts: LayoutCache,
    samplers: HashMap<PassSampler, Sampler>,
    groups: BindGroups,
    pages: Vec<Page>,
    page: usize,
    limits: Option<Limits>,
    // Of this recording, by address: what is borrowed for it stays put.
    blocks: HashMap<usize, BlocksAt>,
    bound: Vec<BoundProgram>,
    index: HashMap<(usize, usize, u32), usize>,
    last: Option<((usize, usize, u32), usize)>,
    in_use: Vec<Arc<()>>,
    made_before: usize,
}

/// Where the blocks of a list are.
#[derive(Clone)]
struct BlocksAt {
    page: usize,
    /// By index in the list; `None` for what is no block.
    offsets: Arc<[Option<DynamicOffset>]>,
}

impl ProgramBinder {
    /// A binder that takes its layouts from `layouts`.
    pub fn new(layouts: LayoutCache) -> Self {
        Self {
            layouts,
            ..Self::default()
        }
    }

    /// Forgets the last recording.
    pub fn start(&mut self) {
        self.blocks.clear();
        self.bound.clear();
        self.index.clear();
        self.last = None;
        self.in_use.clear();
        self.groups.sweep();
        self.made_before = self.groups.made();
    }

    /// Prepares `bindings` for a program, from group `first` on. The result
    /// is for [`bound`](Self::bound). The same references again cost
    /// next to nothing. Both must live until [`finish`](Self::finish).
    pub fn bind(
        &mut self,
        gpu: &Gpu,
        program: &ProgramInterface,
        bindings: &ProgramBindings,
        first: u32,
    ) -> GraphicsResult<usize> {
        let key = (
            std::ptr::from_ref(program).addr(),
            std::ptr::from_ref(bindings).addr(),
            first,
        );
        if let Some((last, index)) = self.last
            && last == key
        {
            return Ok(index);
        }
        let index = match self.index.get(&key) {
            Some(index) => *index,
            None => {
                let bound = self.make(gpu, program, bindings, first)?;
                self.bound.push(bound);
                self.index.insert(key, self.bound.len() - 1);
                self.bound.len() - 1
            }
        };
        self.last = Some((key, index));
        Ok(index)
    }

    pub fn bound(&self, index: usize) -> &BoundProgram {
        &self.bound[index]
    }

    /// Bind groups made for this recording: 0 in a steady frame.
    pub fn bind_groups_created(&self) -> usize {
        self.groups.made() - self.made_before
    }

    /// Uploads the blocks. They are in place for all commands submitted from
    /// now on.
    pub fn finish(&mut self, gpu: &Gpu) -> Option<BlocksInUse> {
        for page in &mut self.pages {
            let dirty = std::mem::take(&mut page.dirty);
            if !dirty.is_empty() {
                let bytes = &page.bytes[dirty.clone()];
                gpu.queue
                    .write_buffer(&page.buffer, dirty.start as u64, bytes);
            }
        }
        (!self.in_use.is_empty()).then(|| BlocksInUse(std::mem::take(&mut self.in_use)))
    }

    fn make(
        &mut self,
        gpu: &Gpu,
        program: &ProgramInterface,
        bindings: &ProgramBindings,
        first: u32,
    ) -> GraphicsResult<BoundProgram> {
        let layouts = program.layouts(gpu, &self.layouts, bindings, first)?;
        let limits = self.limits.get_or_insert_with(|| gpu.device.limits());
        for used in program.used_from(first) {
            match &bindings.list[bindings.index_of(used)?].value {
                Value::Buffer(_, offset, size) => {
                    used.check_part(limits, "the part of the buffer", *offset, *size)?;
                }
                Value::Block(bytes) => {
                    used.check_part(limits, "the game's bytes are", 0, padded(bytes) as u64)?;
                }
                _ => {}
            }
        }
        let align = limits.min_uniform_buffer_offset_alignment as usize;
        let blocks = self.place(gpu, bindings, align);
        let mut groups = Vec::with_capacity(layouts.groups.len());
        for (i, (layout, numbers)) in layouts.groups.iter().zip(&layouts.bindings).enumerate() {
            let group = first + i as u32;
            let mut offsets = Vec::new();
            let listed = |binding: u32| {
                let at = |l: &Listed| (l.group, l.binding) == (group, binding);
                bindings.list.iter().position(at).expect("in the layout")
            };
            let values = numbers.iter().map(|&binding| {
                let at = listed(binding);
                let value = match &bindings.list[at].value {
                    Value::Texture(view) => BoundValue::Texture(view.clone()),
                    Value::Sampler(sampler) => BoundValue::Sampler(
                        self.samplers
                            .entry(*sampler)
                            .or_insert_with(|| sampler.create(gpu))
                            .clone(),
                    ),
                    Value::Buffer(buffer, offset, size) => {
                        BoundValue::Buffer(buffer.clone(), *offset, *size)
                    }
                    Value::Block(bytes) => {
                        let blocks = blocks.as_ref().expect("has a block");
                        offsets.push(blocks.offsets[at].expect("a block"));
                        let buffer = self.pages[blocks.page].buffer.clone();
                        BoundValue::Buffer(buffer, 0, padded(bytes) as u64)
                    }
                };
                (binding, value)
            });
            let made = self
                .groups
                .get(gpu, layout, values)
                .map_err(|e| error(format!("bindings of group {group}: {e}")))?;
            groups.push((made, offsets));
        }
        Ok(BoundProgram { layouts, groups })
    }

    /// Finds room for the blocks of a list, once for each recording.
    fn place(&mut self, gpu: &Gpu, bindings: &ProgramBindings, align: usize) -> Option<BlocksAt> {
        let key = std::ptr::from_ref(bindings).addr();
        if let Some(at) = self.blocks.get(&key) {
            return Some(at.clone());
        }
        let mut size = 0;
        let mut offsets: Vec<Option<usize>> = Vec::with_capacity(bindings.list.len());
        for listed in &bindings.list {
            offsets.push(if let Value::Block(bytes) = &listed.value {
                let at = size;
                size += padded(bytes).next_multiple_of(align);
                Some(at)
            } else {
                None
            });
        }
        if size == 0 {
            return None;
        }
        // The page in use, then any that the GPU is done with.
        let page = self.page;
        let current = self.pages.get_mut(page).and_then(|p| p.take(size));
        let start = current.unwrap_or_else(|| {
            let done = |p: &Page| Arc::strong_count(&p.users) == 1 && p.bytes.len() >= size;
            self.page = self.pages.iter().position(done).unwrap_or_else(|| {
                self.pages.push(Page::new(gpu, size));
                self.pages.len() - 1
            });
            let page = &mut self.pages[self.page];
            page.take(size).expect("it is empty")
        });
        let page = &mut self.pages[self.page];
        if !self.in_use.iter().any(|u| Arc::ptr_eq(u, &page.users)) {
            self.in_use.push(page.users.clone());
        }
        for (listed, offset) in bindings.list.iter().zip(&offsets) {
            if let (Value::Block(bytes), Some(offset)) = (&listed.value, offset) {
                let at = start + offset;
                page.write(at, bytes);
                page.write(at + bytes.len(), &[0; 16][..padded(bytes) - bytes.len()]);
            }
        }
        let at = BlocksAt {
            page: self.page,
            offsets: offsets
                .into_iter()
                .map(|o| o.map(|o| (start + o) as DynamicOffset))
                .collect(),
        };
        self.blocks.insert(key, at.clone());
        Some(at)
    }
}

/// The size of a uniform block with these bytes.
fn padded(bytes: &[u8]) -> usize {
    bytes.len().next_multiple_of(16).max(16)
}
