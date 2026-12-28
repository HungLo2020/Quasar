//! `quasar-cook`: see `quasar-cook --help`.
fn main() -> std::process::ExitCode {
    quasar_cook::cli(&quasar_cook::Cooker::new(), std::env::args().skip(1))
}
