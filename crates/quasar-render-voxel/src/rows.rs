//! Rows of 32 bytes that shaders read from one buffer. Only those that changed
//! are sent again.
use quasar_frame::StagingBatch;
use std::ops::Range;
use vulkanic_gal::Buffer;

pub(crate) type Row = [u32; 8];

const BYTES: u64 = size_of::<Row>() as u64;
/// Fewer unchanged rows than this between two changed ones go along with them.
const GAP: usize = 16;

#[derive(Default)]
pub(crate) struct Rows {
    rows: Vec<Row>,
    /// Those that the GPU has to get, some more than once.
    changed: Vec<u32>,
    all_changed: bool,
}

impl Rows {
    pub fn get(&self, row: u32) -> &Row {
        &self.rows[row as usize]
    }

    pub fn all(&self) -> &[Row] {
        &self.rows
    }

    pub fn change(&mut self, row: u32) -> &mut Row {
        if !self.all_changed {
            self.changed.push(row);
            // Nobody has asked for them in a long time.
            if self.changed.len() > self.rows.len().max(1024) * 2 {
                self.all_changed();
            }
        }
        &mut self.rows[row as usize]
    }

    /// Adds `count` empty rows, and returns the first.
    pub fn extend(&mut self, count: usize) -> u32 {
        let first = self.rows.len();
        self.rows.resize(first + count, Row::default());
        first as u32
    }

    pub fn bytes(&self) -> u64 {
        self.rows.len() as u64 * BYTES
    }

    /// Everything is sent again: the buffer is new, or an upload was lost.
    pub fn all_changed(&mut self) {
        self.all_changed = true;
        self.changed.clear();
    }

    /// The rows to send, together with those between near ones.
    fn take_changed(&mut self) -> Vec<Range<usize>> {
        if std::mem::take(&mut self.all_changed) {
            return Vec::from_iter((!self.rows.is_empty()).then_some(0..self.rows.len()));
        }
        self.changed.sort_unstable();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for row in self.changed.drain(..) {
            let row = row as usize;
            match ranges.last_mut() {
                Some(last) if row < last.end + GAP => last.end = last.end.max(row + 1),
                _ => ranges.push(row..row + 1),
            }
        }
        ranges
    }

    pub fn upload(&mut self, uploads: &mut StagingBatch, buffer: &Buffer) {
        for range in self.take_changed() {
            let at = range.start as u64 * BYTES;
            let words = self.rows[range].iter().flatten();
            let bytes: Vec<u8> = words.flat_map(|v| v.to_ne_bytes()).collect();
            uploads.write(buffer, at, &bytes);
        }
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, reason = "ranges, one or more")]
mod tests {
    use super::*;

    #[test]
    fn only_changed_rows_are_sent() {
        let mut all = Rows::default();
        assert!(all.take_changed().is_empty());
        assert_eq!(all.extend(100), 0);
        (0..100).for_each(|row| *all.change(row) = [row; 8]);
        assert_eq!(all.take_changed(), [0..100]);
        assert!(all.take_changed().is_empty());
        for row in [70, 10, 14, 10, 99] {
            all.change(row)[5] = 1;
        }
        assert_eq!(all.take_changed(), [10..15, 70..71, 99..100]);
        all.change(3);
        all.all_changed();
        assert_eq!(all.take_changed(), [0..100]);
        assert!(all.take_changed().is_empty());
        // What nobody sends doesn't pile up.
        (0..10_000).for_each(|_| _ = all.change(3));
        assert!(all.changed.len() < 3000);
        assert_eq!(all.take_changed(), [0..100]);
    }
}
