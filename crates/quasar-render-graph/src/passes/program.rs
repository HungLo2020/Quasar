//! Shader stages of [`super::GamePasses`]: parsing, finding out which
//! bindings they use, and turning the clip space over.
use super::{ClipY, PassShader, ShaderCode};
use quasar_frame::{Gpu, GraphicsResult, UsedResource, error, error_chain, used_resources};
use std::borrow::Cow;
use vulkanic_gal::naga as ir;
use vulkanic_gal::*;

pub(super) struct Stage {
    pub module: ShaderModule,
    pub entry: String,
    pub used: Vec<UsedResource>,
}

fn parse(
    code: &ShaderCode,
    place_sampler: &mut dyn FnMut(u32, u32) -> (u32, u32),
) -> GraphicsResult<ir::Module> {
    match code {
        ShaderCode::Wgsl(source) => {
            ir::front::wgsl::parse_str(source).map_err(|e| error(e.emit_to_string(source)))
        }
        ShaderCode::Module(module) => Ok((**module).clone()),
        #[cfg(feature = "spirv")]
        ShaderCode::SpirV(words) => {
            let words = quasar_frame::split_combined_samplers(words, place_sampler)?;
            let mut module = quasar_frame::parse_spirv(&words)?;
            // GLSL has `writeonly` buffers, WGSL only `read_write` ones.
            for (_, variable) in module.global_variables.iter_mut() {
                if let ir::AddressSpace::Storage { access } = &mut variable.space
                    && access.contains(ir::StorageAccess::STORE)
                {
                    access.insert(ir::StorageAccess::LOAD);
                }
            }
            Ok(module)
        }
        #[cfg(not(feature = "spirv"))]
        ShaderCode::SpirV(_) => {
            let _ = place_sampler;
            Err(error(
                "SPIR-V programs need quasar-render-graph's `spirv` feature",
            ))
        }
    }
}

/// Parses and checks one stage. `place_sampler` says where the sampler of a
/// combined image sampler goes.
pub(super) fn stage(
    gpu: &Gpu,
    label: &str,
    shader: &PassShader,
    kind: ir::ShaderStage,
    clip_y: ClipY,
    place_sampler: &mut dyn FnMut(u32, u32) -> (u32, u32),
) -> GraphicsResult<Stage> {
    let mut module = parse(&shader.code, place_sampler)?;
    let index = module
        .entry_points
        .iter()
        .position(|e| e.stage == kind && e.name == shader.entry)
        .ok_or_else(|| {
            let has: Vec<_> = module
                .entry_points
                .iter()
                .map(|e| format!("{:?} `{}`", e.stage, e.name))
                .collect();
            error(format!(
                "no {kind:?} entry point `{}` (the shader has: {})",
                shader.entry,
                has.join(", ")
            ))
        })?;
    if kind == ir::ShaderStage::Vertex && clip_y == ClipY::Down {
        flip_clip_y(&mut module, index)?;
    }
    let info = ir::valid::Validator::new(
        ir::valid::ValidationFlags::all(),
        ir::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| match &shader.code {
        ShaderCode::Wgsl(source) if clip_y == ClipY::Up => error(e.emit_to_string(source)),
        _ => error(error_chain(e.as_inner())),
    })?;
    let used = used_resources(&module, &info, [index])?;
    let module = quasar_frame::validation_scope(gpu, || {
        let descriptor = ShaderModuleDescriptor {
            label: Some(label),
            source: ShaderSource::Naga(Cow::Owned(module)),
        };
        // SAFETY: only `PassShader::with_checks` leaves checks out, whose
        // caller vouches for the program.
        #[allow(unsafe_code)]
        unsafe {
            gpu.device
                .create_shader_module_trusted(descriptor, shader.checks())
        }
    })?;
    Ok(Stage {
        module,
        entry: shader.entry.clone(),
        used,
    })
}

/// Makes a vertex entry point return `y` negated in its clip position.
fn flip_clip_y(module: &mut ir::Module, entry: usize) -> GraphicsResult<()> {
    let is_position = |binding: &Option<ir::Binding>| {
        matches!(
            binding,
            Some(ir::Binding::BuiltIn(ir::BuiltIn::Position { .. }))
        )
    };
    let missing = || error("the vertex shader writes no position");
    let function = &mut module.entry_points[entry].function;
    let result = function.result.as_ref().ok_or_else(missing)?;
    let flip = if is_position(&result.binding) {
        Flip {
            result: result.ty,
            position: result.ty,
            member: None,
        }
    } else {
        let ir::TypeInner::Struct { members, .. } = &module.types[result.ty].inner else {
            return Err(missing());
        };
        let index = members
            .iter()
            .position(|m| is_position(&m.binding))
            .ok_or_else(missing)?;
        Flip {
            result: result.ty,
            position: members[index].ty,
            member: Some((index as u32, members.len() as u32)),
        }
    };
    flip.block(&mut function.expressions, &mut function.body);
    Ok(())
}

struct Flip {
    result: ir::Handle<ir::Type>,
    position: ir::Handle<ir::Type>,
    /// Where the position is in the returned struct, and its member count.
    member: Option<(u32, u32)>,
}

impl Flip {
    fn block(&self, expressions: &mut ir::Arena<ir::Expression>, block: &mut ir::Block) {
        let mut at = 0;
        while at < block.len() {
            match &mut block[at] {
                ir::Statement::Return { value: Some(value) } => {
                    let before = expressions.len();
                    *value = self.value(expressions, *value);
                    let emit = ir::Statement::Emit(expressions.range_from(before));
                    block.splice(at..at, ir::Block::from_vec(vec![emit]));
                    at += 1;
                }
                ir::Statement::Block(inner) => self.block(expressions, inner),
                ir::Statement::If { accept, reject, .. } => {
                    self.block(expressions, accept);
                    self.block(expressions, reject);
                }
                ir::Statement::Switch { cases, .. } => {
                    for case in cases {
                        self.block(expressions, &mut case.body);
                    }
                }
                ir::Statement::Loop {
                    body, continuing, ..
                } => {
                    self.block(expressions, body);
                    self.block(expressions, continuing);
                }
                _ => {}
            }
            at += 1;
        }
    }

    fn value(
        &self,
        expressions: &mut ir::Arena<ir::Expression>,
        value: ir::Handle<ir::Expression>,
    ) -> ir::Handle<ir::Expression> {
        let mut add = |e| expressions.append(e, ir::Span::default());
        let part = |base, index| ir::Expression::AccessIndex { base, index };
        let position = match self.member {
            Some((index, _)) => add(part(value, index)),
            None => value,
        };
        let mut components: Vec<_> = (0..4).map(|i| add(part(position, i))).collect();
        components[1] = add(ir::Expression::Unary {
            op: ir::UnaryOperator::Negate,
            expr: components[1],
        });
        let flipped = add(ir::Expression::Compose {
            ty: self.position,
            components,
        });
        let Some((index, count)) = self.member else {
            return flipped;
        };
        let components = (0..count)
            .map(|i| {
                if i == index {
                    flipped
                } else {
                    add(part(value, i))
                }
            })
            .collect();
        add(ir::Expression::Compose {
            ty: self.result,
            components,
        })
    }
}
