#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Scrcpy GPUI Manager entry point.
//! Single instance (named mutex) -> temp-extract embedded runtime
//! (deleted on exit; single-file constraint) -> GPUI window.

mod app;
mod apps;
mod config;
mod device;
mod display_pin;
mod helper;
mod scrcpy;
mod single_instance;
mod volume;
mod window_state;

use app::AppView;
use config::APP_TITLE;
use gpui::{
    point, px, size, App, AppContext, Bounds, Entity, SharedString, TitlebarOptions,
    TaskExt, WindowBounds, WindowOptions,
};
use std::cell::RefCell;
use std::rc::Rc;
use single_instance::InstanceGuard;

fn main() {
    let _guard = match single_instance::acquire(APP_TITLE) {
        InstanceGuard::Primary(guard) => guard,
        InstanceGuard::AlreadyRunning => return, // existing window activated
    };

    let (cfg, config_notes) = config::load_with_report();
    let (runtime, mut startup_logs) = scrcpy::ensure_runtime();
    // Config migration / fallback notes first, so the user sees
    // where their settings now live.
    startup_logs.splice(0..0, config_notes);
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
        // open_window is async in current GPUI (returns Task<Result<..>>);
        // capture the root entity so on_app_quit can shut it down.
        let root: Rc<RefCell<Option<Entity<AppView>>>> = Rc::new(RefCell::new(None));
        let root_in_window = root.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(APP_TITLE)),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let entity = cx.new(|cx| {
                    AppView::new(window, cx, cfg, runtime, startup_logs)
                });
                *root_in_window.borrow_mut() = Some(entity.clone());
                entity
            },
        )
        .detach_and_log_err(cx);
        // On quit: kill scrcpy children + adb server, save config to
        // config.json, delete the temp runtime extraction.
        cx.on_app_quit(move |cx| {
            if let Some(entity) = root.borrow().as_ref() {
                entity.update(cx, |view, _| view.shutdown());
            }
            async {}
        })
        .detach();
        cx.activate(true);
    });
}
