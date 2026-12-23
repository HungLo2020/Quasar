//! What scenes, nodes and levels are called in the files of a save.

/// A name takes at most so many characters of a file's name, so that two of
/// them fit into one on every system.
const LONGEST: usize = 64;

/// `name` as a part of a file's name: another one for every name, also where
/// `Cave` and `cave` are the same file.
pub(super) fn file_name(name: &str) -> String {
    escaped(&short(name))
}

fn escaped(name: &str) -> String {
    let mut out = String::new();
    name.chars().for_each(|c| escape(c, &mut out));
    out
}

fn escape(c: char, out: &mut String) {
    if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
        out.push(c);
    } else {
        out.push_str(&format!("%{:x}_", u32::from(c)));
    }
}

/// The name itself, or the start of one that is too long, with a checksum.
pub(super) fn short(name: &str) -> String {
    if escaped(name).len() <= LONGEST {
        return name.to_owned();
    }
    // FNV-1a: it has to be the same in every version.
    let sum = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    let end = format!("-{sum:016x}");
    let (mut start, mut file) = (String::new(), String::new());
    for c in name.chars() {
        escape(c, &mut file);
        if file.len() + end.len() > LONGEST {
            break;
        }
        start.push(c);
    }
    start + &end
}

/// The name that [`file_name`] made this of. In older saves capitals are as
/// they are, and `%2f_` is `%2f.`.
pub(super) fn from_file_name(file: &str) -> Option<String> {
    let mut parts = file.split('%');
    let mut out = parts.next()?.to_owned();
    for part in parts {
        let (code, rest) = part.split_once(['.', '_'])?;
        out.push(char::from_u32(u32::from_str_radix(code, 16).ok()?)?);
        out.push_str(rest);
    }
    Some(out)
}

/// The names of a scene and a node in it, or the ID of something else.
fn parts(name: &str) -> impl Iterator<Item = String> {
    let part = |part: &str| from_file_name(part).unwrap_or_else(|| part.to_owned());
    name.split('~').map(part)
}

/// What a block world, a map or a landscape is called today that may come
/// from an older save.
pub(super) fn renamed(name: &str) -> String {
    let parts: Vec<String> = parts(name).map(|part| file_name(&part)).collect();
    parts.join("~")
}

/// Says that `what` belongs to something that is gone from the game.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
pub(super) fn homeless(what: &str, name: &str) -> String {
    match &parts(name).collect::<Vec<_>>()[..] {
        [scene, node] => {
            format!("the {what} of \"{node}\" are left out: the scene \"{scene}\" has no such node")
        }
        _ => format!("the {what} of {name} are left out: nothing has this ID"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_a_file_of_its_own() {
        let long = "\u{6d1e}".repeat(200);
        let names = [
            "cave",
            "Cave",
            "CAVE",
            "a/b",
            "a%2f_b",
            "a~b",
            "\u{c9}t\u{e9}",
            "",
            &long,
            &(long.clone() + "2"),
        ];
        let mut files: Vec<String> = Vec::new();
        for name in names {
            let file = file_name(name);
            assert!(file.len() <= LONGEST, "{file}");
            assert!(!file.ends_with('.') && !file.contains('~'));
            assert_eq!(file, file.to_lowercase());
            assert_eq!(from_file_name(&file), Some(short(name)));
            assert_eq!(renamed(&file), file);
            files.push(file);
        }
        files.sort();
        files.dedup();
        assert_eq!(files.len(), names.len());
    }

    #[test]
    fn names_of_older_saves_are_known() {
        assert_eq!(from_file_name("My%20.Cave%2f.x"), Some("My Cave/x".into()));
        assert_eq!(
            renamed("Town~house%2f.Door"),
            [file_name("Town"), file_name("house/Door")].join("~")
        );
        assert_eq!(renamed("1f"), "1f");
    }
}
