//! Requests against a small server in the same process.
use quasar_http::*;
use quasar_tls::{TlsIdentity, TlsStream};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// A server that calls `answer` with the head of each request and closes the
/// connection when that returns. Returns its port.
fn serve(
    identity: Option<TlsIdentity>,
    answer: impl Fn(&str, &mut dyn Stream) + Send + Sync + 'static,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (answer, identity) = (answer.clone(), identity.clone());
            thread::spawn(move || handle(stream.unwrap(), identity, &*answer));
        }
    });
    port
}

fn handle(
    stream: TcpStream,
    identity: Option<TlsIdentity>,
    answer: &dyn Fn(&str, &mut dyn Stream),
) {
    let mut stream: Box<dyn Stream> = match identity {
        Some(identity) => Box::new(TlsStream::accept(stream, &identity).unwrap()),
        None => Box::new(stream),
    };
    let mut head = String::new();
    let mut reader = BufReader::new(&mut stream);
    while !head.ends_with("\r\n\r\n") {
        if reader.read_line(&mut head).unwrap_or(0) == 0 {
            return;
        }
    }
    drop(reader);
    answer(&head, &mut stream);
    let _ = stream.flush();
}

fn ok(stream: &mut dyn Stream, body: &[u8]) {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn quick() -> Http {
    Http::new(HttpConfig {
        connect_timeout: Duration::from_secs(5),
        silence_timeout: Duration::from_millis(300),
        ..Default::default()
    })
}

fn files(folder: &Path) -> usize {
    std::fs::read_dir(folder).unwrap().count()
}

#[test]
fn a_file_appears_once_it_is_complete() {
    let content: Arc<Vec<u8>> = Arc::new((0..500_000u32).map(|i| (i % 251) as u8).collect());
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let sent = content.clone();
    let port = serve(None, move |_, stream| {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", sent.len());
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(&sent[..100_000]).unwrap();
        wait.lock().unwrap().recv().unwrap();
        stream.write_all(&sent[100_000..]).unwrap();
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("packs/a.zip");
    std::fs::create_dir(folder.path().join("packs")).unwrap();
    std::fs::write(&path, "old").unwrap();
    let request = Request::new(format!("http://127.0.0.1:{port}/a.zip"));
    let mut download = Http::default().download(request, &path);
    while download.progress().received < 100_000 {
        assert!(download.poll().is_none());
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(download.progress().total, Some(500_000));
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    go.send(()).unwrap();
    let response = loop {
        if let Some(result) = download.poll() {
            break result.unwrap();
        }
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!((response.size, response.body.len()), (500_000, 0));
    assert!(std::fs::read(&path).unwrap() == *content);
    assert_eq!(files(&folder.path().join("packs")), 1);
    assert!(download.poll().is_none() && !download.is_running());
}

#[test]
fn headers_go_both_ways() {
    let port = serve(None, |head, stream| {
        assert!(head.starts_with("GET /news?lang=en HTTP/1.1\r\n"));
        assert!(head.to_lowercase().contains("\r\nx-game: snake\r\n"));
        let answer = "HTTP/1.1 203 Fine\r\nETag: \"7\"\r\nContent-Length: 5\r\n\r\nhello";
        stream.write_all(answer.as_bytes()).unwrap();
    });
    let url = format!("http://127.0.0.1:{port}/news?lang=en");
    let request = Request::new(url).header("X-Game", "snake");
    let response = Http::default().fetch(request).wait().unwrap();
    assert_eq!(response.status, 203);
    assert_eq!(response.header("ETag"), Some("\"7\""));
    assert_eq!(response.body, b"hello");
}

#[test]
fn what_goes_wrong_is_told_apart_and_leaves_no_file() {
    let port = serve(None, |head, stream| {
        let path = head.split(' ').nth(1).unwrap();
        let _ = match path {
            "/missing" => stream.write_all(b"HTTP/1.1 404 No\r\nContent-Length: 2\r\n\r\nno"),
            "/broken" => stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf"),
            "/chunks" => {
                let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
                let _ = stream.write_all(head);
                // It never ends, and nobody said how much there is.
                while stream.write_all(b"3e8\r\n").is_ok()
                    && stream.write_all(&[b'x'; 1000]).is_ok()
                    && stream.write_all(b"\r\n").is_ok()
                {}
                Ok(())
            }
            "/cut" => stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nhalf\r\n"),
            "/silent" => {
                thread::sleep(Duration::from_secs(1));
                Ok(())
            }
            "/stuck" => {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf");
                thread::sleep(Duration::from_secs(1));
                Ok(())
            }
            "/slow" => {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n");
                for _ in 0..20 {
                    let _ = stream.write_all(b"x");
                    thread::sleep(Duration::from_millis(100));
                }
                Ok(())
            }
            "/loop" => {
                let head = b"HTTP/1.1 302 Go\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n";
                stream.write_all(head)
            }
            _ => {
                ok(stream, b"hello");
                Ok(())
            }
        };
    });
    let folder = tempfile::tempdir().unwrap();
    let http = quick();
    let failed = |path: &str, change: fn(Request) -> Request| {
        let request = change(Request::new(format!("http://127.0.0.1:{port}{path}")));
        let result = http.download(request, folder.path().join("file")).wait();
        assert_eq!(files(folder.path()), 0, "{path}");
        result.unwrap_err()
    };
    use HttpError as E;
    let same = |request| request;
    assert!(matches!(failed("/missing", same), E::Status(404)));
    assert!(matches!(failed("/broken", same), E::Interrupted(_)));
    assert!(matches!(failed("/cut", same), E::Interrupted(_)));
    assert!(matches!(failed("/silent", same), E::TimedOut));
    assert!(matches!(failed("/stuck", same), E::TimedOut));
    assert!(matches!(failed("/loop", same), E::BadRedirect));
    let limited = |r: Request| r.time_limit(Duration::from_millis(500));
    assert!(matches!(failed("/slow", limited), E::TimedOut));
    assert!(matches!(
        failed("/chunks", |r| r.max_size(100_000)),
        E::TooLarge
    ));
    assert!(matches!(failed("/hello", |r| r.max_size(4)), E::TooLarge));
    let wrong = |r: Request| r.checksum(Checksum::Sha256([1; 32]));
    assert!(matches!(failed("/hello", wrong), E::WrongChecksum));
    let header = |r: Request| r.header("bad name", "x");
    assert!(matches!(failed("/hello", header), E::BadRequest(_)));

    let error = |url: &str| http.fetch(Request::new(url)).wait().unwrap_err();
    assert!(matches!(error("no address"), E::BadRequest(_)));
    assert!(matches!(error("file:///etc/passwd"), E::BadRequest(_)));
    // Nobody listens on a port that was just free.
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(matches!(
        error(&format!("http://{free}/")),
        E::Unreachable(_)
    ));

    // A folder is where the file should be.
    std::fs::create_dir(folder.path().join("file")).unwrap();
    let request = Request::new(format!("http://127.0.0.1:{port}/hello"));
    let result = http.download(request, folder.path().join("file")).wait();
    assert!(matches!(result, Err(E::File(_))));
}

#[test]
fn the_right_checksum_is_accepted() {
    let port = serve(None, |_, stream| ok(stream, b"hello"));
    let sha256 = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    let sha1 = "AAF4C61DDCC5E8A2DABEDE0F3B482CD9AEA9434D";
    for hex in [sha256, sha1] {
        let request = Request::new(format!("http://127.0.0.1:{port}/"));
        let request = request.checksum(Checksum::from_hex(hex).unwrap());
        assert_eq!(
            Http::default().fetch(request).wait().unwrap().body,
            b"hello"
        );
    }
    let odd = ["", "zz", &sha1[1..], &"é".repeat(20), &"+1".repeat(20)];
    assert!(odd.iter().all(|text| Checksum::from_hex(text).is_none()));
}

#[test]
fn a_cancelled_file_never_appears() {
    let port = serve(None, |_, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello");
        let _ = stream.flush();
        thread::sleep(Duration::from_millis(100));
        let _ = stream.write_all(b"world");
    });
    let folder = tempfile::tempdir().unwrap();
    for dropped in [true, false] {
        let request = Request::new(format!("http://127.0.0.1:{port}/"));
        let path = folder.path().join("file");
        let mut download = Http::default().download(request, &path);
        while download.progress().received == 0 {
            thread::sleep(Duration::from_millis(1));
        }
        if dropped {
            drop(download);
        } else {
            download.cancel();
            assert!(matches!(download.poll(), Some(Err(HttpError::Cancelled))));
        }
        let started = Instant::now();
        while files(folder.path()) > 0 {
            assert!(started.elapsed() < Duration::from_secs(10));
            assert!(!path.exists());
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn https_checks_the_server_and_stays_https() {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let (certificate, key) = (made.cert.pem(), made.signing_key.serialize_pem());
    let identity = TlsIdentity::from_pem(certificate.as_bytes(), key.as_bytes()).unwrap();
    let unsafe_port = serve(None, |_, stream| ok(stream, b"unsafe"));
    let port = serve(Some(identity), move |head, stream| {
        if head.starts_with("GET /away") {
            let to = format!("http://localhost:{unsafe_port}/");
            let head = format!("HTTP/1.1 302 Go\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n");
            stream.write_all(head.as_bytes()).unwrap();
        } else {
            ok(stream, b"safe");
        }
    });
    let trust = Trust::Only(Certificates::from_pem(certificate.as_bytes()).unwrap());
    let own = Http::new(HttpConfig {
        trust,
        ..Default::default()
    });
    let get = |http: &Http, url: String| http.fetch(Request::new(url)).wait();
    let safe = get(&own, format!("https://localhost:{port}/")).unwrap();
    assert_eq!(safe.body, b"safe");
    let away = get(&own, format!("HTTPS://localhost:{port}/away"));
    assert!(matches!(away, Err(HttpError::BadRedirect)), "{away:?}");
    let other_name = get(&own, format!("https://127.0.0.1:{port}/"));
    assert!(
        matches!(other_name, Err(HttpError::NotSecure(_))),
        "{other_name:?}"
    );
    let stranger = get(&Http::default(), format!("https://localhost:{port}/"));
    assert!(
        matches!(stranger, Err(HttpError::NotSecure(_))),
        "{stranger:?}"
    );

    // It answers without TLS.
    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = plain.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut stream, _) = plain.accept().unwrap();
        let _ = stream.read(&mut [0; 10_000]);
        ok(&mut stream, b"unsafe");
    });
    let no_tls = get(&own, format!("https://localhost:{port}/"));
    assert!(matches!(no_tls, Err(HttpError::NotSecure(_))), "{no_tls:?}");
}

#[test]
fn passwords_are_not_printed() {
    let request = Request::new("https://a.test/").header("Authorization", "swordfish");
    let text = format!("{request:?}");
    assert!(text.contains("Authorization") && !text.contains("swordfish"));
}
