//! Shells tell the folder they are in with `ESC ] 7 ; file://host/path BEL`,
//! which the emulator does not pass on.
use std::path::PathBuf;

/// Longest address read.
const LIMIT: usize = 8 * 1024;

#[derive(Default)]
pub(crate) struct FolderReports {
    state: State,
    address: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Text,
    Escape,
    /// After `ESC ]`.
    Command,
    /// After `ESC ] 7`.
    Seven,
    Address,
    /// An escape inside the address: `\` ends it.
    AddressEscape,
}

impl FolderReports {
    /// Looks through output; the last folder in it, if it names one.
    pub(crate) fn read(&mut self, bytes: &[u8]) -> Option<PathBuf> {
        let mut found = None;
        let mut i = 0;
        while i < bytes.len() {
            if self.state == State::Text {
                // Nearly all output: skip to the next escape.
                let Some(at) = bytes[i..].iter().position(|b| *b == 0x1b) else {
                    break;
                };
                i += at;
            }
            let b = bytes[i];
            i += 1;
            self.state = match (&self.state, b) {
                (State::Address, 0x07) | (State::AddressEscape, b'\\') => {
                    found = folder(&self.address).or(found);
                    State::Text
                }
                (State::Address, 0x1b) => State::AddressEscape,
                (State::Address, _) if self.address.len() < LIMIT => {
                    self.address.push(b);
                    State::Address
                }
                (_, 0x1b) => State::Escape,
                (State::Escape, b']') => State::Command,
                (State::Command, b'7') => State::Seven,
                (State::Seven, b';') => {
                    self.address.clear();
                    State::Address
                }
                _ => State::Text,
            };
        }
        found
    }
}

/// The folder an address names, when it is on this computer.
fn folder(address: &[u8]) -> Option<PathBuf> {
    let rest = address.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|b| *b == b'/')?;
    let host = std::str::from_utf8(&rest[..slash]).ok()?;
    if !host.is_empty() && host != "localhost" && !is_this_computer(host) {
        return None;
    }
    let path = &rest[slash..];
    let mut out = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        let digit = |i: usize| char::from(*path.get(i)?).to_digit(16);
        if path[i] == b'%'
            && let (Some(a), Some(b)) = (digit(i + 1), digit(i + 2))
        {
            out.push((a * 16 + b) as u8);
            i += 3;
        } else {
            out.push(path[i]);
            i += 1;
        }
    }
    let path = PathBuf::from(String::from_utf8(out).ok()?);
    path.is_absolute().then_some(path)
}

fn is_this_computer(host: &str) -> bool {
    std::env::var("HOSTNAME").is_ok_and(|name| name == host)
        || std::fs::read_to_string("/proc/sys/kernel/hostname").is_ok_and(|n| n.trim() == host)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn folders_are_found_however_output_is_split() {
        let output = b"a\x1b[1mb\x1b]7;file:///home/me/my%20%E7%8C%AB\x07c\x1b]0;title\x07";
        for size in 1..output.len() {
            let mut reports = FolderReports::default();
            let found: Vec<_> = output
                .chunks(size)
                .filter_map(|c| reports.read(c))
                .collect();
            assert_eq!(found, [PathBuf::from("/home/me/my 猫")], "{size}");
        }
        let one = |s: &str| FolderReports::default().read(s.as_bytes());
        assert_eq!(one("\x1b]7;file://localhost/x\x1b\\"), Some("/x".into()));
        assert_eq!(one("\x1b]7;file://elsewhere.example/x\x07"), None);
        assert_eq!(one("\x1b]77;file:///x\x07"), None);
        assert_eq!(one("\x1b]7;http://x/y\x07"), None);
        let endless = format!("\x1b]7;file:///{}", "x".repeat(LIMIT * 2));
        let mut reports = FolderReports::default();
        assert_eq!(reports.read(endless.as_bytes()), None);
        assert!(reports.address.len() <= LIMIT);
    }
}
