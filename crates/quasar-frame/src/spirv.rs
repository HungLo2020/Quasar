//! SPIR-V from GLSL compilers, made to fit WebGPU-style bindings.
use crate::{GraphicsResult, error};
use std::collections::{HashMap, HashSet};
#[cfg(feature = "spirv")]
use vulkanic_gal::naga as ir;

const MAGIC: u32 = 0x0723_0203;
const HEADER: usize = 5;
const VERSION_1_4: u32 = 0x0001_0400;
const UNIFORM_CONSTANT: u32 = 0;
const BINDING: u32 = 33;
const DESCRIPTOR_SET: u32 = 34;

mod op {
    pub const ENTRY_POINT: u32 = 15;
    pub const TYPE_VOID: u32 = 19;
    pub const TYPE_SAMPLER: u32 = 26;
    pub const TYPE_SAMPLED_IMAGE: u32 = 27;
    pub const TYPE_ARRAY: u32 = 28;
    pub const TYPE_RUNTIME_ARRAY: u32 = 29;
    pub const TYPE_POINTER: u32 = 32;
    pub const TYPE_FUNCTION: u32 = 33;
    pub const TYPE_FORWARD_POINTER: u32 = 39;
    pub const FUNCTION: u32 = 54;
    pub const FUNCTION_PARAMETER: u32 = 55;
    pub const FUNCTION_CALL: u32 = 57;
    pub const VARIABLE: u32 = 59;
    pub const LOAD: u32 = 61;
    pub const DECORATE: u32 = 71;
    pub const SAMPLED_IMAGE: u32 = 86;
}

/// The instructions of a module: `(opcode, operands)`.
fn instructions(words: &[u32]) -> GraphicsResult<Vec<(u32, &[u32])>> {
    if words.len() < HEADER || words[0] != MAGIC {
        return Err(error("not a SPIR-V module"));
    }
    let mut out = Vec::new();
    let mut at = HEADER;
    while at < words.len() {
        let count = (words[at] >> 16) as usize;
        if count == 0 || at + count > words.len() {
            return Err(error("SPIR-V: an instruction runs past the end"));
        }
        out.push((words[at] & 0xffff, &words[at + 1..at + count]));
        at += count;
    }
    // The operands that the rewrite reads.
    for (code, args) in &out {
        let least = match *code {
            op::TYPE_SAMPLER => 1,
            op::TYPE_SAMPLED_IMAGE | op::TYPE_RUNTIME_ARRAY | op::TYPE_FUNCTION => 2,
            op::FUNCTION_PARAMETER | op::DECORATE => 2,
            op::TYPE_ARRAY | op::TYPE_POINTER | op::VARIABLE | op::LOAD => 3,
            op::ENTRY_POINT | op::FUNCTION_CALL => 3,
            _ => 0,
        };
        if args.len() < least {
            return Err(error("SPIR-V: an instruction is too short"));
        }
    }
    Ok(out)
}

struct Writer {
    words: Vec<u32>,
    bound: u32,
}

impl Writer {
    fn id(&mut self) -> u32 {
        self.bound += 1;
        self.bound - 1
    }
    fn put(&mut self, code: u32, args: &[u32]) {
        self.words.push(((args.len() as u32 + 1) << 16) | code);
        self.words.extend_from_slice(args);
    }
}

/// Splits the combined image samplers of a SPIR-V module (GLSL's
/// `sampler2D` and its relatives) into a texture and a sampler, which is what
/// WebGPU-style bindings need. The texture keeps the `(group, binding)` of
/// the combined one; `sampler` is asked, with that pair, where its sampler
/// goes. Combined samplers given the same place share one sampler.
///
/// Textures and samplers that are separate already stay as they are, and a
/// module without combined ones comes back unchanged. Arrays of combined
/// samplers are an error.
///
/// ```
/// # fn load() -> Vec<u32> { vec![0x0723_0203, 0x0001_0000, 0, 1, 0] }
/// let words: Vec<u32> = load();
/// // The sampler of the texture at binding n is at binding n + 100.
/// let split = quasar_frame::split_combined_samplers(&words, |group, binding| {
///     (group, binding + 100)
/// })?;
/// # Ok::<(), quasar_frame::GraphicsError>(())
/// ```
pub fn split_combined_samplers(
    words: &[u32],
    mut sampler: impl FnMut(u32, u32) -> (u32, u32),
) -> GraphicsResult<Vec<u32>> {
    let code = instructions(words)?;
    // Type of a combined sampler -> its image type.
    let mut combined = HashMap::new();
    for (code, args) in &code {
        match *code {
            op::TYPE_SAMPLED_IMAGE => {
                combined.insert(args[0], args[1]);
            }
            op::TYPE_ARRAY | op::TYPE_RUNTIME_ARRAY if combined.contains_key(&args[1]) => {
                return Err(error("SPIR-V: arrays of combined samplers can't be split"));
            }
            _ => {}
        }
    }
    let pointers: HashSet<u32> = code
        .iter()
        .filter(|(code, a)| {
            *code == op::TYPE_POINTER && a[1] == UNIFORM_CONSTANT && combined.contains_key(&a[2])
        })
        .map(|(_, a)| a[0])
        .collect();
    let variables: Vec<u32> = code
        .iter()
        .filter(|(code, a)| *code == op::VARIABLE && pointers.contains(&a[0]))
        .map(|(_, a)| a[1])
        .collect();
    if variables.is_empty() {
        return Ok(words.to_vec());
    }

    let mut out = Writer {
        words: words[..HEADER].to_vec(),
        bound: words[3],
    };
    let sampler_type = code
        .iter()
        .find(|(code, _)| *code == op::TYPE_SAMPLER)
        .map(|(_, a)| a[0]);
    let sampler_type = sampler_type.unwrap_or_else(|| out.id());
    let sampler_pointer = out.id();

    // One sampler variable for each place `sampler` names.
    let decoration = |id: u32, kind: u32| {
        code.iter()
            .find(|(code, a)| *code == op::DECORATE && a[0] == id && a[1] == kind && a.len() > 2)
            .map_or(0, |(_, a)| a[2])
    };
    let mut places: Vec<((u32, u32), u32)> = Vec::new();
    // Combined variable or parameter -> what to use for its sampler.
    let mut samplers = HashMap::new();
    for variable in variables {
        let place = sampler(
            decoration(variable, DESCRIPTOR_SET),
            decoration(variable, BINDING),
        );
        let id = match places.iter().find(|(p, _)| *p == place) {
            Some((_, id)) => *id,
            None => {
                let id = out.id();
                places.push((place, id));
                id
            }
        };
        samplers.insert(variable, id);
    }
    for (code, args) in &code {
        if *code == op::FUNCTION_PARAMETER && pointers.contains(&args[0]) {
            let id = out.id();
            samplers.insert(args[1], id);
        }
    }

    let mut types_started = false;
    let mut functions_started = false;
    for (code, args) in &code {
        let is_type = (op::TYPE_VOID..=op::TYPE_FORWARD_POINTER).contains(code);
        if is_type && !types_started {
            types_started = true;
            // Decorations go before the types, and a sampler type needs
            // nothing before it.
            for ((group, binding), id) in &places {
                out.put(op::DECORATE, &[*id, DESCRIPTOR_SET, *group]);
                out.put(op::DECORATE, &[*id, BINDING, *binding]);
            }
            out.put(op::TYPE_SAMPLER, &[sampler_type]);
            out.put(
                op::TYPE_POINTER,
                &[sampler_pointer, UNIFORM_CONSTANT, sampler_type],
            );
        }
        if *code == op::FUNCTION && !functions_started {
            functions_started = true;
            for (_, id) in &places {
                out.put(op::VARIABLE, &[sampler_pointer, *id, UNIFORM_CONSTANT]);
            }
        }
        match *code {
            op::TYPE_SAMPLER => {}
            op::TYPE_POINTER if pointers.contains(&args[0]) => {
                out.put(*code, &[args[0], UNIFORM_CONSTANT, combined[&args[2]]]);
            }
            // From SPIR-V 1.4 an entry point lists every global it uses.
            op::ENTRY_POINT if words[1] >= VERSION_1_4 => {
                let mut args = args.to_vec();
                args.extend(places.iter().map(|(_, id)| *id));
                out.put(*code, &args);
            }
            op::TYPE_FUNCTION => {
                let mut with = args[..2].to_vec();
                for ty in &args[2..] {
                    with.push(*ty);
                    if pointers.contains(ty) {
                        with.push(sampler_pointer);
                    }
                }
                out.put(*code, &with);
            }
            op::FUNCTION_PARAMETER if combined.contains_key(&args[0]) => {
                return Err(error(
                    "SPIR-V: combined samplers passed by value can't be split",
                ));
            }
            op::FUNCTION_PARAMETER if pointers.contains(&args[0]) => {
                out.put(*code, args);
                out.put(*code, &[sampler_pointer, samplers[&args[1]]]);
            }
            op::FUNCTION_CALL => {
                let mut with = args[..3].to_vec();
                for arg in &args[3..] {
                    with.push(*arg);
                    with.extend(samplers.get(arg));
                }
                out.put(*code, &with);
            }
            op::LOAD if combined.contains_key(&args[0]) => {
                let Some(source) = samplers.get(&args[2]).copied() else {
                    return Err(error(
                        "SPIR-V: a combined sampler is read in a way that can't be split",
                    ));
                };
                let (image, sampler) = (out.id(), out.id());
                out.put(op::LOAD, &[combined[&args[0]], image, args[2]]);
                out.put(op::LOAD, &[sampler_type, sampler, source]);
                out.put(op::SAMPLED_IMAGE, &[args[0], args[1], image, sampler]);
            }
            _ => out.put(*code, args),
        }
    }
    out.words[3] = out.bound;
    Ok(out.words)
}

/// Parses a SPIR-V module (feature `spirv`).
#[cfg(feature = "spirv")]
pub fn parse_spirv(words: &[u32]) -> GraphicsResult<ir::Module> {
    use ir::front::spv;
    let options = spv::Options {
        adjust_coordinate_space: false,
        strict_capabilities: false,
        block_ctx_dump_prefix: None,
    };
    spv::Frontend::new(words.iter().copied(), &options)
        .parse()
        .map_err(|e| error(format!("SPIR-V: {}", crate::error_chain(&e))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(code: &[(u32, &[u32])], version: u32) -> Vec<u32> {
        let mut w = Writer {
            words: vec![MAGIC, version, 0, 100, 0],
            bound: 100,
        };
        for (code, args) in code {
            w.put(*code, args);
        }
        w.words
    }

    /// Two combined samplers (30 and 31) read in one function. Ids: 1 image,
    /// 2 combined, 3 its pointer.
    fn two(version: u32) -> Vec<u32> {
        module(
            &[
                (op::ENTRY_POINT, &[4, 40, 0x6e69_616d, 0, 30]),
                (op::DECORATE, &[30, DESCRIPTOR_SET, 1]),
                (op::DECORATE, &[30, BINDING, 4]),
                (op::DECORATE, &[31, DESCRIPTOR_SET, 1]),
                (op::DECORATE, &[31, BINDING, 5]),
                (25, &[1, 9, 1, 0, 0, 0, 1, 0]),
                (op::TYPE_SAMPLED_IMAGE, &[2, 1]),
                (op::TYPE_POINTER, &[3, UNIFORM_CONSTANT, 2]),
                (op::VARIABLE, &[3, 30, UNIFORM_CONSTANT]),
                (op::VARIABLE, &[3, 31, UNIFORM_CONSTANT]),
                (op::FUNCTION, &[8, 40, 0, 7]),
                (op::LOAD, &[2, 50, 30]),
                (op::LOAD, &[2, 51, 31]),
            ],
            version,
        )
    }

    fn count(words: &[u32], code: u32) -> usize {
        instructions(words)
            .unwrap()
            .iter()
            .filter(|(c, _)| *c == code)
            .count()
    }

    #[test]
    fn combined_samplers_become_a_texture_and_a_sampler() {
        let words = two(0x0001_0000);
        let mut asked = Vec::new();
        let split = split_combined_samplers(&words, |group, binding| {
            asked.push((group, binding));
            (group, binding + 10)
        })
        .unwrap();
        assert_eq!(asked, [(1, 4), (1, 5)]);
        assert_eq!(count(&split, op::VARIABLE), 4);
        assert_eq!(count(&split, op::SAMPLED_IMAGE), 2);
        assert_eq!(count(&split, op::LOAD), 4);
        assert!(split[3] > words[3], "new ids are within the bound");
        let bindings: Vec<u32> = instructions(&split)
            .unwrap()
            .iter()
            .filter(|(c, a)| *c == op::DECORATE && a[1] == BINDING)
            .map(|(_, a)| a[2])
            .collect();
        assert_eq!(bindings, [4, 5, 14, 15]);
        // Splitting twice changes nothing more.
        let again = split_combined_samplers(&split, |_, _| unreachable!()).unwrap();
        assert_eq!(again, split);
    }

    #[test]
    fn samplers_at_one_place_are_shared_and_listed_from_1_4() {
        for (version, listed) in [(0x0001_0300, 5), (VERSION_1_4, 6)] {
            let split = split_combined_samplers(&two(version), |_, _| (0, 9)).unwrap();
            assert_eq!(count(&split, op::VARIABLE), 3);
            assert_eq!(instructions(&split).unwrap()[0].1.len(), listed);
        }
    }

    #[test]
    fn what_cannot_be_split_is_an_error() {
        let split = |words: &[u32]| split_combined_samplers(words, |g, b| (g, b));
        assert!(split(&[]).is_err());
        assert!(split(&[1, 2, 3, 4, 5]).is_err());
        let mut cut = two(0x0001_0000);
        cut.pop();
        assert!(split(&cut).is_err());
        let array = module(
            &[
                (op::TYPE_SAMPLED_IMAGE, &[2, 1]),
                (op::TYPE_ARRAY, &[3, 2, 9]),
            ],
            0x0001_0000,
        );
        assert!(split(&array).unwrap_err().0.contains("arrays"));
    }
}
