//! A chunk-column codec for `quasar-world` persistence.
//!
//! A column is the sections of one cell, bottom to top. The format is the
//! crate's own (games with an existing save format write their own codec):
//! a magic, a section count, then per section its `y` and the
//! `quasar_voxel::codec` chunk bytes.

use quasar_voxel::codec::{decode_chunk, encode_chunk};
use quasar_voxel::{Chunk, ChunkLayout, Schema};
use quasar_world::CellCodec;
use std::marker::PhantomData;
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"QVC1";

/// The sections of one column, by section `y`.
pub type Column<L> = Vec<(i32, Chunk<L>)>;

/// Encodes columns of chunks with a fixed schema.
pub struct ColumnCodec<L> {
    schema: Arc<Schema>,
    /// Whether derived channels (light) are saved or rebuilt on load.
    pub include_derived: bool,
    _layout: PhantomData<fn() -> L>,
}

impl<L> ColumnCodec<L> {
    pub fn new(schema: Arc<Schema>, include_derived: bool) -> Self {
        Self {
            schema,
            include_derived,
            _layout: PhantomData,
        }
    }
}

impl<L: ChunkLayout> CellCodec for ColumnCodec<L> {
    type Data = Column<L>;

    fn encode(&self, column: &Column<L>) -> Vec<u8> {
        let mut sections: Vec<&(i32, Chunk<L>)> = column.iter().collect();
        sections.sort_by_key(|(y, _)| *y);
        let mut out = Vec::from(&MAGIC[..]);
        out.extend((sections.len() as u32).to_le_bytes());
        for (y, chunk) in sections {
            let bytes = encode_chunk(&self.schema, chunk, self.include_derived);
            out.extend(y.to_le_bytes());
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
        }
        out
    }

    fn decode(&self, bytes: &[u8]) -> Result<Column<L>, String> {
        let mut rest = bytes
            .strip_prefix(&MAGIC[..])
            .ok_or_else(|| "not a column".to_owned())?;
        let mut take = |n: usize| -> Result<&[u8], String> {
            if rest.len() < n {
                return Err("truncated column".to_owned());
            }
            let (head, tail) = rest.split_at(n);
            rest = tail;
            Ok(head)
        };
        let u32_at = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("4 bytes"));
        let count = u32_at(take(4)?);
        let mut column = Vec::new();
        for _ in 0..count {
            let y = u32_at(take(4)?) as i32;
            let len = u32_at(take(4)?) as usize;
            let chunk = decode_chunk::<L>(&self.schema, take(len)?).map_err(|e| e.to_string())?;
            column.push((y, chunk));
        }
        if !rest.is_empty() {
            return Err("trailing bytes after column".to_owned());
        }
        Ok(column)
    }
}
