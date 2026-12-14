//! One window, two sides. The PC is the pale half and the phone is the green half;
//! amber always means "in motion".

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, vec2};
use std::sync::Arc;

pub const MIST: Color32 = Color32::from_rgb(0xEE, 0xF2, 0xEE);
pub const GREEN: Color32 = Color32::from_rgb(0x17, 0x48, 0x39);
pub const INK: Color32 = Color32::from_rgb(0x0E, 0x1C, 0x17);
pub const AMBER: Color32 = Color32::from_rgb(0xF5, 0xB8, 0x3D);
pub const RETURN: Color32 = Color32::from_rgb(0x8F, 0xD6, 0xB4);
pub const ALARM: Color32 = Color32::from_rgb(0xFF, 0x9B, 0x85);

/// The colours of one surface.
#[derive(Clone, Copy)]
pub struct Skin {
    pub ground: Color32,
    pub ink: Color32,
    pub soft: Color32,
    pub card: Color32,
    pub line: Color32,
    pub bar: Color32,
}
pub const PC: Skin = Skin {
    ground: MIST,
    ink: INK,
    soft: Color32::from_rgb(0x4B, 0x5E, 0x55),
    card: Color32::WHITE,
    line: Color32::from_rgb(0xC6, 0xD1, 0xCA),
    bar: Color32::from_rgb(0xD3, 0xDC, 0xD6),
};
pub const PHONE: Skin = Skin {
    ground: GREEN,
    ink: Color32::from_rgb(0xF2, 0xF7, 0xF3),
    soft: Color32::from_rgb(0xB5, 0xD0, 0xC3),
    card: Color32::from_rgb(0x20, 0x5B, 0x49),
    line: Color32::from_rgb(0x3C, 0x78, 0x65),
    bar: Color32::from_rgb(0x2C, 0x68, 0x55),
};
pub const CLOCK: Skin = Skin {
    ground: INK,
    ink: Color32::from_rgb(0xF2, 0xF7, 0xF3),
    soft: Color32::from_rgb(0xA3, 0xB8, 0xAE),
    card: Color32::from_rgb(0x1A, 0x2D, 0x26),
    line: Color32::from_rgb(0x35, 0x4C, 0x43),
    bar: Color32::from_rgb(0x28, 0x3D, 0x35),
};

pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}
pub fn digits(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("clock".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, weight: f32, width: f32| {
        let mut data = FontData::from_static(include_bytes!("../../assets/Archivo.ttf"));
        data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight), (b"wdth", width)]);
        fonts.font_data.insert(name.into(), Arc::new(data));
    };
    add("body", 430.0, 100.0);
    add("strong", 640.0, 100.0);
    add("clock", 560.0, 82.0);
    // Folder names can be in any script, so borrow what Windows already has.
    let mut fallback = Vec::new();
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    for file in ["segoeui.ttf", "Nirmala.ttc", "YuGothR.ttc", "msyh.ttc", "malgun.ttf", "LeelawUI.ttf", "seguisym.ttf"] {
        if let Ok(bytes) = std::fs::read(std::path::Path::new(&windows).join("Fonts").join(file)) {
            fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(bytes)));
            fallback.push(file.to_owned());
        }
    }
    let old = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, name) in
        [(FontFamily::Proportional, "body"), (FontFamily::Name("strong".into()), "strong"), (FontFamily::Name("clock".into()), "clock")]
    {
        let list = std::iter::once(name.to_owned()).chain(fallback.iter().cloned()).chain(old.iter().cloned()).collect();
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(10.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 8.0);
        style.interaction.selectable_labels = false;
        style.visuals = egui::Visuals::light();
        style.visuals.panel_fill = MIST;
        style.visuals.window_fill = Color32::WHITE;
        style.visuals.override_text_color = None;
        style.visuals.selection.stroke = Stroke::new(2.0, AMBER);
        style.visuals.window_corner_radius = CornerRadius::same(14);
    });
}

/// Windows' "Animation effects" switch.
pub fn motion_allowed() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut on: i32 = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    on != 0
}
