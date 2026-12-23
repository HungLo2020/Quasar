//! How a byte stream splits into packets, and what the game may do to the
//! bytes on the way.
use std::io;

/// Splits a byte stream into packets and writes packets back.
pub trait Framing: Send {
    /// Appends the framed `packet` to `out`. Fails for a packet the format
    /// can't carry (too large).
    fn encode(&mut self, packet: &[u8], out: &mut Vec<u8>) -> io::Result<()>;

    /// Looks for one whole packet at the start of `buffer` (deciphered
    /// bytes). Returns `None` when more bytes are needed, or the bytes the
    /// frame took and where its packet lies in `buffer`. An error (a bad or
    /// oversized length) closes the connection.
    fn decode(&mut self, buffer: &[u8]) -> io::Result<Option<Frame>>;
}

/// One frame found by [`Framing::decode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Bytes of the buffer the frame took, length prefix included.
    pub consumed: usize,
    /// Where the packet lies in the buffer.
    pub packet: std::ops::Range<usize>,
}

/// A transform over the whole byte stream in one direction, applied in
/// place, keeping the length (a stream cipher such as AES/CFB8). A
/// connection has one for each direction.
pub trait StreamCipher: Send {
    fn apply(&mut self, data: &mut [u8]);
}

/// A transform of each packet, inside the framing (compression with the
/// game's own header, for example a size threshold and an uncompressed
/// length).
pub trait PacketTransform: Send {
    /// A packet about to be framed and sent.
    fn encode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>>;
    /// A packet just taken out of its frame. An error closes the
    /// connection.
    fn decode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>>;
}

/// The length of the length prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthPrefix {
    /// Four bytes, little-endian (Quasar's TCP framing).
    U32Le,
    /// Four bytes, big-endian.
    U32Be,
    /// An unsigned LEB128 VarInt of at most `max_bytes` bytes (Protocol
    /// Buffers use this with 5).
    VarInt { max_bytes: u8 },
}

/// Packets prefixed by their length, up to a size cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LengthPrefixed {
    pub prefix: LengthPrefix,
    /// Largest packet accepted or sent.
    pub max_packet: usize,
}

impl LengthPrefixed {
    /// A `u32` little-endian length.
    pub fn u32_le(max_packet: usize) -> Self {
        Self {
            prefix: LengthPrefix::U32Le,
            max_packet,
        }
    }

    /// A VarInt length of at most `max_bytes` bytes.
    pub fn varint(max_bytes: u8, max_packet: usize) -> Self {
        Self {
            prefix: LengthPrefix::VarInt {
                max_bytes: max_bytes.clamp(1, 5),
            },
            max_packet,
        }
    }
}

/// Appends `value` as an unsigned LEB128 VarInt.
pub fn write_varint(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Reads an unsigned LEB128 VarInt of at most `max_bytes` bytes: the value
/// and its length, `Ok(None)` when `bytes` ends first, or an error when it
/// is longer than `max_bytes`.
///
/// More than 5 bytes are too many for a `u32`, whatever `max_bytes` says.
pub fn read_varint(bytes: &[u8], max_bytes: u8) -> io::Result<Option<(u32, usize)>> {
    let max_bytes = max_bytes.min(5);
    let mut value = 0u32;
    for (i, byte) in bytes.iter().enumerate() {
        if i >= usize::from(max_bytes) {
            break;
        }
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok(Some((value, i + 1)));
        }
    }
    if bytes.len() < usize::from(max_bytes) {
        return Ok(None);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "length prefix too long",
    ))
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "packet too large")
}

impl Framing for LengthPrefixed {
    fn encode(&mut self, packet: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        if packet.len() > self.max_packet {
            return Err(too_large());
        }
        let len = u32::try_from(packet.len()).map_err(|_| too_large())?;
        match self.prefix {
            LengthPrefix::U32Le => out.extend_from_slice(&len.to_le_bytes()),
            LengthPrefix::U32Be => out.extend_from_slice(&len.to_be_bytes()),
            LengthPrefix::VarInt { max_bytes } => {
                let start = out.len();
                write_varint(out, len);
                if out.len() - start > usize::from(max_bytes) {
                    out.truncate(start);
                    return Err(too_large());
                }
            }
        }
        out.extend_from_slice(packet);
        Ok(())
    }

    fn decode(&mut self, buffer: &[u8]) -> io::Result<Option<Frame>> {
        let (len, prefix) = match self.prefix {
            LengthPrefix::U32Le | LengthPrefix::U32Be => {
                let Some(head) = buffer.get(..4) else {
                    return Ok(None);
                };
                let head: [u8; 4] = head.try_into().expect("4 bytes");
                let len = if self.prefix == LengthPrefix::U32Le {
                    u32::from_le_bytes(head)
                } else {
                    u32::from_be_bytes(head)
                };
                (len as usize, 4)
            }
            LengthPrefix::VarInt { max_bytes } => match read_varint(buffer, max_bytes)? {
                Some((len, prefix)) => (len as usize, prefix),
                None => return Ok(None),
            },
        };
        if len > self.max_packet {
            return Err(too_large());
        }
        if buffer.len() < prefix + len {
            return Ok(None);
        }
        Ok(Some(Frame {
            consumed: prefix + len,
            packet: prefix..prefix + len,
        }))
    }
}
