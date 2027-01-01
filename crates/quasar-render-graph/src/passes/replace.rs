//! Changing the passes while they run.
use super::*;
use std::{
    fmt::{self, Write},
    hash::{DefaultHasher, Hash, Hasher},
};

/// What a pass was compiled from. Passes with equal ones are the same but for
/// their step and where their textures are.
#[derive(PartialEq)]
pub(super) struct Origin {
    /// A number for the code of the vertex program and of the other one.
    vertex: Option<u64>,
    program: Option<u64>,
    compute: bool,
    vertices: u32,
    clip_y: ClipY,
    within: Vec<PassFormats>,
    bindings: Vec<PassBinding>,
    outputs: Vec<PassOutput>,
    depth: Option<PassDepth>,
    /// What is behind each name in the bindings and outputs.
    named: Vec<Named>,
}

#[derive(PartialEq)]
enum Named {
    Nothing,
    Texture {
        format: TextureFormat,
        target: bool,
        ping_pong: bool,
        volume: bool,
    },
    /// Its size, if the passes own it.
    Buffer(Option<u32>),
}

fn number(shader: &PassShader) -> u64 {
    let mut hasher = DefaultHasher::new();
    match &shader.code {
        ShaderCode::SpirV(words) => (0, words).hash(&mut hasher),
        ShaderCode::Wgsl(source) => (1, source).hash(&mut hasher),
        // Can't be compared, but shows everything that is in it.
        ShaderCode::Module(module) => show(&mut hasher, module),
    }
    shader.entry.hash(&mut hasher);
    show(&mut hasher, &shader.checks());
    hasher.finish()
}

fn show(hasher: &mut DefaultHasher, value: &dyn fmt::Debug) {
    struct Into<'a>(&'a mut DefaultHasher);
    impl Write for Into<'_> {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.0.write(text.as_bytes());
            Ok(())
        }
    }
    let _ = write!(Into(hasher), "{value:?}");
}

impl GamePasses {
    /// Changes the externals, buffers and passes, and keeps what the game can
    /// see of them:
    ///
    /// * Targets that are described as before keep their textures, with what
    ///   is in them, and their sides. One that becomes a storage texture
    ///   starts empty.
    /// * Buffers with the name and size of before keep their bytes.
    /// * Passes that are described as before aren't compiled again. Each does
    ///   from now on what its new [`GamePass::step`](field@GamePass::step)
    ///   says.
    ///
    /// With an error, everything stays as it was. The passes can be empty at
    /// first, for a game that needs the targets before it knows all formats.
    ///
    /// New programs are compiled here. To not wait for them, make the passes
    /// on another thread and [`replace`](Self::replace) these.
    pub fn set_passes(
        &mut self,
        gpu: &Gpu,
        desc: GamePassesDesc,
        cache: Option<&PipelineCache>,
    ) -> GraphicsResult<()> {
        let next = Self::build(gpu, desc, cache, Some(self))?;
        self.replace(next);
        Ok(())
    }

    /// Continues with `next`, which keeps the targets and buffers of these
    /// passes as [`set_passes`](Self::set_passes) does. It may come from
    /// another thread. This compiles nothing.
    pub fn replace(&mut self, mut next: Self) {
        for target in &mut next.targets {
            let same = |old: &&mut Target| {
                old.desc == target.desc
                    && !old.copies.is_empty()
                    && (old.storage || !target.storage)
            };
            if let Some(old) = self.targets.iter_mut().find(same) {
                std::mem::swap(target, old);
            }
        }
        for (name, block) in &mut next.buffers {
            let (Some(PassBlock::Own(old, had)), PassBlock::Own(buffer, size)) =
                (self.buffers.get(name), block)
            else {
                continue;
            };
            if had != size || old == buffer {
                continue;
            }
            let groups = next.passes.iter_mut().flat_map(|pass| &mut pass.groups);
            for (_, bound) in groups.flat_map(|group| &mut group.bound) {
                if let Bound::Buffer(bound) = bound
                    && bound == buffer
                {
                    bound.clone_from(old);
                }
            }
            buffer.clone_from(old);
        }
        // They may hold textures and buffers that are gone.
        next.bind_groups = BindGroups::default();
        next.mips = std::mem::take(&mut self.mips);
        next.mips.clear();
        *self = next;
    }

    pub(super) fn origin(&self, pass: &GamePass) -> Origin {
        let texture = |name: &str| match self.names.get(name) {
            Ok(texture) => {
                let target = match texture {
                    TextureRef::Target(i) => Some(&self.targets[i]),
                    TextureRef::External(_) => None,
                };
                Named::Texture {
                    format: self.format(texture),
                    target: target.is_some(),
                    ping_pong: target.is_some_and(|t| t.desc.ping_pong),
                    volume: target.is_some_and(Target::is_volume),
                }
            }
            Err(_) => Named::Nothing,
        };
        let bindings = pass.bindings.iter().map(|binding| match &binding.source {
            BindingSource::Texture { name, .. } | BindingSource::Image { name, .. } => {
                texture(name)
            }
            BindingSource::Buffer(name) => match self.buffers.get(name) {
                Some(PassBlock::Own(_, size)) => Named::Buffer(Some(*size)),
                Some(PassBlock::External(_)) => Named::Buffer(None),
                None => Named::Nothing,
            },
            BindingSource::Sampler(_) => Named::Nothing,
        });
        let outputs = pass.outputs.iter().map(|output| texture(&output.name));
        let depth = pass.depth.iter().map(|depth| texture(&depth.name));
        let (program, compute) = match &pass.program {
            PassProgram::Fragment(shader) => (Some(number(shader)), false),
            PassProgram::Compute(shader) => (Some(number(shader)), true),
            PassProgram::Nothing => (None, false),
        };
        Origin {
            vertex: pass.vertex.as_ref().map(number),
            program,
            compute,
            vertices: pass.vertices,
            clip_y: pass.clip_y,
            within: pass.within.clone(),
            named: bindings.chain(outputs).chain(depth).collect(),
            bindings: pass.bindings.clone(),
            outputs: pass.outputs.clone(),
            depth: pass.depth.clone(),
        }
    }

    /// The pass of `old` with this name, if it was made from the same.
    pub(super) fn reuse(&self, old: &Self, desc: &GamePass, origin: &Origin) -> Option<Pass> {
        let same = |pass: &&Pass| pass.name == desc.name && *pass.origin == *origin;
        let mut pass = old.passes.iter().find(same)?.clone();
        // The same names, perhaps at other places.
        let place = |texture: &mut TextureRef| {
            let name = match *texture {
                TextureRef::Target(i) => &old.targets[i].desc.name,
                TextureRef::External(i) => &old.externals[i].name,
            };
            *texture = self.names.get(name).ok()?;
            Some(())
        };
        let reads = pass.reads.iter_mut().map(|read| &mut read.0);
        let images = pass.images.iter_mut().map(|image| &mut image.texture);
        let outputs = pass.outputs.iter_mut().map(|output| &mut output.0);
        for texture in reads.chain(images).chain(outputs).chain(&mut pass.depth) {
            place(texture)?;
        }
        for block in &mut pass.blocks {
            let name = &old.buffer_externals[block.external];
            block.external = self.buffer_externals.iter().position(|n| n == name)?;
        }
        pass.step = desc.step.clone();
        Some(pass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGBA8: TextureFormat = TextureFormat::Rgba8Unorm;

    fn draw(name: &str, color: &str, output: &str) -> GamePass {
        let source = format!("@fragment fn fs() -> @location(0) vec4<f32> {{ return {color}; }}");
        GamePass::new(name, PassShader::wgsl(source, "fs")).output(output)
    }

    #[test]
    #[ignore = "requires a Vulkan-capable graphics device"]
    fn only_what_changed_is_compiled_again() {
        let gpu = Gpu::headless().unwrap();
        let desc = GamePassesDesc {
            targets: vec![PassTarget::new("a", RGBA8), PassTarget::new("b", RGBA8)],
            passes: vec![
                draw("one", "vec4(1.0)", "a"),
                draw("two", "vec4(0.5)", "b"),
                draw("three", "vec4(0.5)", "b"),
            ],
            ..Default::default()
        };
        let mut passes = GamePasses::new(&gpu, desc.clone()).unwrap();
        // The names of the passes that are still the same ones.
        let change = |passes: &mut GamePasses, desc: GamePassesDesc| {
            let before: Vec<_> = passes.passes.iter().map(|p| p.origin.clone()).collect();
            passes.set_passes(&gpu, desc, None).unwrap();
            let kept = passes.passes.iter();
            let kept = kept.filter(|p| before.iter().any(|b| Arc::ptr_eq(b, &p.origin)));
            kept.map(|p| p.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(change(&mut passes, desc.clone()), ["one", "two", "three"]);

        // The targets and passes are at other places, one program is new.
        let mut other = desc.clone();
        other.targets.insert(0, PassTarget::new("c", RGBA8));
        other.passes[1] = draw("two", "vec4(0.25)", "b").clear("b", Color::BLACK);
        other.passes.reverse();
        assert_eq!(change(&mut passes, other), ["three", "one"]);
        let to = |pass: &str, target: &str| {
            let pass = passes.passes.iter().find(|p| p.name == pass).unwrap();
            pass.outputs[0].0 == passes.names.get(target).unwrap()
        };
        assert!(to("one", "a") && to("two", "b") && to("three", "b"));

        // Another format needs another pipeline.
        let mut other = desc;
        other.targets[1].format = TextureFormat::Rgba16Float;
        passes.set_passes(&gpu, other, None).unwrap();
        gpu.queue.submit([passes.run(&gpu, (4, 4), &[]).unwrap()]);
    }
}
