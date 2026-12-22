//! How text is stored in a file. Documents use `\n` inside; the encoding,
//! byte-order mark and line endings a file had are written back.
use ropey::Rope;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
    Cr,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// `LF`, `CRLF` or `CR`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
            Self::Cr => "CR",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextFormat {
    /// A name [`encoding_name`] gives, such as `UTF-8` or `windows-1252`.
    pub encoding: String,
    /// The file starts with a byte-order mark.
    pub bom: bool,
    pub line_ending: LineEnding,
    /// The file used several kinds of line ending when it was read; saving
    /// uses the most common one.
    #[serde(default)]
    pub mixed_line_endings: bool,
}

impl Default for TextFormat {
    fn default() -> Self {
        Self {
            encoding: "UTF-8".into(),
            bom: false,
            line_ending: LineEnding::Lf,
            mixed_line_endings: false,
        }
    }
}

/// Why a file's bytes could not become text, or text the file's bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// The file holds NUL bytes, as programs and pictures do.
    Binary,
    /// The bytes are not valid in this encoding.
    Invalid(String),
    UnknownEncoding(String),
    /// The encoding has no way to store this character.
    CannotStore {
        encoding: String,
        character: char,
    },
    TooLarge,
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Binary => f.write_str("this looks like a binary file, not text"),
            Self::Invalid(encoding) => write!(f, "the file is not valid {encoding}"),
            Self::UnknownEncoding(name) => write!(f, "unknown encoding: {name}"),
            Self::CannotStore {
                encoding,
                character,
            } => write!(
                f,
                "{encoding} cannot store '{character}' (U+{:04X})",
                *character as u32
            ),
            Self::TooLarge => f.write_str("the file is larger than 1 GiB"),
        }
    }
}

impl std::error::Error for FormatError {}

/// A file's text and how it was stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub format: TextFormat,
    /// Something the person should know, such as a guessed encoding.
    pub notice: Option<String>,
}

fn encoder(name: &str) -> Result<&'static encoding_rs::Encoding, FormatError> {
    encoding_rs::Encoding::for_label(name.as_bytes())
        .filter(|e| *e != encoding_rs::REPLACEMENT && *e != encoding_rs::X_USER_DEFINED)
        .ok_or_else(|| FormatError::UnknownEncoding(name.into()))
}

/// The encoding a person or a settings file means by `label`: `latin1`
/// gives `ISO-8859-1`, `utf16` gives `UTF-16LE`.
pub fn encoding_name(label: &str) -> Result<String, FormatError> {
    let label = label.trim().to_ascii_lowercase().replace('_', "-");
    Ok(match label.as_str() {
        "utf-16" | "utf16" | "utf-16le" | "utf16le" => "UTF-16LE",
        "utf-16be" | "utf16be" => "UTF-16BE",
        "latin1" | "latin-1" | "iso-8859-1" => "ISO-8859-1",
        other => encoder(other)?.name(),
    }
    .into())
}

fn bom_of(encoding: &str) -> &'static [u8] {
    match encoding {
        "UTF-8" => b"\xEF\xBB\xBF",
        "UTF-16LE" => b"\xFF\xFE",
        "UTF-16BE" => b"\xFE\xFF",
        _ => b"",
    }
}

/// Reads a file's bytes: by its byte-order mark, else as UTF-8, else as
/// windows-1252; or as `encoding` when given. UTF-8 is not copied, so a
/// large file is held once. A failure gives the bytes back, to try another
/// encoding.
pub fn decode(
    mut bytes: Vec<u8>,
    encoding: Option<&str>,
) -> Result<Decoded, (FormatError, Vec<u8>)> {
    let mut notice = None;
    let mut name = match encoding.map(encoding_name) {
        Some(Ok(name)) => name,
        Some(Err(e)) => return Err((e, bytes)),
        None => ["UTF-8", "UTF-16LE", "UTF-16BE"]
            .into_iter()
            .find(|n| bytes.starts_with(bom_of(n)))
            .unwrap_or("UTF-8")
            .into(),
    };
    let mark = bom_of(&name);
    let bom = !mark.is_empty() && bytes.starts_with(mark);
    if encoding.is_none() && !bom && bytes[..bytes.len().min(64 * 1024)].contains(&0) {
        return Err((FormatError::Binary, bytes));
    }
    let skip = if bom { mark.len() } else { 0 };
    let text = if name == "UTF-8" {
        bytes.drain(..skip);
        match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) => {
                let mut bytes = e.into_bytes();
                bytes.splice(0..0, mark[..skip].iter().copied());
                if encoding.is_some() || bom {
                    return Err((FormatError::Invalid(name), bytes));
                }
                name = "windows-1252".into();
                notice = Some("Not valid UTF-8; opened as windows-1252".to_owned());
                match decode_body(&bytes, &name) {
                    Ok(text) => text,
                    Err(e) => return Err((e, bytes)),
                }
            }
        }
    } else {
        match decode_body(&bytes[skip..], &name) {
            Ok(text) => {
                drop(bytes);
                text
            }
            Err(e) => return Err((e, bytes)),
        }
    };
    let (text, line_ending, mixed_line_endings) = match normalize(&text) {
        (Cow::Borrowed(_), ending, mixed) => (text, ending, mixed),
        (Cow::Owned(new), ending, mixed) => (new, ending, mixed),
    };
    if mixed_line_endings {
        notice.get_or_insert_with(|| {
            format!("Mixed line endings; saving uses {}", line_ending.label())
        });
    }
    Ok(Decoded {
        text,
        format: TextFormat {
            encoding: name,
            bom,
            line_ending,
            mixed_line_endings,
        },
        notice,
    })
}

fn decode_body(body: &[u8], encoding: &str) -> Result<String, FormatError> {
    let invalid = || FormatError::Invalid(encoding.into());
    match encoding {
        "ISO-8859-1" => Ok(body.iter().map(|b| char::from(*b)).collect()),
        "UTF-16LE" | "UTF-16BE" => {
            let (pairs, rest) = body.as_chunks::<2>();
            if !rest.is_empty() {
                return Err(invalid());
            }
            let little = encoding == "UTF-16LE";
            char::decode_utf16(pairs.iter().map(|pair| {
                if little {
                    u16::from_le_bytes(*pair)
                } else {
                    u16::from_be_bytes(*pair)
                }
            }))
            .collect::<Result<String, _>>()
            .map_err(|_| invalid())
        }
        name => encoder(name)?
            .decode_without_bom_handling_and_without_replacement(body)
            .map(Cow::into_owned)
            .ok_or_else(invalid),
    }
}

/// `text` with every line break as `\n`, the kind most lines had, and
/// whether there were several kinds. Text from the clipboard or another
/// program should pass through this too.
pub fn normalize(text: &str) -> (Cow<'_, str>, LineEnding, bool) {
    if !text.as_bytes().contains(&b'\r') {
        return (Cow::Borrowed(text), LineEnding::Lf, false);
    }
    let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(['\r', '\n']) {
        out.push_str(&rest[..i]);
        out.push('\n');
        let len = if rest[i..].starts_with("\r\n") {
            crlf += 1;
            2
        } else {
            if rest.as_bytes()[i] == b'\r' {
                cr += 1;
            } else {
                lf += 1;
            }
            1
        };
        rest = &rest[i + len..];
    }
    out.push_str(rest);
    let ending = if crlf >= lf && crlf >= cr {
        LineEnding::Crlf
    } else if cr > lf {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    };
    let kinds = [lf, crlf, cr].iter().filter(|n| **n > 0).count();
    (Cow::Owned(out), ending, kinds > 1)
}

/// Whether `format` can store `text`, without building the bytes.
pub(crate) fn check(text: &Rope, format: &TextFormat) -> Result<(), FormatError> {
    encode_with(text, format, |_| {})
}

/// The bytes of a file holding `text` in `format`.
pub fn encode(text: &Rope, format: &TextFormat) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::with_capacity(text.len_bytes() + 3);
    encode_with(text, format, |bytes| out.extend_from_slice(bytes))?;
    Ok(out)
}

fn encode_with(
    text: &Rope,
    format: &TextFormat,
    mut emit: impl FnMut(&[u8]),
) -> Result<(), FormatError> {
    let name = format.encoding.as_str();
    if format.bom {
        emit(bom_of(name));
    }
    let cannot = |character| FormatError::CannotStore {
        encoding: name.into(),
        character,
    };
    let mut other = match name {
        "UTF-8" | "UTF-16LE" | "UTF-16BE" | "ISO-8859-1" => None,
        name => Some(encoder(name)?.new_encoder()),
    };
    let mut chunks = text.chunks();
    loop {
        let chunk = chunks.next();
        let last = chunk.is_none();
        let chunk = match (chunk.unwrap_or(""), format.line_ending) {
            (chunk, LineEnding::Lf) => Cow::Borrowed(chunk),
            (chunk, ending) => Cow::Owned(chunk.replace('\n', ending.as_str())),
        };
        match (name, &mut other) {
            ("UTF-8", _) => emit(chunk.as_bytes()),
            ("UTF-16LE" | "UTF-16BE", _) => {
                let little = name == "UTF-16LE";
                for unit in chunk.encode_utf16() {
                    emit(&if little {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    });
                }
            }
            (_, Some(encoder)) => {
                let mut buffer = [0u8; 4096];
                let mut rest = &chunk[..];
                loop {
                    let (result, read, written) =
                        encoder.encode_from_utf8_without_replacement(rest, &mut buffer, last);
                    emit(&buffer[..written]);
                    rest = &rest[read..];
                    match result {
                        encoding_rs::EncoderResult::InputEmpty => break,
                        encoding_rs::EncoderResult::OutputFull => {}
                        encoding_rs::EncoderResult::Unmappable(c) => return Err(cannot(c)),
                    }
                }
            }
            (_, None) => {
                for c in chunk.chars() {
                    emit(&[u8::try_from(c as u32).map_err(|_| cannot(c))?]);
                }
            }
        }
        if last {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8]) -> Decoded {
        decode(bytes.to_vec(), None).unwrap()
    }

    fn write(d: &Decoded) -> Vec<u8> {
        encode(&Rope::from_str(&d.text), &d.format).unwrap()
    }

    #[test]
    fn files_keep_their_format() {
        use LineEnding::{Cr, Crlf, Lf};
        for (bytes, text, encoding, bom, ending) in [
            (&b"plain\n"[..], "plain\n", "UTF-8", false, Lf),
            (b"a\r\nb\r\nc", "a\nb\nc", "UTF-8", false, Crlf),
            (b"\xEF\xBB\xBFa\r\nb\r\n", "a\nb\n", "UTF-8", true, Crlf),
            (b"a\rb\r\xc3\xa9", "a\nb\né", "UTF-8", false, Cr),
            (b"caf\xe9\r\n", "café\n", "windows-1252", false, Crlf),
            (b"\xFF\xFEa\0\r\0\n\0", "a\n", "UTF-16LE", true, Crlf),
            (b"\xFE\xFF\0a\0\n", "a\n", "UTF-16BE", true, Lf),
            (b"", "", "UTF-8", false, Lf),
        ] {
            let d = read(bytes);
            assert_eq!(d.text, text);
            assert_eq!(
                (d.format.encoding.as_str(), d.format.bom),
                (encoding, bom),
                "{text:?}"
            );
            assert_eq!(d.format.line_ending, ending);
            assert_eq!(write(&d), bytes);
        }
        let mixed = read(b"a\r\nb\nc\r\n");
        assert!(mixed.format.mixed_line_endings && mixed.notice.is_some());
        assert_eq!(write(&mixed), b"a\r\nb\r\nc\r\n");
    }

    #[test]
    fn refusals_say_why_and_give_the_bytes_back() {
        assert_eq!(
            decode(b"ELF\0\x01".to_vec(), None).unwrap_err().0,
            FormatError::Binary
        );
        let bytes = b"\xEF\xBB\xBF\xff".to_vec();
        let (e, back) = decode(bytes.clone(), None).unwrap_err();
        assert_eq!((e, back), (FormatError::Invalid("UTF-8".into()), bytes));
        let forced = decode(b"caf\xc3\xa9".to_vec(), Some("latin1")).unwrap();
        assert_eq!(forced.text, "cafÃ©");
        let latin = read(b"caf\xe9").format;
        let e = encode(&Rope::from_str("€ ✓"), &latin).unwrap_err();
        assert!(e.to_string().contains("cannot store '✓'"), "{e}");
        assert_eq!(encoding_name("latin1").unwrap(), "ISO-8859-1");
        assert_eq!(encoding_name("utf_16").unwrap(), "UTF-16LE");
        assert!(encoding_name("klingon").is_err());
    }
}
