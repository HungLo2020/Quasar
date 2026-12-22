//! The XDG desktop portal
//! (<https://flatpak.github.io/xdg-desktop-portal/docs/>).
use crate::appearance::{Appearance, ColorScheme, parse_font};
use crate::picker::{Answer, PickKind, PickRequest, PickerError};
use std::collections::HashMap;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.portal.Request";

const LOOK: &str = "org.freedesktop.appearance";
const GNOME: &str = "org.gnome.desktop.interface";
const KDE: &str = "org.kde.kdeglobals.General";

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

fn settings(connection: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(connection, SERVICE, PATH, SETTINGS)
}

pub(crate) fn read_appearance() -> zbus::Result<Appearance> {
    let connection = Connection::session()?;
    read(&settings(&connection)?)
}

fn read(proxy: &Proxy<'_>) -> zbus::Result<Appearance> {
    let all: Settings = proxy.call("ReadAll", &(vec![LOOK, GNOME, KDE],))?;
    Ok(appearance(&all))
}

/// Calls `changed` with the look after each change until it returns false or
/// the desktop goes away.
pub(crate) fn follow_appearance(mut changed: impl FnMut(Appearance) -> bool) -> zbus::Result<()> {
    let connection = Connection::session()?;
    let proxy = settings(&connection)?;
    let signals = proxy.receive_signal("SettingChanged")?;
    // It may have changed between the first reading and listening.
    if !changed(read(&proxy)?) {
        return Ok(());
    }
    for signal in signals {
        let (group, _, _): (String, String, OwnedValue) = signal.body().deserialize()?;
        if [LOOK, GNOME, KDE].contains(&group.as_str()) && !changed(read(&proxy)?) {
            break;
        }
    }
    Ok(())
}

fn appearance(all: &Settings) -> Appearance {
    // Some desktops wrap a value in one variant more than others.
    let value = |group: &str, key: &str| {
        let mut value: &Value<'_> = all.get(group)?.get(key)?;
        while let Value::Value(inner) = value {
            value = inner;
        }
        value.try_clone().ok()
    };
    let number = |key| match value(LOOK, key)? {
        Value::U32(number) => Some(number),
        _ => None,
    };
    let text = |group, key| match value(group, key)? {
        Value::Str(text) => Some(text.to_string()),
        _ => None,
    };
    let font = |gnome, kde| {
        text(KDE, kde)
            .or_else(|| text(GNOME, gnome))
            .and_then(|text| parse_font(&text))
    };
    let accent = || {
        let color: (f64, f64, f64) = value(LOOK, "accent-color")?.try_into().ok()?;
        // Values outside 0..=1 mean that none is chosen.
        let parts = [color.0, color.1, color.2];
        parts
            .iter()
            .all(|part| (0.0..=1.0).contains(part))
            .then(|| parts.map(|part| (part * 255.0).round() as u8))
    };
    Appearance {
        scheme: match number("color-scheme") {
            Some(1) => Some(ColorScheme::Dark),
            Some(2) => Some(ColorScheme::Light),
            _ => None,
        },
        accent: accent(),
        high_contrast: number("contrast") == Some(1),
        font: font("font-name", "font"),
        monospace: font("monospace-font-name", "fixed"),
    }
}

pub(crate) fn pick(request: &PickRequest) -> Answer {
    let missing = |error: zbus::Error| PickerError::Unavailable(error.to_string());
    let connection = Connection::session().map_err(missing)?;
    let chooser = Proxy::new(&connection, SERVICE, PATH, CHOOSER).map_err(missing)?;
    // Asking for its version finds out whether there is a picker at all.
    let version: u32 = chooser.get_property("version").map_err(missing)?;
    if request.kind == PickKind::Folder && version < 3 {
        return Err(PickerError::Unavailable(
            "the desktop portal is too old to pick folders".into(),
        ));
    }
    ask(&connection, &chooser, request).map_err(|error| PickerError::Failed(error.to_string()))?
}

fn ask(
    connection: &Connection,
    chooser: &Proxy<'_>,
    request: &PickRequest,
) -> zbus::Result<Answer> {
    // The answer is a signal on an object whose path follows from our name
    // and this token, so listen first and an early answer is not missed.
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let token = format!("quasar_{}_{count}", std::process::id());
    let sender = connection
        .unique_name()
        .map(|name| name.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let expected = format!("{PATH}/request/{sender}/{token}");
    let handle = Proxy::new(connection, SERVICE, expected.as_str(), REQUEST)?;
    let mut answers = handle.receive_signal("Response")?;

    let folder = request.folder.as_deref().map(path_bytes);
    let filters: Vec<(&str, Vec<(u32, String)>)> = request
        .filters
        .iter()
        .map(|filter| (filter.name.as_str(), patterns(&filter.extensions)))
        .collect();
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", token.as_str().into());
    if !filters.is_empty() {
        options.insert("filters", filters.into());
    }
    if let Some(folder) = folder {
        options.insert("current_folder", folder.into());
    }
    let method = match request.kind {
        PickKind::Save => {
            if let Some(name) = &request.file_name {
                options.insert("current_name", name.as_str().into());
            }
            "SaveFile"
        }
        kind => {
            options.insert("multiple", (kind == PickKind::OpenFiles).into());
            options.insert("directory", (kind == PickKind::Folder).into());
            "OpenFile"
        }
    };
    let title = match (request.title.as_str(), request.kind) {
        ("", PickKind::Save) => "Save",
        ("", PickKind::Folder) => "Choose a folder",
        ("", _) => "Open",
        (title, _) => title,
    };
    let parent = request.parent.as_deref().unwrap_or_default();
    let real: OwnedObjectPath = chooser.call(method, &(parent, title, options))?;
    // Portals before 0.9 made up a path of their own.
    let old;
    if real.as_str() != expected {
        old = Proxy::new(connection, SERVICE, real, REQUEST)?;
        answers = old.receive_signal("Response")?;
    }
    let Some(answer) = answers.next() else {
        return Ok(Err(PickerError::Failed("the desktop went away".into())));
    };
    let (code, mut results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    Ok(match code {
        0 => {
            let uris: Vec<String> = match results.remove("uris") {
                Some(uris) => uris.try_into()?,
                None => Vec::new(),
            };
            let paths: Vec<PathBuf> = uris.iter().filter_map(|uri| file_path(uri)).collect();
            if paths.is_empty() && !uris.is_empty() {
                Err(PickerError::Failed("the choice is not a local file".into()))
            } else {
                Ok(paths)
            }
        }
        1 => Ok(Vec::new()),
        _ => Err(PickerError::Failed("it was closed by the desktop".into())),
    })
}

/// A path as the portal takes it: bytes ending in a zero.
fn path_bytes(path: &Path) -> Vec<u8> {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// Glob patterns (kind 0) that match an extension in any capitals.
fn patterns(extensions: &[String]) -> Vec<(u32, String)> {
    if extensions.is_empty() {
        return vec![(0, "*".into())];
    }
    let any_case = |extension: &String| {
        let mut pattern = String::from("*.");
        for ch in extension.trim_start_matches('.').chars() {
            if ch.is_ascii_alphabetic() {
                let (lower, upper) = (ch.to_ascii_lowercase(), ch.to_ascii_uppercase());
                pattern.extend(['[', lower, upper, ']']);
            } else {
                pattern.push(ch);
            }
        }
        (0, pattern)
    };
    extensions.iter().map(any_case).collect()
}

/// The path in a `file://` address.
fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // A host may stand before the path.
    let path = &rest[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(path.len());
    let mut input = path.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let mut digit = || char::from(input.next()?).to_digit(16);
            let (high, low) = (digit()?, digit()?);
            bytes.push((high * 16 + low) as u8);
        } else {
            bytes.push(byte);
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_addresses_become_paths() {
        let path = |uri| file_path(uri).map(|path| path.into_os_string().into_string().unwrap());
        assert_eq!(
            path("file:///home/a%20b/%C3%A9.txt").unwrap(),
            "/home/a b/é.txt"
        );
        assert_eq!(path("file://host/tmp/x").unwrap(), "/tmp/x");
        assert_eq!(path("https://example.org/x"), None);
        assert_eq!(path("file:///bad%2"), None);
    }

    #[test]
    fn filters_match_any_capitals() {
        let all = |extensions: &[&str]| {
            let owned: Vec<String> = extensions.iter().map(|&e| e.into()).collect();
            patterns(&owned)
                .into_iter()
                .map(|p| p.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(all(&["png", ".mp3"]), ["*.[pP][nN][gG]", "*.[mM][pP]3"]);
        assert_eq!(all(&[]), ["*"]);
    }
}
