mod agents;
mod app;
mod backend;
mod models;
mod theme;

use app::VmStudioApp;
use eframe::egui;
use std::path::PathBuf;

fn parse_flag_value(args: &[String], flag: &str) -> Option<String> {
    let prefix = format!("{}=", flag);
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            if let Some(next) = args.get(i + 1) {
                return Some(next.clone());
            }
        } else if let Some(rest) = args[i].strip_prefix(&prefix) {
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
        i += 1;
    }
    None
}

fn main() -> eframe::Result<()> {
    let data_dir = backend::default_data_dir();
    let panic_data_dir = data_dir.clone();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(|s| s.as_str()))
            .unwrap_or("unknown panic payload");
        backend::append_app_log(
            &panic_data_dir,
            "PANIC",
            "runtime",
            &format!("{} (at {})", payload, loc),
        );
    }));

    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    // Handle CLI & MCP server commands (`mcp`, `list`, `create`, `start`, `stop`, `exec`, `check`, ...)
    if let Some(exit_code) = agents::maybe_run_cli(&raw_args) {
        std::process::exit(exit_code);
    }

    let screenshot_path = parse_flag_value(&raw_args, "--screenshot").map(PathBuf::from);
    let initial_view = parse_flag_value(&raw_args, "--section");
    let is_screenshot = screenshot_path.is_some();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("VM Studio")
        .with_inner_size([960.0, 640.0])
        .with_min_inner_size([520.0, 360.0]);

    if is_screenshot {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    #[cfg(target_os = "macos")]
    if is_screenshot {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
        }));
    }

    eframe::run_native(
        "VM Studio",
        options,
        Box::new(move |_cc| Ok(Box::new(VmStudioApp::new(screenshot_path, initial_view)))),
    )
}
