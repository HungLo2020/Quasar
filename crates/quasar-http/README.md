# quasar-http

Downloads over HTTP and HTTPS in the background, part of [Quasar](../../README.md).

```rust,no_run
use quasar_http::{Http, Request};

let http = Http::default(); // keep it for later requests
let request = Request::new("https://example.com/maps/canyon.zip").max_size(50 << 20);
let mut download = http.download(request, "maps/canyon.zip");

// Every frame:
let progress = download.progress();
println!("{} of {:?} bytes", progress.received, progress.total);
match download.poll() {
    None => {} // still running
    Some(Ok(_)) => println!("the map is there"),
    Some(Err(error)) => println!("no map: {error}"),
}
```

```toml
quasar-http = { git = "https://github.com/HungLo2020/Quasar" }
```

- `Http::download` writes a file, which only appears once it is complete.
  `Http::fetch` gets something small into memory.
- `Request` sets headers, the largest size, a time limit and a checksum.
- Certificates are always checked: against those the operating system trusts, or only
  your own (`HttpConfig::trust`).

It only gets things. It can't send files or forms. Building it needs the same as
[`quasar-tls`](../quasar-tls/README.md). In the `quasar` crate, use the `http` feature.

Guide: [Networking](../../docs/networking.md#downloads)
