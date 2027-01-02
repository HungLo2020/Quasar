//! Waiting for connections, and connections on their own thread (#263).
use quasar_replicate::*;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const SECOND: Duration = Duration::from_secs(1);
const LONG: Duration = Duration::from_secs(20);

fn framing() -> LengthPrefixed {
    LengthPrefixed::varint(5, 1 << 20)
}

fn tcp_pair() -> (TcpStream, TcpStream) {
    let mut listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ours = connect_tcp(listener.local_addr().unwrap(), LONG).unwrap();
    loop {
        if let Some((theirs, _)) = StreamListener::accept(&mut listener).unwrap() {
            return (ours, theirs);
        }
        std::thread::yield_now();
    }
}

fn config() -> StreamConfig {
    StreamConfig {
        idle_timeout_ms: None,
        ..StreamConfig::default()
    }
}

fn driver_config() -> DriverConfig {
    DriverConfig {
        stream: config(),
        ..DriverConfig::default()
    }
}

fn connection<S: ByteStream>(stream: S) -> StreamConnection<S, u8> {
    StreamConnection::new(stream, framing(), 0)
}

/// Everything until the connection closes, and why it did.
fn drain<C, P>(driver: &StreamDriver<C, P>) -> (Vec<(u8, P)>, String)
where
    C: Connection<Stage = u8>,
    P: Send + 'static,
{
    let mut packets = Vec::new();
    let end = Instant::now() + LONG;
    loop {
        while let Some(packet) = driver.next_packet() {
            packets.push(packet);
        }
        if let Some(reason) = driver.closed() {
            return (packets, reason);
        }
        assert!(Instant::now() < end, "still open");
        driver.wait(SECOND);
    }
}

fn next<C: Connection<Stage = u8>>(driver: &StreamDriver<C>) -> (u8, Vec<u8>) {
    let end = Instant::now() + LONG;
    loop {
        if let Some(packet) = driver.next_packet() {
            return packet;
        }
        assert!(Instant::now() < end && driver.is_open(), "no packet");
        driver.wait(SECOND);
    }
}

/// What a wait has to do, on any kind of stream.
fn waits<S: WaitStream + 'static>(ours: S, theirs: S) {
    let (mut ours, mut theirs) = (connection(ours), connection(theirs));
    let config = config();
    // A stream may end its first wait for nothing.
    ours.wait(&config, Some(Duration::ZERO)).unwrap();
    let start = Instant::now();
    let woken = ours.wait(&config, Some(Duration::from_millis(30))).unwrap();
    assert_eq!(woken, Woken::Timeout);
    assert!(start.elapsed() >= Duration::from_millis(30));

    // Data ends it, again and again until it is read.
    theirs.send(b"hello").unwrap();
    theirs.flush(0);
    for _ in 0..3 {
        assert_eq!(ours.wait(&config, Some(LONG)).unwrap(), Woken::Ready);
    }
    ours.update(0, &config);
    assert_eq!(ours.next_packet(), Some((0, b"hello".to_vec())));
    ours.wait(&config, Some(Duration::ZERO)).unwrap();
    let woken = ours.wait(&config, Some(Duration::from_millis(5))).unwrap();
    assert_eq!(woken, Woken::Timeout);

    // A full read buffer asks for nothing more.
    theirs.send(&[1; 100]).unwrap();
    theirs.flush(0);
    assert_eq!(ours.wait(&config, Some(LONG)).unwrap(), Woken::Ready);
    ours.update(0, &config);
    theirs.send(&[2; 100]).unwrap();
    theirs.flush(0);
    let full = StreamConfig {
        max_read_buffer: 50,
        ..config.clone()
    };
    ours.wait(&full, Some(Duration::ZERO)).unwrap();
    let woken = ours.wait(&full, Some(Duration::from_millis(5))).unwrap();
    assert_eq!(woken, Woken::Timeout);
    assert_eq!(ours.wait(&config, Some(LONG)).unwrap(), Woken::Ready);
    ours.update(0, &config);

    // Wakes before the wait count, as one; so do those from other threads.
    let waker = ours.waker().unwrap();
    waker.wake();
    waker.wake();
    loop {
        // A stream may have something to tell first.
        match ours.wait(&config, Some(LONG)).unwrap() {
            Woken::Waker => break,
            other => assert_eq!(other, Woken::Ready),
        }
    }
    let woken = ours.wait(&config, Some(Duration::from_millis(5))).unwrap();
    assert_eq!(woken, Woken::Timeout);
    let other = waker.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        other.wake();
    });
    assert_eq!(ours.wait(&config, None).unwrap(), Woken::Waker);
    thread.join().unwrap();

    // So does the other end's close, and a closed connection never sleeps.
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        drop(theirs);
    });
    assert_eq!(ours.wait(&config, Some(LONG)).unwrap(), Woken::Ready);
    thread.join().unwrap();
    ours.update(0, &config);
    assert!(!ours.is_open());
    assert_eq!(ours.wait(&config, None).unwrap(), Woken::Ready);
    drop(ours);
    waker.wake();
}

#[test]
fn a_tcp_connection_can_be_waited_for() {
    let (ours, theirs) = tcp_pair();
    waits(ours, theirs);
}

#[test]
fn a_memory_connection_can_be_waited_for() {
    let (ours, theirs) = memory_stream_pair();
    waits(ours, theirs);
}

#[test]
fn a_blocked_write_ends_the_wait_once_it_fits() {
    let (ours, theirs) = tcp_pair();
    let (mut ours, mut theirs) = (connection(ours), connection(theirs));
    let config = config();
    let mut sent = 0;
    while ours.flush(0) {
        ours.send(&[7; 100_000]).unwrap();
        sent += 1;
    }
    let woken = ours.wait(&config, Some(Duration::from_millis(20))).unwrap();
    assert_eq!(woken, Woken::Timeout, "no room yet");
    let thread = std::thread::spawn(move || {
        let mut got = 0;
        while got < sent {
            theirs.wait(&StreamConfig::default(), Some(LONG)).unwrap();
            theirs.update(0, &StreamConfig::default());
            while theirs.next_packet().is_some() {
                got += 1;
            }
        }
    });
    while !ours.flush(0) {
        assert_eq!(ours.wait(&config, Some(LONG)).unwrap(), Woken::Ready);
    }
    thread.join().unwrap();
}

#[test]
fn packet_links_can_be_waited_for() {
    let (mut a, mut b) = packet_link_pair(0u8, PacketLinkConfig::default());
    let short = Some(Duration::from_millis(5));
    assert_eq!(b.wait(short).unwrap(), Woken::Timeout);
    // Held packets are not on their way.
    a.send_buffered(b"one").unwrap();
    assert_eq!(b.wait(short).unwrap(), Woken::Timeout);
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        a.mark_flush();
        a
    });
    assert_eq!(b.wait(Some(LONG)).unwrap(), Woken::Ready);
    assert_eq!(b.next_packet(), Some((0, b"one".to_vec())));
    let mut a = thread.join().unwrap();

    // Simulated latency counts, on this end's clock.
    a.set_latency(PacketLinkConfig {
        latency_ms: 40,
        ..PacketLinkConfig::default()
    });
    a.send(b"two").unwrap();
    assert_eq!(b.wait(short).unwrap(), Woken::Timeout);
    let start = Instant::now();
    assert_eq!(b.wait(Some(LONG)).unwrap(), Woken::Ready);
    assert!(start.elapsed() >= Duration::from_millis(40));
    b.update(40);
    assert_eq!(b.next_packet(), Some((0, b"two".to_vec())));

    let waker = b.waker();
    waker.wake();
    assert_eq!(b.wait(None).unwrap(), Woken::Waker);
    assert_eq!(b.wait(short).unwrap(), Woken::Timeout);
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        drop(a);
    });
    assert_eq!(b.wait(None).unwrap(), Woken::Ready);
    assert!(!b.is_open());
    assert_eq!(b.wait(None).unwrap(), Woken::Ready);
    thread.join().unwrap();
}

/// Counts how often a connection looks for data.
struct Counting(TcpStream, Arc<AtomicUsize>);
impl io::Read for Counting {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.read(buf)
    }
}
impl io::Write for Counting {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl WaitStream for Counting {
    fn waiter(&self) -> io::Result<Waiter> {
        Waiter::tcp(&self.0)
    }
}

#[test]
fn an_idle_connection_sleeps_and_a_send_leaves_at_once() {
    let (ours, theirs) = tcp_pair();
    let reads = Arc::new(AtomicUsize::new(0));
    let stream = Counting(ours, reads.clone());
    let driver = StreamDriver::spawn(connection(stream), driver_config()).unwrap();
    // The other end reads by blocking, so that only our side is measured.
    theirs.set_nonblocking(false).unwrap();
    let (arrived, arrivals) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut packet = [0; 9];
        while io::Read::read_exact(&mut &theirs, &mut packet).is_ok() {
            arrived.send((packet[1], Instant::now())).unwrap();
        }
    });
    std::thread::sleep(Duration::from_millis(100));
    let before = reads.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(reads.load(Ordering::Relaxed), before, "woke up for nothing");
    let mut delays: Vec<Duration> = (0..50u8)
        .map(|i| {
            std::thread::sleep(Duration::from_millis(2));
            let start = Instant::now();
            driver.send([i; 8]).unwrap();
            let (packet, at) = arrivals.recv_timeout(LONG).unwrap();
            assert_eq!(packet, i);
            at.saturating_duration_since(start)
        })
        .collect();
    delays.sort();
    println!("send to arrival: median {:?}", delays[25]);
    // Well under a millisecond on a machine with time for it. A thread that
    // polled every few milliseconds would be over this.
    assert!(delays[25] < Duration::from_millis(2), "{:?}", delays[25]);
    assert_eq!(driver.sent(), 50);
    let end = Instant::now() + LONG;
    while driver.written() < 50 {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert_eq!(driver.stats().packets_sent, 50);
    driver.close_and_join("done");
    reader.join().unwrap();
}

/// Adds a key to every byte.
struct Add(u8);
impl StreamCipher for Add {
    fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            *byte = byte.wrapping_add(self.0);
        }
    }
}
fn encrypt<S: ByteStream>(connection: &mut StreamConnection<S, u8>, key: u8) {
    connection.set_ciphers(
        Some(Box::new(Add(key))),
        Some(Box::new(Add(0u8.wrapping_sub(key)))),
    );
}

/// Reverses each packet.
struct Reverse;
impl PacketTransform for Reverse {
    fn encode(&mut self, mut packet: Vec<u8>) -> io::Result<Vec<u8>> {
        packet.reverse();
        Ok(packet)
    }
    fn decode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>> {
        self.encode(packet)
    }
}

const KEY: &[u8] = b"key";
const REVERSE: &[u8] = b"reverse";

/// The rules both ends change by, right after each packet.
fn follow<S: ByteStream>(
    connection: &mut StreamConnection<S, u8>,
    stage: u8,
    packet: Vec<u8>,
) -> Option<Vec<u8>> {
    match &packet[..] {
        KEY => encrypt(connection, 77),
        REVERSE => connection.set_packet_transform(Some(Box::new(Reverse))),
        _ => return Some(packet),
    }
    connection.set_stage(stage + 1);
    None
}

fn switches<S: WaitStream + 'static>(ours: S, theirs: S) {
    let sender = StreamDriver::spawn(connection(ours), driver_config()).unwrap();
    let receiver = StreamDriver::spawn_with(connection(theirs), driver_config(), follow).unwrap();
    let mut expected = Vec::new();
    // All in one go, so that packets in the new form arrive together with
    // the one that announces it.
    for round in 0..200u32 {
        if round == 60 {
            sender.send(KEY).unwrap();
            sender.run(|connection| encrypt(connection, 77)).unwrap();
        }
        if round == 120 {
            sender.send(REVERSE).unwrap();
            sender
                .run(|connection| connection.set_packet_transform(Some(Box::new(Reverse))))
                .unwrap();
        }
        let packet = [&b"packet "[..], &round.to_le_bytes()].concat();
        sender.send_buffered(packet.clone()).unwrap();
        expected.push((u8::from(round >= 60) + u8::from(round >= 120), packet));
    }
    sender.mark_flush().unwrap();
    // Everything before a close arrives.
    sender.close("bye");
    let (packets, reason) = drain(&receiver);
    assert_eq!(packets, expected);
    assert_eq!(reason, "connection closed");
    assert_eq!(drain(&sender).1, "bye");
    assert!(sender.send(b"too late").is_err());
}

#[test]
fn ciphers_and_transforms_change_between_two_packets() {
    let (ours, theirs) = tcp_pair();
    switches(ours, theirs);
    let (ours, theirs) = memory_stream_pair();
    switches(ours, theirs);
}

#[test]
fn a_game_that_stops_taking_packets_slows_the_other_end_and_loses_none() {
    let (ours, theirs) = tcp_pair();
    let config = DriverConfig {
        max_waiting: 10,
        stream: StreamConfig {
            max_read_buffer: 50_000,
            idle_timeout_ms: Some(100),
            ..StreamConfig::default()
        },
        ..DriverConfig::default()
    };
    let receiver = StreamDriver::spawn(connection(theirs), config).unwrap();
    let mut sender = connection(ours);
    for i in 0..1000u32 {
        sender.send(&i.to_le_bytes().repeat(250)).unwrap();
    }
    let thread = std::thread::spawn(move || {
        while !sender.flush(0) {
            sender.wait(&self::config(), Some(LONG)).unwrap();
        }
    });
    // Longer than the idle timeout: the silence is our own doing.
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(receiver.waiting(), 10);
    assert!(receiver.stats().read_backlog <= 50_000 + 16 * 1024);
    let (packets, reason) = drain(&receiver);
    assert_eq!(packets.len(), 1000);
    for (i, (_, packet)) in packets.iter().enumerate() {
        assert_eq!(packet[..4], (i as u32).to_le_bytes());
    }
    assert_eq!(reason, "connection closed");
    thread.join().unwrap();
}

#[test]
fn silence_closes_an_idle_connection_on_time() {
    let (ours, _theirs) = tcp_pair();
    let mut config = driver_config();
    config.stream.idle_timeout_ms = Some(80);
    let mut connection = connection(ours);
    // The game's clock before that was another one.
    connection.update(1_000_000, &config.stream);
    let start = Instant::now();
    let driver = StreamDriver::spawn(connection, config).unwrap();
    assert_eq!(drain(&driver).1, "timed out");
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(80) && took < LONG / 4,
        "{took:?}"
    );
}

#[test]
fn bad_packets_come_back_typed_and_can_be_answered() {
    let (ours, theirs) = tcp_pair();
    let driver = StreamDriver::spawn(connection(ours), driver_config()).unwrap();
    let mut other = connection(theirs);
    other.send(b"good").unwrap();
    // A length past the limit.
    other.send_raw(&[0xff, 0xff, 0xff, 0xff, 0x0f, 1]).unwrap();
    other.flush(0);
    assert_eq!(next(&driver).1, b"good");
    assert!(driver.wait(LONG));
    assert!(driver.is_open());
    let error = driver.try_next_packet().unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Framing);
    assert_eq!(driver.try_next_packet().unwrap(), None);
    driver.send(b"your packet was bad").unwrap();
    driver.close_and_join("bad packet");
    let config = config();
    while other.is_open() {
        other.wait(&config, Some(LONG)).unwrap();
        other.update(0, &config);
    }
    let answer = other.next_packet().unwrap().1;
    assert_eq!(answer, b"your packet was bad");
}

#[test]
fn the_games_function_can_answer_close_and_panic() {
    let pair = || {
        let (ours, theirs) = memory_stream_pair();
        let handle = |connection: &mut StreamConnection<MemoryStream, u8>, _, packet: Vec<u8>| {
            match &packet[..] {
                b"ping" => drop(connection.send(b"pong")),
                b"stop" => connection.close("asked to stop"),
                b"panic" => panic!("as asked"),
                _ => return Some(packet.len()),
            }
            None
        };
        let server = StreamDriver::spawn_with(connection(theirs), driver_config(), handle);
        let client = StreamDriver::spawn(connection(ours), driver_config());
        (client.unwrap(), server.unwrap())
    };
    let (client, server) = pair();
    client.send(b"ping").unwrap();
    assert_eq!(next(&client), (0, b"pong".to_vec()));
    client.send_buffered(b"four").unwrap();
    client.send_buffered(b"stop").unwrap();
    client.send(b"never seen").unwrap();
    assert_eq!(drain(&server), (vec![(0, 4)], "asked to stop".into()));
    assert_eq!(drain(&client).1, "connection closed");

    let (client, server) = pair();
    client.send(b"panic").unwrap();
    assert_eq!(drain(&server).1, "the connection's thread panicked");
    assert_eq!(drain(&client).1, "connection closed");

    // Dropping the handle ends the thread and the connection.
    let (client, server) = pair();
    client.send(b"last").unwrap();
    drop(client);
    assert_eq!(drain(&server), (vec![(0, 4)], "connection closed".into()));

    // A packet that doesn't fit is no silent gap.
    let (client, server) = pair();
    client.send(vec![0; 2 << 20]).unwrap();
    client.send(b"after").unwrap();
    assert_eq!(drain(&client).1, "packet not sent: packet too large");
    assert_eq!(drain(&server).0, []);
}

#[test]
fn closing_gives_up_on_a_peer_that_reads_nothing() {
    let (ours, _theirs) = tcp_pair();
    let mut config = driver_config();
    config.close_timeout = Duration::from_millis(100);
    config.stream.max_write_buffer = 64 << 20;
    let driver = StreamDriver::spawn(connection(ours), config).unwrap();
    for _ in 0..32 {
        driver.send(vec![0; 1 << 20]).unwrap();
    }
    let start = Instant::now();
    driver.close_and_join("enough");
    assert!(start.elapsed() < LONG / 2);
}

/// What a game does with packets, written once for sockets and links.
fn serve<C: Connection<Stage = u8>>(connection: &mut C, _: u8, packet: Vec<u8>) -> Option<usize> {
    match &packet[..] {
        b"ping" => drop(connection.send(b"pong")),
        b"play" => connection.set_stage(1),
        b"stop" => connection.close("asked to stop".into()),
        _ => return Some(packet.len()),
    }
    None
}

fn plays<C: Connection<Stage = u8>>(ours: C, theirs: C) {
    let server = StreamDriver::spawn_with(theirs, driver_config(), serve).unwrap();
    let client = StreamDriver::spawn(ours, driver_config()).unwrap();
    client.send(b"ping").unwrap();
    assert_eq!(next(&client), (0, b"pong".to_vec()));
    client.send_buffered(b"four").unwrap();
    client.send_buffered(b"play").unwrap();
    client.send(b"seven!!").unwrap();
    let end = Instant::now() + LONG;
    while client.written() < 4 {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert_eq!(client.stats().packets_sent, 4);
    client.send(b"stop").unwrap();
    client.send(b"never seen").ok();
    let expected = (vec![(0, 4), (1, 7)], "asked to stop".into());
    assert_eq!(drain(&server), expected);
    // Each end of a link knows why the other closed it.
    drain(&client);
}

#[test]
fn the_same_game_code_runs_on_a_socket_and_on_a_link() {
    let (ours, theirs) = tcp_pair();
    plays(connection(ours), connection(theirs));
    let (ours, theirs) = memory_stream_pair();
    plays(connection(ours), connection(theirs));
    let (ours, theirs) = packet_link_pair(0, PacketLinkConfig::default());
    plays(ours, theirs);
}

#[test]
fn a_driven_link_needs_no_clock_in_common_with_the_other_end() {
    let latency = PacketLinkConfig {
        latency_ms: 40,
        ..PacketLinkConfig::default()
    };
    // The game's own end runs on a clock far ahead, or not started yet.
    for clock in [0, 5_000_000] {
        let (mut ours, theirs) = packet_link_pair(0u8, latency);
        ours.update(clock);
        let driver = StreamDriver::spawn(theirs, driver_config()).unwrap();
        let start = Instant::now();
        ours.send(b"to the driver").unwrap();
        assert_eq!(next(&driver).1, b"to the driver");
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(40) && took < LONG / 4,
            "{took:?}"
        );

        driver.send(b"back").unwrap();
        assert_eq!(ours.wait(Some(LONG)).unwrap(), Woken::Ready);
        assert!(start.elapsed() >= Duration::from_millis(80));
        ours.update(clock + 39);
        assert_eq!(ours.next_packet(), None);
        ours.update(clock + 40);
        assert_eq!(ours.next_packet(), Some((0, b"back".to_vec())));
    }
}

#[test]
fn packets_on_their_way_through_a_link_survive_its_close() {
    let latency = PacketLinkConfig {
        latency_ms: 50,
        ..PacketLinkConfig::default()
    };
    let (ours, theirs) = packet_link_pair(0u8, latency);
    let receiver = StreamDriver::spawn(theirs, driver_config()).unwrap();
    let sender = StreamDriver::spawn(ours, driver_config()).unwrap();
    sender.send(b"one").unwrap();
    sender.send(b"goodbye").unwrap();
    let start = Instant::now();
    // The other end takes them later, which is nothing to wait for.
    sender.close_and_join("left");
    let expected = vec![(0, b"one".to_vec()), (0, b"goodbye".to_vec())];
    assert_eq!(drain(&receiver), (expected, "left".into()));
    assert!(start.elapsed() >= Duration::from_millis(45));

    // But an end that is told to close doesn't stay for them.
    let long = PacketLinkConfig {
        latency_ms: 60_000,
        ..PacketLinkConfig::default()
    };
    let (mut ours, theirs) = packet_link_pair(0u8, long);
    ours.send(b"in a minute").unwrap();
    let start = Instant::now();
    let driver = StreamDriver::spawn(theirs, driver_config()).unwrap();
    drop(ours);
    driver.close_and_join("enough");
    assert!(start.elapsed() < LONG);
}

/// Processor time of this process's thread `name`, in ticks of 10 ms.
#[cfg(target_os = "linux")]
fn processor_ticks(name: &str) -> u64 {
    let stat = std::fs::read_dir("/proc/self/task")
        .unwrap()
        .find_map(|task| {
            let stat = std::fs::read_to_string(task.unwrap().path().join("stat")).ok()?;
            stat.contains(&format!("({name})")).then_some(stat)
        });
    let stat = stat.expect("the thread");
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap().split(' ').collect();
    fields[12].parse::<u64>().unwrap() + fields[13].parse::<u64>().unwrap()
}

#[test]
fn a_full_inbox_leaves_packets_in_the_link_and_the_thread_asleep() {
    let (mut ours, theirs) = packet_link_pair(0u8, PacketLinkConfig::default());
    let config = DriverConfig {
        name: "full-link".into(),
        max_waiting: 10,
        ..driver_config()
    };
    let driver = StreamDriver::spawn(theirs, config).unwrap();
    for i in 0..1000u32 {
        ours.send(&i.to_le_bytes()).unwrap();
    }
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(driver.waiting(), 10);
    #[cfg(target_os = "linux")]
    {
        let before = processor_ticks("full-link");
        std::thread::sleep(Duration::from_millis(300));
        let used = processor_ticks("full-link") - before;
        assert!(used <= 2, "busy for {used} of 30 ticks");
    }
    for i in 0..1000u32 {
        assert_eq!(next(&driver).1, i.to_le_bytes());
    }
    drop(ours);
    assert_eq!(drain(&driver), (vec![], "connection closed".into()));
}

/// A sender that looks at what is unwritten and a receiver with a limit in
/// bytes never hold more than both allow, and lose nothing.
fn paces<C: Connection<Stage = u8>>(ours: C, theirs: C, in_between: usize) {
    const PACKETS: usize = 400;
    const LARGE: usize = 20_000;
    // Large ones between many small ones.
    let size = |i: usize| if i % 4 == 0 { LARGE } else { 10 };
    let limited = DriverConfig {
        max_waiting_bytes: 100_000,
        ..driver_config()
    };
    let sender = Arc::new(StreamDriver::spawn(ours, driver_config()).unwrap());
    let receiver = StreamDriver::spawn(theirs, limited).unwrap();
    let most = Arc::new(AtomicUsize::new(0));
    let producer = std::thread::spawn({
        let (sender, most) = (sender.clone(), most.clone());
        move || {
            for i in 0..PACKETS {
                assert!(sender.wait_written(50_000, LONG));
                sender.send(vec![i as u8; size(i)]).unwrap();
                most.fetch_max(sender.unwritten_bytes(), Ordering::Relaxed);
            }
        }
    });
    // Nobody takes anything: both sides fill up and stop.
    let end = Instant::now() + LONG;
    while receiver.waiting_bytes() < 100_000 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(50));
    let held = receiver.waiting_bytes();
    assert!(held < 100_000 + LARGE, "{held}");
    let sent: usize = (0..sender.sent() as usize).map(size).sum();
    assert!(sent <= held + 50_000 + LARGE + in_between, "{sent}");

    for i in 0..PACKETS {
        assert_eq!(next(&receiver).1, vec![i as u8; size(i)]);
    }
    producer.join().unwrap();
    assert!(most.load(Ordering::Relaxed) <= 50_000 + LARGE);
    assert!(sender.wait_written(0, LONG));
    assert_eq!((sender.unwritten_bytes(), receiver.waiting_bytes()), (0, 0));
    assert_eq!(sender.written(), PACKETS as u64);
}

#[test]
fn a_producer_can_keep_to_what_the_other_end_takes() {
    // A link has nothing between the two limits.
    let (ours, theirs) = packet_link_pair(0u8, PacketLinkConfig::default());
    paces(ours, theirs, 0);
    // A socket has its buffers and the read buffer.
    let (ours, theirs) = tcp_pair();
    paces(connection(ours), connection(theirs), usize::MAX / 2);
}

#[test]
fn waiting_for_room_ends_with_the_connection_and_the_time() {
    let (mut ours, theirs) = packet_link_pair(0u8, PacketLinkConfig::default());
    let driver = StreamDriver::spawn(theirs, driver_config()).unwrap();
    driver.send_buffered(vec![0; 30]).unwrap();
    driver.send(vec![0; 70]).unwrap();
    assert_eq!(driver.unwritten_bytes(), 100);
    assert!(driver.wait_written(100, Duration::ZERO));
    assert!(!driver.wait_written(99, Duration::from_millis(20)));
    // The other end sees the same, and taking one packet is enough.
    let end = Instant::now() + LONG;
    while ours.stats().read_backlog < 100 {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert_eq!(ours.next_packet().unwrap().1.len(), 30);
    assert!(driver.wait_written(70, LONG));
    assert_eq!(driver.unwritten_bytes(), 70);
    // What is held counts on a link too.
    ours.send_buffered(&[1; 5]).unwrap();
    assert_eq!(ours.stats().write_backlog, 5);
    let waiting = std::thread::spawn(move || driver.wait_written(0, LONG));
    std::thread::sleep(Duration::from_millis(20));
    drop(ours);
    let start = Instant::now();
    assert!(waiting.join().unwrap());
    assert!(start.elapsed() < SECOND * 5);
}
