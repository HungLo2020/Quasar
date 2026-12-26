//! Encrypted connections over streams in memory that take and give a few
//! bytes at a time.
use quasar_tls::{Certificates, TlsClient, TlsIdentity, TlsStream, Trust};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::rc::Rc;

/// One direction. `room` is how much it holds.
struct Pipe {
    bytes: VecDeque<u8>,
    room: usize,
    ended: bool,
}

struct End {
    from: Rc<RefCell<Pipe>>,
    to: Rc<RefCell<Pipe>>,
}

fn pair(room: usize) -> (End, End) {
    let pipe = || {
        let bytes = VecDeque::new();
        let ended = false;
        Rc::new(RefCell::new(Pipe { bytes, room, ended }))
    };
    let (a, b) = (pipe(), pipe());
    let first = End {
        from: a.clone(),
        to: b.clone(),
    };
    (first, End { from: b, to: a })
}

impl Read for End {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut pipe = self.from.borrow_mut();
        if pipe.bytes.is_empty() && !pipe.ended {
            return Err(ErrorKind::WouldBlock.into());
        }
        pipe.bytes.read(buf)
    }
}

impl Write for End {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut pipe = self.to.borrow_mut();
        let n = buf.len().min(pipe.room - pipe.bytes.len());
        if n == 0 {
            return Err(ErrorKind::WouldBlock.into());
        }
        pipe.bytes.extend(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.to.borrow_mut().ended = true;
    }
}

struct Made {
    identity: TlsIdentity,
    certificate: Certificates,
}

fn made_for(name: &str) -> Made {
    let made = rcgen::generate_simple_self_signed([name.to_owned()]).unwrap();
    let (certificate, key) = (made.cert.pem(), made.signing_key.serialize_pem());
    Made {
        identity: TlsIdentity::from_pem(certificate.as_bytes(), key.as_bytes()).unwrap(),
        certificate: Certificates::from_pem(certificate.as_bytes()).unwrap(),
    }
}

fn streams(room: usize) -> (TlsStream<End>, TlsStream<End>) {
    let made = made_for("game.test");
    let client = TlsClient::new(&Trust::Only(made.certificate)).unwrap();
    let (a, b) = pair(room);
    let client = TlsStream::connect(a, "game.test", &client).unwrap();
    (client, TlsStream::accept(b, &made.identity).unwrap())
}

/// Everything that can be read now. An error other than having to wait is
/// returned.
fn read(stream: &mut TlsStream<End>, into: &mut Vec<u8>) -> io::Result<bool> {
    let mut buf = [0; 100];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => return Ok(true),
            Ok(n) => into.extend(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
            Err(e) => return Err(e),
        }
    }
}

#[test]
fn much_arrives_through_a_narrow_stream_both_ways() {
    let (mut client, mut server) = streams(700);
    let sent: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let (mut at_client, mut at_server) = (vec![], vec![]);
    let (mut from_client, mut from_server) = (&sent[..], &sent[..]);
    for _ in 0..100_000 {
        for (stream, left, got) in [
            (&mut client, &mut from_client, &mut at_client),
            (&mut server, &mut from_server, &mut at_server),
        ] {
            match stream.write(left) {
                Ok(n) => *left = &left[n..],
                Err(e) => assert_eq!(e.kind(), ErrorKind::WouldBlock),
            }
            let _ = stream.flush();
            assert!(!read(stream, got).unwrap());
        }
        if at_client.len() == sent.len() && at_server.len() == sent.len() {
            break;
        }
    }
    assert!(at_client == sent && at_server == sent);
    assert!(!client.is_handshaking() && !client.has_input());
}

#[test]
fn a_clean_end_differs_from_a_cut() {
    for clean in [true, false] {
        let (mut client, mut server) = streams(100_000);
        client.write_all(b"hello").unwrap();
        let mut got = vec![];
        for _ in 0..4 {
            read(&mut server, &mut got).unwrap();
            read(&mut client, &mut vec![]).unwrap();
        }
        assert_eq!(got, b"hello");
        if clean {
            client.finish();
        }
        client.flush().unwrap();
        drop(client);
        match read(&mut server, &mut got) {
            Ok(ended) => assert!(clean && ended),
            Err(e) => assert!(!clean && e.kind() == ErrorKind::UnexpectedEof),
        }
    }
}

#[test]
fn a_wrong_certificate_gets_nothing() {
    let (right, other) = (made_for("game.test"), made_for("game.test"));
    // Signed by somebody else, and for another name.
    let cases = [("game.test", &other), ("other.test", &right)];
    for (name, trusted) in cases {
        let trust = Trust::Only(trusted.certificate.clone());
        let client = TlsClient::new(&trust).unwrap();
        let (a, b) = pair(100_000);
        let mut client = TlsStream::connect(a, name, &client).unwrap();
        let mut server = TlsStream::accept(b, &right.identity).unwrap();
        client.write_all(b"secret").unwrap();
        let mut got = vec![];
        let mut refused = None;
        for _ in 0..4 {
            let _ = read(&mut server, &mut got);
            refused = refused.or(read(&mut client, &mut vec![]).err());
        }
        assert_eq!(refused.unwrap().kind(), ErrorKind::InvalidData);
        assert!(got.is_empty());
    }
}

#[test]
fn nonsense_and_a_lost_connection_end_the_handshake() {
    let (mut plain, server) = pair(100_000);
    let mut server = TlsStream::accept(server, &made_for("game.test").identity).unwrap();
    plain.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    assert!(read(&mut server, &mut vec![]).is_err());

    let (mut client, server) = streams(100_000);
    drop(server);
    let much = vec![0; 1 << 20];
    assert!(client.write_all(&much).is_err());
}

#[test]
fn what_is_not_a_certificate_is_an_error() {
    assert!(Certificates::from_pem(b"nothing here").is_err());
    let made = rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap();
    let other = rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap();
    let (certificate, key) = (made.cert.pem(), other.signing_key.serialize_pem());
    assert!(TlsIdentity::from_pem(certificate.as_bytes(), b"no key").is_err());
    assert!(TlsIdentity::from_pem(certificate.as_bytes(), key.as_bytes()).is_err());
}
