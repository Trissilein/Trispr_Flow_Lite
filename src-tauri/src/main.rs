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
    if args.get(1).map(String::as_str) == Some("--selftest") {
        let live = args.iter().any(|a| a == "--live");
        let kill = args.iter().any(|a| a == "--kill-engine");
        let free = args.iter().any(|a| a == "--free");
        std::process::exit(selftest::run(
            args.get(2).map(String::as_str),
            live,
            kill,
            free,
        ));
    }
    app::run();
}
