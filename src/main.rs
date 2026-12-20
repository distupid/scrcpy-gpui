#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Scrcpy GPUI Manager entry point.
//! Single instance (named mutex) -> extract embedded runtime -> GPUI window.

mod app;
mod apps;
mod config;
mod device;
mod scrcpy;
mod single_instance;
mod volume;
mod window_state;

use app::AppView;
use config::APP_TITLE;
use gpui::{point, px, size, App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions};
use single_instance::InstanceGuard;

fn main() {
    let _guard = match single_instance::acquire(APP_TITLE) {
        InstanceGuard::Primary(guard) => guard,
        InstanceGuard::AlreadyRunning => return, // existing window activated
    };

    let (cfg, cfg_path) = config::load();
    let (runtime, startup_logs) = scrcpy::ensure_runtime();
    let (main_w, main_h) = (cfg.main_w.max(960.0), cfg.main_h.max(600.0));
    let (main_x, main_y) = (cfg.main_x, cfg.main_y);

    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = match (main_x, main_y) {
            (Some(x), Some(y)) => Bounds {
                origin: point(px(x), px(y)),
                size: size(px(main_w), px(main_h)),
            },
            _ => Bounds::centered(None, size(px(main_w), px(main_h)), cx),
        };
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(SharedString::from(APP_TITLE)),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        AppView::new(window, cx, cfg, cfg_path, runtime, startup_logs)
                    })
                },
            )
            .expect("failed to open main window");
        // On quit: kill every scrcpy child and the adb server, save config.
        cx.on_app_quit({
            let window = window.clone();
            move |cx| {
                let window = window.clone();
                async move {
                    let _ = window.update(cx, |view, _, _| view.shutdown());
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}
