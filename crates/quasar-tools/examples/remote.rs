//! A minimal remote-control client: sends each argument after the address as
//! one request line and prints each response.
//!
//! cargo run -p quasar-tools --example remote -- 127.0.0.1:7777 '{"cmd":"tick"}' '{"cmd":"step","ticks":20}'

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:7777".into());
    let stream = TcpStream::connect(&addr)?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    for request in args {
        writeln!(writer, "{request}")?;
        let mut line = String::new();
        reader.read_line(&mut line)?;
        print!("{line}");
    }
    Ok(())
}
