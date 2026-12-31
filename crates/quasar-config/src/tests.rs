use super::*;
#[cfg(any(feature = "json", feature = "storage"))]
use std::fs;
use std::{collections::BTreeMap, path::Path};

#[cfg(all(feature = "toml", feature = "json"))]
use serde::Deserialize;

#[test]
fn precedence_is_default_file_environment_cli_programmatic() {
    let mut config = Config::new();
    config.set_default("game.speed", 1.0).unwrap();
    config.set_file("game.speed", 2.0).unwrap();
    config
        .apply_env_with(&[("game.speed", "GAME_SPEED")], |_| Some("3.0".into()))
        .unwrap();
    config.set_cli("game.speed", 4.0).unwrap();
    assert_eq!(config.get_f64("game.speed").unwrap(), 4.0);
    assert_eq!(config.provenance("game.speed"), Some(Source::Cli));
    config.set_file("game.speed", 9.0).unwrap();
    assert_eq!(config.get_f64("game.speed").unwrap(), 4.0);
    config.set_programmatic("game.speed", 5.0).unwrap();
    assert_eq!(config.get_f64("game.speed").unwrap(), 5.0);
    assert_eq!(config.provenance("game.speed"), Some(Source::Programmatic));
}

#[test]
fn typed_access_validation_and_missing_errors_are_explicit() {
    let mut config = Config::new();
    config.set_default("window.width", 1280_u32).unwrap();
    config.set_default("window.height", "720").unwrap();
    config.set_default("audio.enabled", "yes").unwrap();
    assert_eq!(config.get_u64("window.width").unwrap(), 1280);
    assert_eq!(config.get_u64("window.height").unwrap(), 720);
    assert_eq!(config.get_string("audio.enabled").unwrap(), "yes");
    assert!(config.get_bool("audio.enabled").is_err());
    let error = config
        .validate_u64_range("window.width", 320, 1024)
        .unwrap_err();
    assert_eq!(error.kind(), ConfigErrorKind::Validation);
    assert_eq!(error.key(), Some("window.width"));
    assert_eq!(error.source(), Some(Source::Default));
    assert!(config.get_u64("missing").is_err());
    assert_eq!(config.get_or("missing", 7).unwrap(), 7);
}

#[cfg(feature = "json")]
#[test]
fn json_flattens_objects_and_preserves_unknown_keys() {
    let mut config = Config::new();
    config.set_default("game.speed", 1.0).unwrap();
    let applied = config
        .load_json_str(
            r#"{
                "version": 1,
                "window": {"width": 1440, "title": "Starfall"},
                "game": {"speed": 2.5, "tags": ["a", "b"]},
                "future": {"option": true}
            }"#,
        )
        .unwrap();
    assert_eq!(applied, 6);
    assert_eq!(config.get_u64("window.width").unwrap(), 1440);
    assert_eq!(config.get_string("window.title").unwrap(), "Starfall");
    assert_eq!(config.get_f64("game.speed").unwrap(), 2.5);
    assert!(config.keys().any(|key| key == "future.option"));
    assert!(config.keys().any(|key| key == "game.tags"));
    assert_eq!(config.schema_version().unwrap(), 1);
}

#[cfg(feature = "json")]
#[test]
fn malformed_json_and_files_are_non_destructive() {
    let mut config = Config::new();
    config.set_cli("window.width", 900_u32).unwrap();
    let before = config.get("window.width").cloned();
    assert!(config.load_json_str("{not json").is_err());
    assert_eq!(config.get("window.width"), before.as_ref());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.json");
    fs::write(&path, "{broken").unwrap();
    assert!(config.load_json_file(&path).is_err());
    assert_eq!(config.get("window.width"), before.as_ref());
    assert_eq!(
        config
            .load_json_file_if_exists(directory.path().join("missing.json"))
            .unwrap(),
        0
    );
}

/// The mistake comes after values that are fine, at the top and deeper down.
#[cfg(all(feature = "json", feature = "toml"))]
#[test]
fn a_file_with_a_mistake_changes_nothing() {
    let mut config = Config::new();
    config.set_default("a", 1_u32).unwrap();
    config.load_json_str(r#"{"b": {"c": "file"}}"#).unwrap();
    config.set_cli("d", 3_u32).unwrap();
    config.set_programmatic("e", 4_u32).unwrap();
    let all = |config: &Config| -> Vec<(String, ConfigValue, Source)> {
        let entries = config.entries();
        entries
            .map(|(k, v, s)| (k.to_owned(), v.clone(), s))
            .collect()
    };
    let before = all(&config);
    let directory = tempfile::tempdir().unwrap();
    for (format, text, kind) in [
        (
            FileFormat::Json,
            r#"{"a": 2, "z": null}"#,
            ConfigErrorKind::Json,
        ),
        (
            FileFormat::Json,
            r#"{"a": 2, "b": {"c": "new", "z": [], "y": {"x": null}}}"#,
            ConfigErrorKind::Json,
        ),
        (
            FileFormat::Json,
            r#"{"a": 2, " ": 1}"#,
            ConfigErrorKind::InvalidKey,
        ),
        (FileFormat::Json, r#"{"a": 2,"#, ConfigErrorKind::Json),
        (
            FileFormat::Toml,
            "a = 2\nz = nan\n",
            ConfigErrorKind::Validation,
        ),
        (
            FileFormat::Toml,
            "a = 2\n[b]\nc = \"new\"\nz = inf\n",
            ConfigErrorKind::Validation,
        ),
        (FileFormat::Toml, "a = 2\nz = \n", ConfigErrorKind::Toml),
    ] {
        let error = config.load_str(text, format).unwrap_err();
        assert_eq!(error.kind(), kind, "{text}");
        let end = if format == FileFormat::Toml {
            "toml"
        } else {
            "json"
        };
        let path = directory.path().join(format!("settings.{end}"));
        fs::write(&path, text).unwrap();
        assert!(config.load_file(&path).is_err());
        assert!(config.load_file_if_exists(&path).is_err());
        assert_eq!(all(&config), before, "{text}");
    }
    // A good one still goes over the defaults and earlier files only.
    let text = "a = 2\nd = 9\ne = 9\nnew = true\n[b]\nc = \"later\"\n";
    assert_eq!(config.load_toml_str(text).unwrap(), 5);
    assert_eq!(config.get_u64("a").unwrap(), 2);
    assert_eq!(config.get_string("b.c").unwrap(), "later");
    assert_eq!(config.get_u64("d").unwrap(), 3);
    assert_eq!(config.get_u64("e").unwrap(), 4);
    assert_eq!(config.provenance("new"), Some(Source::File));
}

#[cfg(feature = "json")]
#[test]
fn json_file_and_environment_mapping_apply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    fs::write(&path, r#"{"audio":{"volume":0.25}}"#).unwrap();
    let mut config = Config::new();
    config.load_json_file(&path).unwrap();
    assert_eq!(
        config
            .apply_env_with(&[("audio.volume", "GAME_VOLUME")], |variable| {
                (variable == "GAME_VOLUME").then(|| "0.5".into())
            })
            .unwrap(),
        1
    );
    assert_eq!(config.get_f64("audio.volume").unwrap(), 0.5);
    assert_eq!(config.provenance("audio.volume"), Some(Source::Environment));
}

#[test]
fn migration_is_consecutive_and_preserves_unknown_keys() {
    fn v1_to_v2(config: &mut Config) -> Result<(), ConfigError> {
        config.set_file("new.key", 1_u32)?;
        Ok(())
    }
    fn v2_to_v3(config: &mut Config) -> Result<(), ConfigError> {
        config.set_file("new.key", 2_u32)?;
        Ok(())
    }
    let mut config = Config::new();
    config.set_file("version", 1_u64).unwrap();
    config.set_file("unknown.future", true).unwrap();
    config
        .migrate(
            3,
            &[
                Migration::new(1, 2, v1_to_v2),
                Migration::new(2, 3, v2_to_v3),
            ],
        )
        .unwrap();
    assert_eq!(config.schema_version().unwrap(), 3);
    assert_eq!(config.get_u64("new.key").unwrap(), 2);
    assert!(config.contains("unknown.future"));
    assert!(matches!(
        config.migrate(2, &[]).unwrap_err().kind(),
        ConfigErrorKind::NewerSchema
    ));
    let mut config = Config::new();
    config.set_file("version", 1_u64).unwrap();
    assert!(matches!(
        config.migrate(2, &[]).unwrap_err().kind(),
        ConfigErrorKind::Migration
    ));
}

#[test]
fn resolution_parser_rejects_invalid_and_nonportable_sizes() {
    assert_eq!(
        Resolution::parse("1280x720").unwrap(),
        Resolution::new(1280, 720).unwrap()
    );
    for value in ["1280", "0x720", "1280x0", "x720", "1280x", "20000x10"] {
        assert!(Resolution::parse(value).is_err(), "{value}");
    }
}

#[test]
fn common_cli_parses_values_unknown_flags_and_set_overrides() {
    let args = CommonArgs::parse_from([
        "--headless",
        "--resolution=1600x900",
        "--no-audio",
        "--benchmark",
        "--benchmark-file=/tmp/report.json",
        "--log-level=debug",
        "--config",
        "/tmp/game.json",
        "--set",
        "game.speed=2.5",
        "--difficulty",
        "hard",
        "--",
        "--after",
    ])
    .unwrap();
    assert_eq!(args.headless, Some(true));
    assert_eq!(args.resolution, Resolution::new(1600, 900).ok());
    assert_eq!(args.no_audio, Some(true));
    assert_eq!(args.benchmark, Some(true));
    assert_eq!(
        args.benchmark_file.as_deref(),
        Some(Path::new("/tmp/report.json"))
    );
    assert_eq!(args.log_level.as_deref(), Some("debug"));
    assert_eq!(args.config.as_deref(), Some(Path::new("/tmp/game.json")));
    assert_eq!(args.overrides, vec![("game.speed".into(), "2.5".into())]);
    assert_eq!(args.remaining, ["--difficulty", "hard", "--after"]);
}

#[test]
fn flags_take_a_value_after_an_equals_sign() {
    let args = CommonArgs::parse_from([
        "--headless=false",
        "--windowed=0",
        "--no-audio=TRUE",
        "--benchmark=false",
        "--help=false",
        "--version=1",
    ])
    .unwrap();
    assert_eq!(args.headless, Some(false));
    assert_eq!(args.fullscreen, Some(true));
    assert_eq!(args.no_audio, Some(true));
    assert_eq!(args.benchmark, Some(false));
    assert!(!args.help && args.version);
    for bad in ["--fullscreen=maybe", "--headless="] {
        assert!(CommonArgs::parse_from([bad]).is_err(), "{bad}");
    }
}

/// A name or a version stays as it was typed, and can be a number for those
/// who want one.
#[test]
fn text_from_outside_stays_what_it_is() {
    let given = ["007", "1.10", "TRUE", "Infinity"];
    let mut config = Config::new();
    for text in given {
        let args = CommonArgs::parse_from(["--set", &format!("cli={text}")]).unwrap();
        args.apply_overrides(&mut config).unwrap();
        let env = [("env", "ENV")];
        config
            .apply_env_with(&env, |_| Some(text.to_owned()))
            .unwrap();
        for key in ["cli", "env"] {
            assert_eq!(config.get_string(key).unwrap(), text);
            match text {
                "007" => assert_eq!(config.get_u64(key).unwrap(), 7),
                "1.10" => assert_eq!(config.get_f64(key).unwrap(), 1.1),
                "TRUE" => {
                    assert!(config.get_bool(key).unwrap());
                    assert!(config.get_or(key, false).unwrap());
                }
                _ => assert!(config.get_f64(key).is_err()),
            }
        }
    }
}

#[cfg(feature = "json")]
#[test]
fn text_from_outside_has_a_type_for_serde() {
    let mut config = Config::new();
    let set = [
        "--set",
        "a.speed=2.5",
        "--set",
        "a.on=true",
        "--set",
        "a.name=Bo",
    ];
    let args = CommonArgs::parse_from(set).unwrap();
    args.apply_overrides(&mut config).unwrap();
    // A game that sets text means text.
    config.set_cli("a.code", "007").unwrap();
    let expected = serde_json::json!({
        "a": {"speed": 2.5, "on": true, "name": "Bo", "code": "007"}
    });
    assert_eq!(config.to_json_value(), expected);
}

/// The folder of the file is a file: that is not a missing one.
#[cfg(all(unix, feature = "json"))]
#[test]
fn a_file_that_cannot_be_read_is_not_a_missing_one() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("a"), "").unwrap();
    let mut config = Config::new();
    let missing = folder.path().join("missing.json");
    assert_eq!(config.load_file_if_exists(missing).unwrap(), 0);
    let error = config.load_file_if_exists(folder.path().join("a/b.json"));
    assert_eq!(error.unwrap_err().kind(), ConfigErrorKind::Io);
}

#[cfg(feature = "toml")]
#[test]
fn mistakes_in_toml_are_called_so() {
    let error = load_toml_typed::<BTreeMap<String, u32>>("a = ").unwrap_err();
    assert_eq!(error.kind(), ConfigErrorKind::Toml);
}

#[test]
fn common_cli_reports_missing_or_malformed_values() {
    for args in [
        vec!["--resolution"],
        vec!["--resolution", "bad"],
        vec!["--audio-device"],
        vec!["--set", "no_equals"],
        vec!["--set", "=value"],
    ] {
        assert!(CommonArgs::parse_from(args).is_err());
    }
}

#[test]
fn common_args_apply_values_and_overrides_with_cli_precedence() {
    let args = CommonArgs::parse_from([
        "--headless",
        "--resolution",
        "1024x768",
        "--set",
        "game.speed=3",
    ])
    .unwrap();
    let mut config = Config::new();
    config.set_file("common.headless", false).unwrap();
    config.set_file("game.speed", 1.0).unwrap();
    args.apply_to_config(&mut config).unwrap();
    args.apply_overrides(&mut config).unwrap();
    assert!(config.get_bool("common.headless").unwrap());
    assert_eq!(
        config.get_resolution("common.resolution").unwrap().width,
        1024
    );
    assert_eq!(config.get_f64("game.speed").unwrap(), 3.0);
    assert_eq!(config.provenance("game.speed"), Some(Source::Cli));
    assert!(
        args.help("starfall", "Game options:\n  --seed N")
            .contains("--seed N")
    );
}

#[test]
fn common_env_is_deterministic_and_cli_can_override_it() {
    let mut values = BTreeMap::from([
        ("STAR_HEADLESS".to_owned(), "true".to_owned()),
        ("STAR_RESOLUTION".to_owned(), "800x600".to_owned()),
        ("STAR_NO_AUDIO".to_owned(), "1".to_owned()),
        ("STAR_LOG_LEVEL".to_owned(), "trace".to_owned()),
    ]);
    let mut args = CommonArgs::from_env_with("STAR", |variable| values.remove(variable)).unwrap();
    assert!(args.is_headless());
    assert_eq!(args.resolution, Resolution::new(800, 600).ok());
    assert_eq!(args.no_audio, Some(true));
    assert_eq!(args.log_level.as_deref(), Some("trace"));
    args.parse_into(["--resolution", "1920x1080", "--windowed"])
        .unwrap();
    assert_eq!(args.resolution, Resolution::new(1920, 1080).ok());
    assert_eq!(args.fullscreen, Some(false));
}

#[test]
fn common_env_rejects_invalid_values() {
    assert!(
        CommonArgs::from_env_with("STAR", |variable| {
            (variable == "STAR_HEADLESS").then(|| "maybe".into())
        })
        .is_err()
    );
    assert!(
        CommonArgs::from_env_with("STAR", |variable| {
            (variable == "STAR_RESOLUTION").then(|| "bad".into())
        })
        .is_err()
    );
}

#[cfg(feature = "storage")]
#[test]
fn optional_shared_config_loads_without_writing() {
    let directory = tempfile::tempdir().unwrap();
    let paths = quasar_storage::GamePaths {
        root: directory.path().to_path_buf(),
        app: directory.path().join("app"),
        save: directory.path().join("save"),
        config: directory.path().join("config"),
        shared_config: directory.path().join("config/shared"),
        cache: directory.path().join("cache"),
    };
    fs::create_dir_all(&paths.shared_config).unwrap();
    let path = paths.shared_config.join("starfall.json");
    fs::write(&path, r#"{"game":{"speed":1.5}}"#).unwrap();
    let mut config = Config::new();
    config.load_json_shared(&paths, "starfall.json").unwrap();
    assert_eq!(config.get_f64("game.speed").unwrap(), 1.5);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        r#"{"game":{"speed":1.5}}"#
    );
}

#[cfg(all(feature = "toml", feature = "json"))]
#[test]
fn toml_comments_nested_tables_and_typed_serde_work() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Window {
        width: u32,
        title: String,
    }
    #[derive(Debug, Deserialize, PartialEq)]
    struct Settings {
        version: u32,
        window: Window,
        tags: Vec<String>,
        enabled: bool,
    }
    let text = r#"
# Human-edited TOML keeps comments.
version = 2
enabled = true
tags = ["alpha", "beta"]
[window]
width = 1280 # inline comment
title = "123"
"#;
    let mut config = Config::new();
    config.load_toml_str(text).unwrap();
    assert_eq!(config.get_u64("window.width").unwrap(), 1280);
    assert_eq!(config.get_string("window.title").unwrap(), "123");
    let typed: Settings = config.deserialize().unwrap();
    assert_eq!(typed.window.width, 1280);
    assert_eq!(typed.window.title, "123");
    assert_eq!(typed.tags, ["alpha", "beta"]);
    assert!(typed.enabled);
    let direct: Settings = load_toml_typed(text).unwrap();
    assert_eq!(direct, typed);
}

#[cfg(all(feature = "toml", feature = "json"))]
#[test]
fn extension_detection_supports_toml_and_json_without_rewriting() {
    let directory = tempfile::tempdir().unwrap();
    let toml_path = directory.path().join("settings.toml");
    let json_path = directory.path().join("settings.json");
    let toml_text = "# comment\nversion = 1\n[window]\nwidth = 640\n";
    let json_text = r#"{"version":1,"window":{"width":800}}"#;
    fs::write(&toml_path, toml_text).unwrap();
    fs::write(&json_path, json_text).unwrap();
    let mut config = Config::new();
    config.load_file(&toml_path).unwrap();
    assert_eq!(config.get_u64("window.width").unwrap(), 640);
    let mut config = Config::new();
    config.load_file(&json_path).unwrap();
    assert_eq!(config.get_u64("window.width").unwrap(), 800);
    assert_eq!(FileFormat::from_path(&toml_path), Some(FileFormat::Toml));
    assert_eq!(FileFormat::from_path(&json_path), Some(FileFormat::Json));
    assert!(FileFormat::from_path(Path::new("settings.yaml")).is_none());
    assert!(Config::new().load_file("settings.yaml").is_err());
    assert_eq!(fs::read_to_string(&toml_path).unwrap(), toml_text);
    assert_eq!(fs::read_to_string(&json_path).unwrap(), json_text);
    let typed: SettingsJson = load_file_typed(&json_path).unwrap();
    assert_eq!(typed.version, 1);
    assert_eq!(typed.window.width, 800);
}

#[cfg(all(feature = "toml", feature = "json"))]
#[derive(Deserialize)]
struct SettingsJson {
    version: u32,
    window: WindowJson,
}
#[cfg(all(feature = "toml", feature = "json"))]
#[derive(Deserialize)]
struct WindowJson {
    width: u32,
}

#[cfg(all(feature = "toml", feature = "json"))]
#[test]
fn typed_config_uses_precedence_resolved_values() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Typed {
        window: Window,
        speed: f64,
    }
    #[derive(Debug, Deserialize, PartialEq)]
    struct Window {
        width: u32,
        title: String,
    }
    let mut config = Config::new();
    config.set_default("window.width", 1280_u32).unwrap();
    config.set_default("window.title", "123").unwrap();
    config.set_default("speed", 1.0).unwrap();
    config.set_file("window.width", 800_u32).unwrap();
    config.set_cli("speed", 4.0).unwrap();
    let typed = TypedConfig::<Typed>::from_config(config).unwrap();
    assert_eq!(typed.value().window.width, 800);
    assert_eq!(typed.value().window.title, "123");
    assert_eq!(typed.value().speed, 4.0);
    assert_eq!(
        typed.config().provenance("window.width"),
        Some(Source::File)
    );
}

#[cfg(all(feature = "storage", feature = "toml", feature = "json"))]
#[test]
fn explicit_atomic_typed_saves_round_trip_and_preserve_on_error() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Settings {
        width: u32,
        names: Vec<String>,
    }
    let dir = tempfile::tempdir().unwrap();
    let value = Settings {
        width: 1280,
        names: vec!["one".into(), "two".into()],
    };
    for extension in ["toml", "json"] {
        let path = dir.path().join(format!("settings.{extension}"));
        save_file_typed(&path, &value).unwrap();
        assert_eq!(load_file_typed::<Settings>(&path).unwrap(), value);
        struct Bad;
        impl serde::Serialize for Bad {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("failed"))
            }
        }
        let old = std::fs::read(&path).unwrap();
        assert!(save_file_typed(&path, &Bad).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), old);
    }
}

#[cfg(all(feature = "content", feature = "toml"))]
mod like {
    use crate::content::{ContentRecord, ContentRegistry, Validator};
    use crate::packs::{Pack, PackLoad, PackStack};
    use serde_json::json;

    #[derive(serde::Deserialize)]
    struct Anything {
        id: String,
        light: Option<i64>,
    }
    impl ContentRecord for Anything {
        fn id(&self) -> &str {
            &self.id
        }
        fn validate(&self, v: &mut Validator) {
            v.check(self.light.is_none_or(|l| l < 16), "light", "too bright");
        }
    }

    fn load(packs: &[&[(&str, &str)]]) -> Result<PackLoad, String> {
        let mut registry = ContentRegistry::new();
        registry.register::<Anything>("blocks");
        let mut stack = PackStack::new();
        for (files, name) in packs.iter().zip(["base", "more", "last"]) {
            let pack = files
                .iter()
                .fold(Pack::new(name), |p, (f, t)| p.with_file(f, t));
            stack.push(pack);
        }
        stack.load(&registry).map_err(|e| e.to_string())
    }

    const BASE: &[(&str, &str)] = &[
        (
            "data/blocks.toml",
            "[[blocks]]\nid = \"stone\"\nlook = { color = \"grey\", rough = 1 }\n\
             [[blocks]]\nid = \"red_lamp\"\nlike = \"lamp\"\nlook.color = \"red\"\n",
        ),
        (
            "data/blocks/lamp.json",
            r#"{"light": 14, "look": {"color": "white", "rough": 0}, "drops": ["lamp"]}"#,
        ),
        (
            "data/blocks/dim_lamp.toml",
            "like = \"red_lamp\"\nlight = 3\nwithout = [\"look.rough\", \"drops\"]\n",
        ),
    ];

    #[test]
    fn a_record_takes_what_it_does_not_say() {
        let load = load(&[BASE]).unwrap();
        assert_eq!(
            load.ids["blocks"].ids(),
            ["stone", "red_lamp", "dim_lamp", "lamp"]
        );
        assert_eq!(
            load.record("blocks", "red_lamp").unwrap(),
            &json!({"id": "red_lamp", "light": 14, "look": {"color": "red", "rough": 0}, "drops": ["lamp"]})
        );
        assert_eq!(
            load.record("blocks", "dim_lamp").unwrap(),
            &json!({"id": "dim_lamp", "light": 3, "look": {"color": "red"}})
        );
    }

    #[test]
    fn a_pack_changes_a_record_and_all_that_are_like_it() {
        let more: &[(&str, &str)] = &[
            (
                "data/blocks/lamp.toml",
                "like = \"lamp\"\nlight = 7\ndrops = [\"glass\"]\nwithout = [\"look.rough\"]\n",
            ),
            (
                "data/blocks/red_lamp.toml",
                "like = \"red_lamp\"\nwithout = [\"drops\"]\n",
            ),
        ];
        let last: &[(&str, &str)] = &[("data/blocks/stone.toml", "light = 1\n")];
        let error = load(&[BASE, more]).unwrap_err();
        // The dim lamp counted on it.
        assert!(
            error.contains("blocks[dim_lamp]") && error.contains("look.rough"),
            "{error}"
        );
        let base = &BASE[..2];
        let load = load(&[base, more, last]).unwrap();
        assert_eq!(load.ids["blocks"].ids(), ["stone", "red_lamp", "lamp"]);
        assert_eq!(
            load.record("blocks", "red_lamp").unwrap(),
            &json!({"id": "red_lamp", "light": 7, "look": {"color": "red"}})
        );
        assert_eq!(load.origin["blocks"]["lamp"], "more");
        // Without `like` it is a new one.
        assert_eq!(
            load.record("blocks", "stone").unwrap(),
            &json!({"id": "stone", "light": 1})
        );
    }

    #[test]
    fn mistakes_say_which_pack_and_record() {
        let says = |file: &str, text: &str, all: &[&str]| {
            let error = load(&[BASE, &[(file, text)]]).unwrap_err();
            for part in all {
                assert!(error.contains(part), "{error}");
            }
        };
        let file = "data/blocks/new.toml";
        says(
            file,
            "like = \"moon\"",
            &["blocks[new]", "`moon`", "pack more"],
        );
        says(
            file,
            "like = \"new\"",
            &["more/data/blocks/new.toml", "no pack below"],
        );
        says(
            file,
            "light = 99",
            &["blocks[new].light", "too bright", "pack more"],
        );
        says(
            file,
            "id = \"old\"",
            &["more/data/blocks/new.toml", "name of the file"],
        );
        says(file, "without = [\"x\"]", &["blocks[new]", "like no other"]);
        says(
            "data/blocks/lamp.toml",
            "like = \"dim_lamp\"",
            &["like each other: "],
        );
    }
}
