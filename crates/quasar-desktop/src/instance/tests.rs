use super::*;
use std::sync::mpsc::channel;

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("qi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn launch(files: &[&str]) -> Launch {
    Launch {
        arguments: files.iter().map(OsString::from).collect(),
        folder: "/home/someone".into(),
        token: Some("click-7".into()),
    }
}

fn first(folder: &Folder) -> SingleInstance {
    match SingleInstance::claim_in(&folder.0, &launch(&[])).unwrap() {
        Claim::First(instance) => instance,
        Claim::HandedOver => panic!("something else is running"),
    }
}

#[test]
fn a_second_launch_hands_over_and_the_first_is_told() {
    let folder = Folder::new("second");
    let running = first(&folder);
    let (send, told) = channel();
    running.on_launch(move || send.send(()).unwrap());
    let second = launch(&["a b.txt", "", "--line=3", "\u{e9}"]);
    let claim = SingleInstance::claim_in(&folder.0, &second).unwrap();
    assert!(matches!(claim, Claim::HandedOver));
    told.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(running.launches(), std::slice::from_ref(&second));
    assert!(running.launches().is_empty());
    assert_eq!(second.path("a b.txt"), Path::new("/home/someone/a b.txt"));
    // Closing it makes room for the next.
    drop(running);
    drop(first(&folder));
}

#[test]
fn launches_at_the_same_moment_leave_one_running() {
    let folder = Folder::new("race");
    let claims: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..16)
            .map(|n| {
                let folder = &folder.0;
                scope.spawn(move || {
                    SingleInstance::claim_in(folder, &launch(&[&n.to_string()])).unwrap()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let running: Vec<_> = claims
        .iter()
        .filter_map(|claim| match claim {
            Claim::First(instance) => Some(instance),
            Claim::HandedOver => None,
        })
        .collect();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].launches().len(), 15);
}

#[test]
fn nonsense_and_overflow_do_not_stop_it() {
    let folder = Folder::new("nonsense");
    let running = first(&folder);
    for message in [&b"\x05\0\0\0\0\0\0\0hello"[..], &[0xff; 40], b""] {
        let mut stream = wire::connect(&folder.0).unwrap();
        let _ = stream.write_all(message);
    }
    for _ in 0..MOST_WAITING {
        let stream = wire::connect(&folder.0).unwrap();
        hand_over(stream, &launch(&["x"])).unwrap();
    }
    let stream = wire::connect(&folder.0).unwrap();
    assert!(hand_over(stream, &launch(&["x"])).is_err());
    assert_eq!(running.launches().len(), MOST_WAITING);
    let stream = wire::connect(&folder.0).unwrap();
    hand_over(stream, &launch(&["x"])).unwrap();
    let long = "x".repeat(LONGEST);
    assert!(launch(&[&long]).write().is_err());
}

#[test]
fn a_program_name_is_not_a_path() {
    for id in ["", "../x", "a/b", ".hidden", "a b"] {
        let error = SingleInstance::claim(id, &launch(&[])).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{id}");
    }
}

/// The way Windows does it, tried here because it needs nothing of Windows.
#[test]
fn loopback_serves_only_those_who_know_the_secret() {
    let folder = Folder::new("loopback");
    let (send, served) = channel();
    let mut stop = loopback::listen(&folder.0, move |mut stream| {
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        send.send(said).unwrap();
    })
    .unwrap();
    let address = std::fs::read_to_string(folder.0.join("address")).unwrap();
    let port: u16 = address.split(' ').next().unwrap().parse().unwrap();
    let mut stranger = loopback::Stream::connect(("127.0.0.1", port)).unwrap();
    stranger.write_all(&[b'0'; 40]).unwrap();
    drop(stranger);
    let mut friend = loopback::connect(&folder.0).unwrap();
    friend.write_all(b"hello").unwrap();
    drop(friend);
    assert_eq!(
        served.recv_timeout(Duration::from_secs(5)).unwrap(),
        "hello"
    );
    stop.stop();
    assert!(served.try_recv().is_err());
    assert!(loopback::connect(&folder.0).is_err());
}
