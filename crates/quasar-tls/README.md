# quasar-tls

Encrypted connections (TLS 1.2 and 1.3) over any byte stream, part of
[Quasar](../../README.md). Servers bring a certificate, and clients check it.

```rust,no_run
use quasar_tls::{TlsClient, TlsStream, Trust};
use std::io::{Read, Write};
use std::net::TcpStream;

fn main() -> std::io::Result<()> {
    let client = TlsClient::new(&Trust::System)?;
    let tcp = TcpStream::connect("example.com:443")?;
    let mut stream = TlsStream::connect(tcp, "example.com", &client)?;
    stream.write_all(b"GET / HTTP/1.0\r\nHost: example.com\r\n\r\n")?;
    stream.flush()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(())
}
```

```toml
quasar-tls = { git = "https://github.com/HungLo2020/Quasar" }
```

- `TlsIdentity` is a server's certificate and key, from PEM files.
- `Trust` says which servers a client accepts: those with a public certificate, or
  only your own.
- `TlsStream` also works on non-blocking streams.

It is built on [rustls](https://github.com/rustls/rustls) and
[ring](https://github.com/briansmith/ring), which has parts in C. Cargo builds them
with the C compiler that Rust already uses for linking. On Windows on ARM, install
clang. To build for another kind of machine, you need a C compiler for it.

For a server with many connections, use the feature `tls` of
[`quasar-replicate`](../quasar-replicate/README.md). For downloads, use
[`quasar-http`](../quasar-http/README.md).

Guide: [Networking](../../docs/networking.md#encrypted-streams)
