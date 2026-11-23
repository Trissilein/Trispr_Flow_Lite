#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod modules;
mod selftest;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--selftest") {
        let live = args.iter().any(|a| a == "--live");
        let kill = args.iter().any(|a| a == "--kill-engine");
        std::process::exit(selftest::run(args.get(2).map(String::as_str), live, kill));
    }
    app::run();
}
