//! Colors, fonts and spacing. Follows the Windows light/dark setting.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Theme,
};

pub const ACCENT: Color32 = Color32::from_rgb(0, 103, 192);
pub const DANGER: Color32 = Color32::from_rgb(196, 43, 28);

pub struct Palette {
    pub window: Color32,
    pub surface: Color32,
    pub control: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub selection: Color32,
}

pub fn palette(dark: bool) -> Palette {
    let rgb = Color32::from_rgb;
    if dark {
        Palette {
            window: rgb(32, 32, 32),
            surface: rgb(43, 43, 43),
            control: rgb(55, 55, 55),
            hover: rgb(66, 66, 66),
            border: rgb(70, 70, 70),
            text: rgb(242, 242, 242),
            muted: rgb(165, 165, 165),
            selection: rgb(24, 66, 100),
        }
    } else {
        Palette {
            window: rgb(243, 243, 243),
            surface: rgb(255, 255, 255),
            control: rgb(253, 253, 253),
            hover: rgb(235, 241, 248),
            border: rgb(218, 218, 218),
            text: rgb(27, 27, 27),
            muted: rgb(96, 96, 96),
            selection: rgb(204, 228, 247),
        }
    }
}

pub fn apply(ctx: &egui::Context) {
    load_system_font(ctx);
    for theme in [Theme::Light, Theme::Dark] {
        let c = palette(theme == Theme::Dark);
        ctx.style_mut_of(theme, |style| {
            style.text_styles = [
                (
                    TextStyle::Heading,
                    FontId::new(17.0, FontFamily::Proportional),
                ),
                (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
                (
                    TextStyle::Button,
                    FontId::new(13.5, FontFamily::Proportional),
                ),
                (
                    TextStyle::Small,
                    FontId::new(12.0, FontFamily::Proportional),
                ),
                (
                    TextStyle::Monospace,
                    FontId::new(12.5, FontFamily::Monospace),
                ),
            ]
            .into();
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 6.0);
            style.spacing.icon_width = 16.0;
            style.spacing.icon_width_inner = 8.0;
            style.interaction.selectable_labels = false;

            let v = &mut style.visuals;
            v.panel_fill = c.window;
            v.window_fill = c.surface;
            v.window_stroke = Stroke::new(1.0, c.border);
            v.extreme_bg_color = c.control;
            v.faint_bg_color = c.window;
            v.selection.bg_fill = c.selection;
            // Also the text color of a selected row.
            v.selection.stroke = Stroke::new(1.0, c.text);
            let radius = CornerRadius::same(5);
            let w = &mut v.widgets;
            for (state, fill, border) in [
                (&mut w.noninteractive, c.surface, c.border),
                (&mut w.inactive, c.control, c.border),
                (&mut w.hovered, c.hover, ACCENT),
                (&mut w.active, c.selection, ACCENT),
                (&mut w.open, c.hover, c.border),
            ] {
                state.bg_fill = fill;
                state.weak_bg_fill = fill;
                state.bg_stroke = Stroke::new(1.0, border);
                state.fg_stroke = Stroke::new(1.0, c.text);
                state.corner_radius = radius;
                state.expansion = 0.0;
            }
        });
    }
}

/// Uses Segoe UI when it is there so the app looks at home on Windows.
fn load_system_font(ctx: &egui::Context) {
    let Some(windows) = std::env::var_os("SystemRoot") else {
        return;
    };
    let path = std::path::Path::new(&windows).join("Fonts/segoeui.ttf");
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("segoe".into(), FontData::from_owned(bytes).into());
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.insert(0, "segoe".into());
    }
    ctx.set_fonts(fonts);
}

/// The window and taskbar icon, the same drawing as the .exe icon.
pub fn icon() -> egui::IconData {
    const N: u32 = 64;
    egui::IconData {
        rgba: crate::icon::rgba(N),
        width: N,
        height: N,
    }
}
