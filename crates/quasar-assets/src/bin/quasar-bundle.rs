//! `quasar-bundle`: pack, list, verify and extract Quasar asset bundles, and
//! write or check manifests.
//!
//! ```text
//! quasar-bundle pack DIR OUT.qbundle [--chunk BYTES] [--lz4]
//! quasar-bundle list BUNDLE
//! quasar-bundle verify BUNDLE
//! quasar-bundle extract BUNDLE DIR
//! quasar-bundle manifest DIR [OUT]          # describe DIR/*.qbundle
//! quasar-bundle check-manifest MANIFEST DIR # verify bundles in DIR
//! ```
use quasar_assets::bundle::{Bundle, BundleOptions, BundleWriter, Compression, Manifest};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("quasar-bundle: {e}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let arg = |i: usize| -> Result<&str, String> {
        args.get(i)
            .map(String::as_str)
            .ok_or_else(|| "missing argument; see --help".to_string())
    };
    match args.first().map(String::as_str) {
        Some("pack") => {
            let mut options = BundleOptions::default();
            if let Some(i) = args.iter().position(|a| a == "--chunk") {
                options.chunk_size = arg(i + 1)?.parse()?;
            }
            if args.iter().any(|a| a == "--lz4") {
                options.compression = Compression::Lz4;
            }
            let mut writer = BundleWriter::new(options)?;
            writer.add_dir(arg(1)?)?;
            let info = writer.write(arg(2)?)?;
            println!(
                "packed entries={} raw_bytes={} file_bytes={} sum={:016x}",
                info.entries, info.raw_bytes, info.file_bytes, info.sum
            );
        }
        Some("list") => {
            let bundle = Bundle::open(arg(1)?)?;
            for e in bundle.entries() {
                println!("{} {} {} {}", e.id, e.size, e.stored, e.path.as_str());
            }
        }
        Some("verify") => {
            let bundle = Bundle::open(arg(1)?)?;
            let problems = bundle.verify();
            for p in &problems {
                println!("bad {p}");
            }
            println!(
                "verified entries={} problems={}",
                bundle.entries().count(),
                problems.len()
            );
            if !problems.is_empty() {
                return Ok(ExitCode::from(1));
            }
        }
        Some("extract") => {
            let n = Bundle::open(arg(1)?)?.extract(arg(2)?)?;
            println!("extracted entries={n}");
        }
        Some("manifest") => {
            let json = Manifest::from_dir(arg(1)?)?.to_json();
            match args.get(2) {
                Some(out) => std::fs::write(out, json)?,
                None => print!("{json}"),
            }
        }
        Some("check-manifest") => {
            let manifest = Manifest::from_json(&std::fs::read_to_string(arg(1)?)?)?;
            let problems = manifest.verify(arg(2)?);
            for p in &problems {
                println!("{p:?}");
            }
            println!(
                "checked bundles={} problems={}",
                manifest.bundles.len(),
                problems.len()
            );
            if !problems.is_empty() {
                return Ok(ExitCode::from(1));
            }
        }
        _ => {
            println!(
                "quasar-bundle pack DIR OUT [--chunk BYTES] [--lz4] | list B | verify B | extract B DIR | manifest DIR [OUT] | check-manifest MANIFEST DIR"
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}
