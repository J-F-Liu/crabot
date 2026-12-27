// Hide the console window in release builds. Debug builds keep the console
// for `println!`/`eprintln!` output during development.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui_kit::{AppContext as _, AsyncApp};
mod acp;
mod app;
mod app_view;
mod llm;
mod notice;
mod system;
mod views;
mod widgets;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::WindowOptions;
use gpui_kit::{Bounds, WindowBounds, point, px, size};

use app::task;
use app_view::AppView;
use crabot::setup;
pub(crate) use crabot::{model, tools};

use views::icons::AppAssets;

/// Open GPUI platform application with default component theme.
pub fn main() {
    let _log_guard = setup::init_logging();
    // Must precede any HTTP client: reqwest is built with `rustls-no-provider`.
    setup::install_crypto_provider();
    // Seed defaults before loading settings, or the first launch misses them.
    setup::ensure_default_files();

    // Multi-thread Tokio runtime lives on `main` stack across GPUI's event loop.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");
    task::set_tokio_handle(runtime.handle().clone());

    let saved = crabot::settings::Settings::load();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "crabot starting");

    // Name the app in tool HTTP User-Agents before any client is built.
    tools::set_app_title(crabot::app_title());
    // Apply system-proxy settings before any HTTP client is built.
    tools::configure_proxy(
        saved.use_system_proxy_for_llm,
        saved.use_system_proxy_for_tools,
    );

    let icon = setup::ASSETS.get_file("images/icon.ico").and_then(|f| {
        image::load_from_memory_with_format(f.contents(), image::ImageFormat::Ico)
            .ok()
            .map(|img| Arc::new(img.to_rgba8()))
    });

    let min_w = app::MIN_PANE_WIDTH * 2.0 + 320.0;
    let min_h = 520.0;
    let w = saved.window_size.0.max(min_w);
    let h = saved.window_size.1.max(min_h);
    let x = saved.window_pos.0;
    let y = saved.window_pos.1;

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(x), px(y)),
            size(px(w), px(h)),
        ))),
        titlebar: Some(gpui_kit::TitlebarOptions {
            title: Some(crabot::app_title().into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(min_w), px(min_h))),
        app_id: Some("crabot".to_string()),
        icon,
        ..Default::default()
    };

    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            app_view::bind_workspace_keys(cx);

            let saved_for_view = saved.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let open_task = cx.update(|cx| {
                    gpui_kit::open_window(options, cx, move |window, cx| {
                        // Probe real backend (X11/XWayland vs Wayland) for screen notice support.
                        let supported = app::notice::supports_overlay(window);
                        crabot::tools::notice::set_overlay_supported(supported);
                        window.set_window_title(crabot::app_title());
                        cx.new(|cx| AppView::new(saved_for_view, window, cx))
                    })
                });
                if let Err(error) = open_task.await {
                    // `open_window` failure neither removes any window nor quits the app;
                    // report it and quit so the event loop does not run with no window.
                    tracing::error!(error = %error, "failed to open main window");
                    let _ = rfd::AsyncMessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title(crabot::app_title())
                        .set_description(format!("Failed to open the main window:\n{error}"))
                        .show()
                        .await;
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });

    runtime.shutdown_timeout(Duration::from_secs(2));
}
