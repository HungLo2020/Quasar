use quasar_runtime::prelude::*;
use quasar_tools::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

#[test]
fn cvars_types_flags_and_overrides() {
    let mut c = Cvars::default();
    c.register("fov", 70, CvarFlags::ARCHIVE, "Field of view")
        .register("god", false, CvarFlags::CHEAT, "No damage")
        .register("build", "dev", CvarFlags::READ_ONLY, "Build name")
        .register("scale", 1.0, CvarFlags::NONE, "Scale");
    c.set("fov", "90").unwrap();
    assert_eq!(c.int("fov"), Some(90));
    assert_eq!(
        c.set("fov", "wide"),
        Err(CvarError::Type {
            name: "fov".into(),
            expected: "int"
        })
    );
    assert_eq!(c.set("god", "1"), Err(CvarError::Cheat("god".into())));
    c.set("sv_cheats", "on").unwrap();
    c.set("god", "1").unwrap();
    assert!(c.bool("god"));
    assert!(matches!(c.set("build", "x"), Err(CvarError::ReadOnly(_))));
    let errs = c.apply_args(&[
        "game",
        "+set",
        "build",
        "release",
        "--cvar",
        "scale=2.5",
        "+set",
        "nope",
        "1",
    ]);
    assert_eq!(c.string("build").as_deref(), Some("release"));
    assert_eq!(c.float("scale"), Some(2.5));
    assert_eq!(errs, vec![CvarError::Unknown("nope".into())]);
    assert_eq!(
        c.apply_args(&["--cvar", "scale", "+set", "fov"]),
        [
            CvarError::NoValue("scale".into()),
            CvarError::NoValue("fov".into())
        ]
    );
    assert_eq!(c.reset("build"), Err(CvarError::ReadOnly("build".into())));
    c.reset("fov").unwrap();
    assert_eq!(c.int("fov"), Some(70));
    // Cargo sets CARGO_PKG_NAME for every test.
    c.register("pkg_name", "", CvarFlags::NONE, "Package");
    assert!(c.apply_env("CARGO_").is_empty());
    assert_eq!(c.string("pkg_name").as_deref(), Some("quasar-tools"));
}

#[test]
fn queries_registered_before_the_remote_control_answer() {
    let mut app = App::new();
    app.add_remote_query("early", |_, _| Ok(json!("here")))
        .add_plugins(RemoteControlPlugin::default());
    let line = json!({"cmd": "query", "name": "early"}).to_string();
    let answer: Value =
        serde_json::from_str(&RemoteControl::handle_now(app.world_mut(), &line)).unwrap();
    assert_eq!(answer["result"], "here", "{answer}");
}

#[test]
fn a_cvar_set_from_outside_takes_quotes_as_text() {
    let mut app = App::new();
    app.add_plugins(ToolsPlugin)
        .add_cvar("motd", "", CvarFlags::NONE, "Message of the day");
    let text = r#"say "hi"; quit"#;
    let line = json!({"cmd": "set", "name": "motd", "value": text}).to_string();
    RemoteControl::handle_now(app.world_mut(), &line);
    let cvars = app.world().resource::<Cvars>();
    assert_eq!(cvars.string("motd").as_deref(), Some(text));
    assert_eq!(app.exit_requested(), None);
}

/// What a browser sends when a web page posts to the address.
#[test]
fn a_web_request_runs_nothing() {
    let mut remote = RemoteControl::default();
    let address = remote.listen("127.0.0.1:0").unwrap();
    let mut stream = TcpStream::connect(address).unwrap();
    let body = r#"{"cmd":"quit"}"#;
    // In one piece: the connection ends after the first line.
    let request = format!("POST / HTTP/1.1\r\nHost: x\r\n\r\n{body}\n");
    stream.write_all(request.as_bytes()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    // One error, then the end of the connection.
    let mut lines = BufReader::new(stream).lines();
    assert!(lines.next().unwrap().unwrap().contains("invalid JSON"));
    assert!(!matches!(lines.next(), Some(Ok(_))));

    let mut app = App::new();
    app.add_plugins(ToolsPlugin).insert_resource(remote);
    remote::serve_requests(app.world_mut());
    assert_eq!(app.exit_requested(), None);
}

#[test]
fn console_lines_commands_and_change_messages() {
    let mut app = App::new();
    app.add_plugins(ToolsPlugin)
        .add_cvar("fov", 70, CvarFlags::NONE, "Field of view")
        .add_console_command("add", "add a b", |_, a| {
            let s: i64 = a
                .iter()
                .map(|x| x.parse::<i64>().map_err(|e| e.to_string()))
                .sum::<Result<_, _>>()?;
            Ok(s.to_string())
        })
        .init_resource::<Seen>()
        .add_systems(
            Frame,
            |mut r: MessageReader<CvarChanged>, mut seen: ResMut<Seen>| {
                seen.0
                    .extend(r.read().map(|m| format!("{}={}", m.name, m.value)));
            },
        );
    app.world_mut()
        .resource_mut::<Console>()
        .exec("fov 95; add 2 3 \"4\"; fov; bogus; echo \"a b\"");
    app.frame(Duration::ZERO);
    let log = app.world().resource::<Console>().log().to_vec();
    assert!(log.contains(&"9".to_string()), "{log:?}");
    assert!(log.contains(&"fov = 95".to_string()), "{log:?}");
    assert!(log.contains(&"a b".to_string()), "{log:?}");
    assert!(
        log.iter()
            .any(|l| l.contains("unknown command or cvar 'bogus'"))
    );
    assert_eq!(app.world().resource::<Seen>().0, vec!["fov=95"]);
    let completions = app
        .world()
        .resource::<ConsoleCommands>()
        .complete(app.world().get_resource::<Cvars>(), "f");
    assert_eq!(completions, vec!["fov", "freeze"]);
}

#[derive(Resource, Default)]
struct Seen(Vec<String>);

#[derive(Component)]
struct Score(i64);

#[test]
fn remote_control_drives_a_headless_app_over_a_socket() {
    let mut app = App::new();
    app.add_plugins(RemoteControlPlugin {
        listen: Some("127.0.0.1:0".into()),
        stdio: false,
    })
    .add_cvar("speed", 1, CvarFlags::NONE, "Units per tick")
    .add_systems(Startup, |mut c: Commands| {
        c.spawn(Score(0));
    })
    .add_systems(FixedTick, |cvars: Res<Cvars>, mut q: Query<&mut Score>| {
        for mut s in &mut q {
            s.0 += cvars.int("speed").unwrap();
        }
    })
    .add_remote_query("score", |w, _| {
        let mut q = w.query::<&Score>();
        Ok(json!(q.iter(w).map(|s| s.0).sum::<i64>()))
    });
    app.world_mut().resource_mut::<Clock>().freeze();
    let addr = app
        .world()
        .resource::<RemoteControl>()
        .local_addr()
        .unwrap();

    let client = std::thread::spawn(move || {
        let stream = TcpStream::connect(addr).unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut call = |req: Value| -> Value {
            writeln!(writer, "{req}").unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        };
        assert_eq!(call(json!({"id": 1, "cmd": "ping"}))["result"], "pong");
        assert_eq!(
            call(json!({"id": 2, "cmd": "set", "name": "speed", "value": 5}))["ok"],
            true
        );
        let stepped = call(json!({"id": 3, "cmd": "step", "ticks": 10}));
        assert_eq!(stepped["id"], 3);
        assert_eq!(stepped["result"]["tick"], 10);
        assert_eq!(
            call(json!({"id": 4, "cmd": "query", "name": "score"}))["result"],
            50
        );
        assert_eq!(call(json!({"cmd": "get", "name": "speed"}))["result"], 5);
        let bad = call(json!({"cmd": "set", "name": "speed", "value": "fast"}));
        assert_eq!(bad["ok"], false);
        let exec = call(json!({"cmd": "exec", "line": "tick"}));
        assert!(
            exec["result"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("tick 10")
        );
        assert_eq!(call(json!({"cmd": "entities"}))["result"]["count"], 1);
        assert_eq!(call(json!({"cmd": "quit", "code": 4}))["ok"], true);
    });
    let mut frames = 0;
    while app.exit_requested().is_none() {
        app.frame(Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(1));
        frames += 1;
        assert!(frames < 20_000, "remote session did not finish");
    }
    client.join().unwrap();
    assert_eq!(app.exit_requested(), Some(4));
    assert_eq!(
        app.world().resource::<Clock>().tick(),
        10,
        "frozen except for the step"
    );
}

#[test]
fn handle_now_answers_in_process() {
    let mut app = App::new();
    app.add_plugins(ToolsPlugin);
    let out = RemoteControl::handle_now(app.world_mut(), r#"{"id":"a","cmd":"tick"}"#);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["id"], "a");
    assert_eq!(v["result"]["tick"], 0);
    let bad: Value =
        serde_json::from_str(&RemoteControl::handle_now(app.world_mut(), "{")).unwrap();
    assert_eq!(bad["ok"], false);
}

/// `input` plays the game as a keyboard would: a tap is one press, a held
/// key stays held until its release.
#[test]
fn remote_input_plays_the_game() {
    use quasar_input::Key;
    use quasar_runtime::Input;
    #[derive(Resource, Default)]
    struct Seen {
        jumps: u32,
        walked: u32,
    }
    let mut app = App::new();
    app.add_plugins(ToolsPlugin)
        .init_resource::<Seen>()
        .add_systems(FixedTick, |input: Res<Input>, mut seen: ResMut<Seen>| {
            seen.jumps += u32::from(input.0.pressed(Key::Space));
            seen.walked += u32::from(input.0.held(Key::KeyD));
        });
    let mut send = |events: Value| -> Value {
        let line = json!({"cmd": "input", "events": events}).to_string();
        let out = RemoteControl::handle_now(app.world_mut(), &line);
        for _ in 0..3 {
            quasar_runtime::VirtualInput::fill(app.world_mut());
            app.frame(Duration::from_millis(50));
        }
        serde_json::from_str(&out).unwrap()
    };
    assert_eq!(send(json!(["tap Space", "press KeyD"]))["ok"], true);
    assert_eq!(send(json!(["release KeyD"]))["ok"], true);
    let bad = send(json!(["wiggle KeyD"]));
    assert_eq!(bad["ok"], false);
    let seen = app.world().resource::<Seen>();
    assert_eq!((seen.jumps, seen.walked), (1, 3));
}

#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Menu,
    Playing,
    Paused,
}

#[test]
fn states_are_shown_and_changed_from_outside() {
    let mut app = App::new();
    app.add_plugins(ToolsPlugin).init_state(Screen::Menu);
    app.update();
    let ask = |app: &mut App, line: Value| -> Value {
        let answer = RemoteControl::handle_now(app.world_mut(), &line.to_string());
        serde_json::from_str(&answer).unwrap()
    };
    let before = ask(&mut app, json!({"cmd": "states"}));
    assert_eq!(
        before["result"],
        json!([{"kind": "Screen", "now": ["Menu"], "all": ["Menu", "Playing", "Paused"]}])
    );
    ask(&mut app, json!({"cmd": "state", "set": "Playing"}));
    app.update();
    ask(
        &mut app,
        json!({"cmd": "exec", "line": "state push Paused"}),
    );
    app.update();
    let now = app.world().resource::<State<Screen>>();
    assert_eq!(now.stack(), [Screen::Playing, Screen::Paused]);
    let shown = ask(&mut app, json!({"cmd": "exec", "line": "state"}));
    assert_eq!(shown["result"][0]["text"], "Screen: Playing, Paused");
    let wrong = ask(&mut app, json!({"cmd": "state", "set": "Lunch"}));
    assert_eq!(wrong["ok"], false);
}
