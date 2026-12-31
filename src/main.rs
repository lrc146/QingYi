#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../tools/app-icon.rs"]
#[allow(dead_code)]
mod app_icon;

mod app;
mod config;
mod engine;
mod glossary;
mod history;
mod http;
mod lang;
mod platform;
mod text;
mod ui;
mod util;

fn main() {
    std::process::exit(app::run());
}
