#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The module API (taps, background requests, take control) is used only by
// modules; a build without some of them must not warn. The full build does.
#![cfg_attr(
    not(all(
        feature = "overlay",
        feature = "refinement",
        feature = "vad",
        feature = "history",
        feature = "vocab",
        feature = "live_transcript",
        feature = "chunking",
        feature = "updater"
    )),
    allow(dead_code, unused_imports)
)]

mod app;
mod core;
mod modules;
mod selftest;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--selftest") {
        std::process::exit(selftest::run(&args[2..]));
    }
    // The installer runs this hidden: models folder, speech engine and model, progress on stdout.
    #[cfg(feature = "updater")]
    if args.get(1).is_some_and(|a| a == "--setup") {
        std::process::exit(modules::updater::setup_cli(&args[2..]));
    }
    // The installer runs this hidden before its models page: where the user already keeps Whisper models.
    #[cfg(feature = "updater")]
    if args.get(1).is_some_and(|a| a == "--find-models") {
        std::process::exit(modules::updater::find_models_cli(&args[2..]));
    }
    app::run();
}
