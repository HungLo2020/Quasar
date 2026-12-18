use voxel_blocks::settings::Settings;
use voxel_blocks::{BlocksError, diagnostics};

#[cfg(feature = "desktop")]
mod desktop;

fn main() {
    if let Err(error) = run() {
        eprintln!("voxel-blocks: {error}");
        std::process::exit(1);
    }
    report_memory("voxel-blocks");
}

/// Heap use for budget checks (`tools/check_budgets.py` sets
/// `QUASAR_MEMORY_REPORT`).
#[global_allocator]
static ALLOC: quasar_memory::CountingAllocator = quasar_memory::CountingAllocator::new();

fn report_memory(name: &str) {
    if std::env::var_os("QUASAR_MEMORY_REPORT").is_some() {
        let s = ALLOC.stats();
        println!(
            "{name} memory heap_peak_mb={:.1} heap_live_mb={:.1} allocations={}",
            s.peak_bytes as f64 / 1048576.0,
            s.live_bytes as f64 / 1048576.0,
            s.allocations
        );
    }
}

fn run() -> Result<(), BlocksError> {
    let settings = Settings::parse(std::env::args().skip(1))?;
    let diagnostics = diagnostics(&settings);
    if settings.headless {
        return voxel_blocks::run_headless(settings, diagnostics);
    }
    #[cfg(feature = "desktop")]
    {
        desktop::run(settings, diagnostics)
    }
    #[cfg(not(feature = "desktop"))]
    {
        Err(BlocksError::invalid(
            "this build has no desktop feature; use --headless",
        ))
    }
}
