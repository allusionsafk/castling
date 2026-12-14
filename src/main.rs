#![windows_subsystem = "windows"]

use castling::{adb, library, ui};
use eframe::egui;
use std::fs::{File, OpenOptions, TryLockError};

fn main() -> eframe::Result {
    let state = library::state_dir();
    let tell = |text: &str| {
        rfd::MessageDialog::new().set_title("Castling").set_description(text).show();
    };
    // Two windows must never work on the same swap.
    let opened = std::fs::create_dir_all(&state)
        .and_then(|()| OpenOptions::new().read(true).write(true).create(true).truncate(false).open(state.join("open.lock")));
    let lock: File = match opened {
        Ok(file) => file,
        Err(e) => {
            tell(&format!("Castling can't use its folder, {}.\n\n{e}", state.display()));
            return Ok(());
        }
    };
    if let Err(TryLockError::WouldBlock) = lock.try_lock() {
        tell("Castling is already open.");
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let mut graphics = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    graphics.power_preference = wgpu::PowerPreference::LowPower;
    let options = eframe::NativeOptions {
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration { wgpu_setup: graphics.into(), ..Default::default() },
        viewport: egui::ViewportBuilder::default()
            .with_title("Castling")
            .with_icon(icon)
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([960.0, 620.0]),
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Castling",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(&cc.egui_ctx, state, adb::port(), Some(lock))))),
    );
    if let Err(e) = &result {
        tell(&format!("Castling couldn't open its window.\n\n{e}"));
    }
    result
}
