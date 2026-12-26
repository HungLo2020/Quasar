//! Byte streams over TLS, on real sockets.
use quasar_replicate::tls::{Certificates, TlsClient, TlsIdentity, TlsStream, Trust};
use quasar_replicate::*;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

type Server = StreamServer<TlsListener<TcpListener>, ()>;

const LONG: Duration = Duration::from_secs(20);

fn framing() -> LengthPrefixed {
    LengthPrefixed::u32_le(4 << 20)
}

fn made() -> (TlsIdentity, TlsClient) {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let (certificate, key) = (made.cert.pem(), made.signing_key.serialize_pem());
    let identity = TlsIdentity::from_pem(certificate.as_bytes(), key.as_bytes()).unwrap();
    let trust = Trust::Only(Certificates::from_pem(certificate.as_bytes()).unwrap());
    (identity, TlsClient::new(&trust).unwrap())
}

fn server(identity: TlsIdentity) -> (Server, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let listener = TlsListener::new(listener, identity);
    let server = StreamServer::new(listener, StreamConfig::default(), framing, ());
    (server, addr)
}

fn connect(addr: SocketAddr, client: &TlsClient) -> StreamConnection<TlsStream<TcpStream>, ()> {
    let stream = connect_tcp(addr, LONG).unwrap();
    let stream = TlsStream::connect(stream, "localhost", client).unwrap();
    StreamConnection::new(stream, framing(), ())
}

/// Serves until `done`, sleeping in between. Returns how often it woke.
fn serve(server: &mut Server, mut done: impl FnMut(&mut Server) -> bool) -> usize {
    let started = Instant::now();
    let mut wakes = 0;
    loop {
        server.update(started.elapsed().as_millis() as u64).unwrap();
        if done(server) {
            return wakes;
        }
        assert!(started.elapsed() < LONG, "took too long");
        server.wait(Some(Duration::from_millis(500))).unwrap();
        wakes += 1;
    }
}

#[test]
fn packets_of_any_size_go_both_ways_while_both_ends_sleep() {
    let (identity, client) = made();
    let (mut server, addr) = server(identity);
    let driver = StreamDriver::spawn(connect(addr, &client), DriverConfig::default()).unwrap();
    let large: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    driver.send(b"hello".to_vec()).unwrap();
    driver.send(large.clone()).unwrap();
    let mut got = 0;
    serve(&mut server, |server| {
        while let Some((id, (), packet)) = server.receive() {
            server.send(id, &packet).unwrap();
            got += 1;
        }
        server.update(0).unwrap();
        got == 2 && driver.stats().packets_received == 2
    });
    assert_eq!(driver.next_packet().unwrap().1, b"hello");
    assert!(driver.next_packet().unwrap().1 == large);
}

#[test]
fn a_quiet_connection_wakes_nobody() {
    let (identity, client) = made();
    let (mut server, addr) = server(identity);
    let driver = StreamDriver::spawn(connect(addr, &client), DriverConfig::default()).unwrap();
    driver.send(b"hello".to_vec()).unwrap();
    serve(&mut server, |server| server.receive().is_some());
    // Somebody who connects and says nothing, with something to send there.
    let _silent = TcpStream::connect(addr).unwrap();
    serve(&mut server, |server| server.connections().len() == 2);
    let silent = server.connections()[1];
    server.send(silent, &[0; 1 << 20]).unwrap();
    let mut updates = 0;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(1) {
        server.update(0).unwrap();
        server.wait(Some(Duration::from_millis(500))).unwrap();
        updates += 1;
    }
    assert!(updates < 8, "woke {updates} times");
}

#[test]
fn the_last_packet_arrives_before_the_end() {
    let (identity, client) = made();
    let (mut server, addr) = server(identity);
    let mut conn = Some(connect(addr, &client));
    conn.as_mut().unwrap().send(b"hello").unwrap();
    let config = StreamConfig::default();
    let last = vec![7; 2_000_000];
    let mut got = None;
    let mut reason = None;
    serve(&mut server, |server| {
        if let Some((id, ..)) = server.receive() {
            server.send(id, &last).unwrap();
            server.disconnect(id, "over");
        }
        // It reads slowly, and leaves once it knows that nothing is missing.
        if let Some(client) = &mut conn {
            client.update(0, &config);
            got = got.take().or(client.next_packet());
            reason = client.closed().map(str::to_owned);
        }
        if reason.is_some() {
            conn = None;
        }
        conn.is_none() && server.closing() == 0
    });
    assert!(got.unwrap().1 == last);
    assert_eq!(reason.unwrap(), "connection closed");
}

#[test]
fn a_client_without_tls_or_trust_gets_no_further() {
    let (identity, _) = made();
    let (_, stranger) = made();
    let (mut server, addr) = server(identity);
    let mut plain = TcpStream::connect(addr).unwrap();
    plain.write_all(b"\x05\0\0\0hello, no TLS here").unwrap();
    let mut conn = connect(addr, &stranger);
    conn.send(b"hello").unwrap();
    let mut gone = 0;
    serve(&mut server, |server| {
        assert!(server.receive().is_none());
        conn.update(0, &StreamConfig::default());
        let events = server.take_events();
        gone += events
            .iter()
            .filter(|e| matches!(e, StreamEvent::Disconnected(..)))
            .count();
        gone == 2
    });
    assert!(conn.closed().unwrap().contains("certificate"));
    // An alert at most.
    plain.set_read_timeout(Some(LONG)).unwrap();
    let mut answer = vec![];
    let _ = plain.read_to_end(&mut answer);
    assert!(answer.len() < 20);
}
