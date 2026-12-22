//! The desktop portal client against a small portal of our own, on a private
//! message bus:
//!
//! ```sh
//! QUASAR_DBUS_TESTS=1 dbus-run-session --config-file crates/quasar-desktop/tests/bus.conf \
//!     -- cargo test -p quasar-desktop --test portal
//! ```
//!
//! Without `QUASAR_DBUS_TESTS` it does nothing, so it never talks to the
//! desktop of whoever runs the tests.
#![cfg(all(unix, not(target_os = "macos")))]
use quasar_desktop::{
    Appearance, AppearanceWatch, ColorScheme, PickKind, PickRequest, Picker, PickerError,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::blocking::{Connection, connection};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const PATH: &str = "/org/freedesktop/portal/desktop";
const WAIT: Duration = Duration::from_secs(5);

type Groups = HashMap<String, HashMap<String, OwnedValue>>;

fn owned<'a>(value: impl Into<Value<'a>>) -> OwnedValue {
    value.into().try_to_owned().unwrap()
}

struct Settings(Arc<Mutex<Groups>>);

#[zbus::interface(name = "org.freedesktop.portal.Settings")]
impl Settings {
    fn read_all(&self, wanted: Vec<String>) -> Groups {
        let all = self.0.lock().unwrap();
        all.iter()
            .filter(|(group, _)| wanted.contains(group))
            .map(|(group, keys)| {
                let keys = keys
                    .iter()
                    .map(|(k, v)| (k.clone(), v.try_clone().unwrap()));
                (group.clone(), keys.collect())
            })
            .collect()
    }
    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        group: &str,
        key: &str,
        value: Value<'_>,
    ) -> zbus::Result<()>;
}

/// The last question, and the answer for the next one.
#[derive(Default)]
struct Asked {
    method: String,
    title: String,
    options: HashMap<String, OwnedValue>,
    answer: (u32, Vec<String>),
}

struct Chooser(Arc<Mutex<Asked>>);

impl Chooser {
    /// Answers before the call returns, the hardest case to catch.
    async fn reply(
        &self,
        method: &str,
        title: String,
        options: HashMap<String, OwnedValue>,
        header: zbus::message::Header<'_>,
        connection: &zbus::Connection,
    ) -> OwnedObjectPath {
        let sender = header
            .sender()
            .unwrap()
            .trim_start_matches(':')
            .replace('.', "_");
        let token: String = options["handle_token"]
            .try_clone()
            .unwrap()
            .try_into()
            .unwrap();
        let path = format!("{PATH}/request/{sender}/{token}");
        let (code, uris) = {
            let mut asked = self.0.lock().unwrap();
            asked.method = method.into();
            asked.title = title;
            asked.options = options;
            asked.answer.clone()
        };
        let results = HashMap::from([("uris", Value::from(uris))]);
        connection
            .emit_signal(
                Some(header.sender().unwrap().clone()),
                path.as_str(),
                "org.freedesktop.portal.Request",
                "Response",
                &(code, results),
            )
            .await
            .unwrap();
        path.try_into().unwrap()
    }
}

#[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
impl Chooser {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        4
    }
    async fn open_file(
        &self,
        _parent: String,
        title: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> OwnedObjectPath {
        self.reply("OpenFile", title, options, header, connection)
            .await
    }
    async fn save_file(
        &self,
        _parent: String,
        title: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> OwnedObjectPath {
        self.reply("SaveFile", title, options, header, connection)
            .await
    }
}

fn pick(request: PickRequest) -> Result<Vec<PathBuf>, PickerError> {
    let (done, answered) = channel();
    let mut pick = Picker::system().ask(request, move || done.send(()).unwrap());
    answered.recv_timeout(WAIT).expect("an answer");
    pick.take().expect("ready when told")
}

#[test]
fn the_portal_answers() {
    if std::env::var_os("QUASAR_DBUS_TESTS").is_none() {
        println!("skipped: set QUASAR_DBUS_TESTS=1 and use dbus-run-session");
        return;
    }
    // No portal yet.
    assert_eq!(Appearance::read(), Appearance::default());
    let nothing = AppearanceWatch::start(|| panic!("nothing can change"));
    assert_eq!(nothing.now(), Appearance::default());
    let error = pick(PickRequest::default()).unwrap_err();
    assert!(matches!(error, PickerError::Unavailable(_)), "{error}");

    let look = HashMap::from([
        ("color-scheme".to_owned(), owned(1u32)),
        ("accent-color".to_owned(), owned((1.0f64, 0.5f64, 0.0f64))),
    ]);
    let gnome = HashMap::from([
        ("font-name".to_owned(), owned("Cantarell 11")),
        (
            "monospace-font-name".to_owned(),
            owned("Source Code Pro 10"),
        ),
    ]);
    let groups = Arc::new(Mutex::new(Groups::from([
        ("org.freedesktop.appearance".to_owned(), look),
        ("org.gnome.desktop.interface".to_owned(), gnome),
    ])));
    let asked = Arc::new(Mutex::new(Asked::default()));
    let portal: Connection = connection::Builder::session()
        .unwrap()
        .name("org.freedesktop.portal.Desktop")
        .unwrap()
        .serve_at(PATH, Settings(groups.clone()))
        .unwrap()
        .serve_at(PATH, Chooser(asked.clone()))
        .unwrap()
        .build()
        .unwrap();
    appearance(&portal, &groups);
    pickers(&asked);
}

fn appearance(portal: &Connection, groups: &Mutex<Groups>) {
    let (changed, changes) = channel();
    let watch = AppearanceWatch::start(move || changed.send(()).unwrap());
    let look = watch.now();
    assert_eq!(look, Appearance::read());
    assert_eq!(look.scheme, Some(ColorScheme::Dark));
    assert_eq!(look.accent, Some([255, 128, 0]));
    assert_eq!(look.font.unwrap().family, "Cantarell");
    assert_eq!(look.monospace.unwrap().family, "Source Code Pro");
    assert_eq!(watch.take_change(), None, "the first look is no change");

    let switch = |scheme: u32| {
        let group = "org.freedesktop.appearance";
        groups
            .lock()
            .unwrap()
            .get_mut(group)
            .unwrap()
            .insert("color-scheme".into(), owned(scheme));
        portal
            .emit_signal(
                None::<&str>,
                PATH,
                "org.freedesktop.portal.Settings",
                "SettingChanged",
                &(group, "color-scheme", Value::from(scheme)),
            )
            .unwrap();
    };
    switch(2);
    changes.recv_timeout(WAIT).expect("told about the change");
    let look = watch.take_change().expect("a change");
    assert_eq!(look.scheme, Some(ColorScheme::Light));
    assert_eq!(watch.take_change(), None);
}

fn pickers(asked: &Mutex<Asked>) {
    let answer = |code: u32, uris: &[&str]| {
        asked.lock().unwrap().answer = (code, uris.iter().map(|&u| u.into()).collect());
    };
    answer(0, &["file:///tmp/a%20b.txt"]);
    let request = PickRequest::new(PickKind::OpenFile)
        .title("Open a note")
        .filter("Notes", &["txt"])
        .folder("/tmp");
    assert_eq!(pick(request), Ok(vec!["/tmp/a b.txt".into()]));
    {
        let asked = asked.lock().unwrap();
        assert_eq!(
            (asked.method.as_str(), asked.title.as_str()),
            ("OpenFile", "Open a note")
        );
        let folder: Vec<u8> = asked.options["current_folder"]
            .try_clone()
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(folder, b"/tmp\0");
        assert_eq!(asked.options["filters"].value_signature(), "a(sa(us))");
    }
    answer(0, &["file:///a", "file:///b"]);
    let many = pick(PickRequest::new(PickKind::OpenFiles)).unwrap();
    assert_eq!(many.len(), 2);
    let flag = |name: &str| -> bool {
        let asked = asked.lock().unwrap();
        asked.options[name].try_clone().unwrap().try_into().unwrap()
    };
    assert!(flag("multiple") && !flag("directory"));
    answer(0, &["file:///games"]);
    assert_eq!(
        pick(PickRequest::new(PickKind::Folder)),
        Ok(vec!["/games".into()])
    );
    assert!(flag("directory"));
    answer(1, &[]);
    let save = PickRequest::new(PickKind::Save).file_name("new.txt");
    assert_eq!(pick(save), Ok(vec![]), "cancelled");
    {
        let asked = asked.lock().unwrap();
        assert_eq!(asked.method, "SaveFile");
        let name: String = asked.options["current_name"]
            .try_clone()
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(name, "new.txt");
    }
    answer(2, &[]);
    assert!(matches!(
        pick(PickRequest::default()),
        Err(PickerError::Failed(_))
    ));
}
