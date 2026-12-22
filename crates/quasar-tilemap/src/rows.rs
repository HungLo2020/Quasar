//! JSON that people can read: lists of numbers stay on a line, and the
//! cells of a chunk are written a row to a line.
use serde_json::ser::Formatter;
use std::io::{Result, Write};

#[derive(Default)]
pub(crate) struct Rows {
    depth: usize,
    /// The key and the number that came last, to know a chunk's `width`.
    key: Vec<u8>,
    in_key: bool,
    width: usize,
    /// The lists that are open.
    lists: Vec<List>,
    /// Whether the object that ends had fields.
    filled: bool,
}

struct List {
    /// How many values it has so far.
    count: usize,
    /// How many numbers go on a line; 0 for as many as there are.
    row: usize,
    /// It has lines of its own, for objects or rows.
    lines: bool,
    /// A value starts; what is before it depends on what it is.
    due: bool,
}

impl Rows {
    fn line<W: ?Sized + Write>(&self, to: &mut W) -> Result<()> {
        to.write_all(b"\n")?;
        for _ in 0..self.depth {
            to.write_all(b"  ")?;
        }
        Ok(())
    }

    /// Before a value of a list: `plain` for one that goes on the same line.
    fn value<W: ?Sized + Write>(&mut self, to: &mut W, plain: bool) -> Result<()> {
        let Some(list) = self.lists.last_mut().filter(|l| l.due) else {
            return Ok(());
        };
        list.due = false;
        let first = list.count == 0;
        let row = plain && list.row > 0 && list.count.is_multiple_of(list.row);
        list.count += 1;
        list.lines |= row || !plain;
        if !first {
            to.write_all(b",")?;
        }
        if row || !plain {
            self.line(to)
        } else if first {
            Ok(())
        } else {
            to.write_all(b" ")
        }
    }
}

macro_rules! plain {
    ($($name:ident: $type:ty),*) => {$(
        fn $name<W: ?Sized + Write>(&mut self, to: &mut W, value: $type) -> Result<()> {
            self.value(to, true)?;
            write!(to, "{value}")
        }
    )*};
}

impl Formatter for Rows {
    plain!(write_i32: i32, write_i64: i64, write_u8: u8, write_u64: u64);

    fn write_u32<W: ?Sized + Write>(&mut self, to: &mut W, value: u32) -> Result<()> {
        if self.key == b"width" && !self.lists.last().is_some_and(|l| l.due) {
            self.width = value as usize;
        }
        self.value(to, true)?;
        write!(to, "{value}")
    }

    fn write_bool<W: ?Sized + Write>(&mut self, to: &mut W, value: bool) -> Result<()> {
        self.value(to, true)?;
        write!(to, "{value}")
    }

    fn write_null<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        self.value(to, true)?;
        to.write_all(b"null")
    }

    fn write_f32<W: ?Sized + Write>(&mut self, to: &mut W, value: f32) -> Result<()> {
        self.value(to, true)?;
        serde_json::ser::CompactFormatter.write_f32(to, value)
    }

    fn write_f64<W: ?Sized + Write>(&mut self, to: &mut W, value: f64) -> Result<()> {
        self.value(to, true)?;
        serde_json::ser::CompactFormatter.write_f64(to, value)
    }

    fn begin_string<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        self.value(to, true)?;
        to.write_all(b"\"")
    }

    fn write_string_fragment<W: ?Sized + Write>(&mut self, to: &mut W, text: &str) -> Result<()> {
        if self.in_key {
            self.key.extend_from_slice(text.as_bytes());
        }
        to.write_all(text.as_bytes())
    }

    fn begin_array<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        self.value(to, false)?;
        self.depth += 1;
        let row = if self.key == b"cells" { self.width } else { 0 };
        self.lists.push(List {
            count: 0,
            row,
            lines: false,
            due: false,
        });
        to.write_all(b"[")
    }

    fn end_array<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        self.depth -= 1;
        if self.lists.pop().is_some_and(|l| l.lines) {
            self.line(to)?;
        }
        to.write_all(b"]")
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, _: &mut W, _: bool) -> Result<()> {
        if let Some(list) = self.lists.last_mut() {
            list.due = true;
        }
        Ok(())
    }

    fn begin_object<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        self.value(to, false)?;
        self.depth += 1;
        self.filled = false;
        to.write_all(b"{")
    }

    fn end_object<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        self.depth -= 1;
        if self.filled {
            self.line(to)?;
        }
        to.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + Write>(&mut self, to: &mut W, first: bool) -> Result<()> {
        if !first {
            to.write_all(b",")?;
        }
        self.key.clear();
        self.in_key = true;
        self.line(to)
    }

    fn end_object_key<W: ?Sized + Write>(&mut self, _: &mut W) -> Result<()> {
        self.in_key = false;
        Ok(())
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, to: &mut W) -> Result<()> {
        to.write_all(b": ")
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, _: &mut W) -> Result<()> {
        self.filled = true;
        Ok(())
    }
}
