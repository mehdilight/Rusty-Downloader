//! A macOS look for egui: the system palette (light and dark), the system font where it can be
//! found, 13 pt text, rounded controls and quiet separators.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle,
};

/// The colors the views use, for the current appearance.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub sidebar: Color32,
    pub toolbar: Color32,
    pub content: Color32,
    pub row_alt: Color32,
    pub separator: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub tertiary: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub selection: Color32,
    pub sidebar_selection: Color32,
    pub control: Color32,
    pub control_hover: Color32,
    pub field: Color32,
    pub track: Color32,
    pub green: Color32,
    pub red: Color32,
    pub orange: Color32,
    pub shadow: Color32,
}

impl Palette {
    pub const LIGHT: Palette = Palette {
        dark: false,
        window: Color32::from_rgb(0xEC, 0xEC, 0xEC),
        sidebar: Color32::from_rgb(0xE8, 0xE6, 0xE9),
        toolbar: Color32::from_rgb(0xF6, 0xF6, 0xF6),
        content: Color32::WHITE,
        row_alt: Color32::from_rgb(0xF4, 0xF5, 0xF5),
        separator: Color32::from_rgb(0xD8, 0xD8, 0xDA),
        text: Color32::from_rgb(0x1D, 0x1D, 0x1F),
        secondary: Color32::from_rgb(0x6E, 0x6E, 0x73),
        tertiary: Color32::from_rgb(0xA1, 0xA1, 0xA6),
        accent: Color32::from_rgb(0x00, 0x7A, 0xFF),
        accent_text: Color32::WHITE,
        selection: Color32::from_rgb(0xDC, 0xE9, 0xFC),
        sidebar_selection: Color32::from_rgb(0xD4, 0xD3, 0xD7),
        control: Color32::WHITE,
        control_hover: Color32::from_rgb(0xF0, 0xF0, 0xF2),
        field: Color32::from_rgb(0xE3, 0xE3, 0xE6),
        track: Color32::from_rgb(0xE5, 0xE5, 0xEA),
        green: Color32::from_rgb(0x34, 0xC7, 0x59),
        red: Color32::from_rgb(0xFF, 0x3B, 0x30),
        orange: Color32::from_rgb(0xFF, 0x95, 0x00),
        shadow: Color32::from_black_alpha(40),
    };

    pub const DARK: Palette = Palette {
        dark: true,
        window: Color32::from_rgb(0x1E, 0x1E, 0x1E),
        sidebar: Color32::from_rgb(0x2B, 0x2A, 0x2D),
        toolbar: Color32::from_rgb(0x2C, 0x2C, 0x2E),
        content: Color32::from_rgb(0x1E, 0x1E, 0x1E),
        row_alt: Color32::from_rgb(0x25, 0x25, 0x27),
        separator: Color32::from_rgb(0x3A, 0x3A, 0x3C),
        text: Color32::from_rgb(0xF5, 0xF5, 0xF7),
        secondary: Color32::from_rgb(0x98, 0x98, 0x9D),
        tertiary: Color32::from_rgb(0x63, 0x63, 0x66),
        accent: Color32::from_rgb(0x0A, 0x84, 0xFF),
        accent_text: Color32::WHITE,
        selection: Color32::from_rgb(0x1B, 0x3A, 0x63),
        sidebar_selection: Color32::from_rgb(0x46, 0x45, 0x49),
        control: Color32::from_rgb(0x48, 0x48, 0x4A),
        control_hover: Color32::from_rgb(0x55, 0x55, 0x58),
        field: Color32::from_rgb(0x3A, 0x3A, 0x3C),
        track: Color32::from_rgb(0x3A, 0x3A, 0x3C),
        green: Color32::from_rgb(0x30, 0xD1, 0x58),
        red: Color32::from_rgb(0xFF, 0x45, 0x3A),
        orange: Color32::from_rgb(0xFF, 0x9F, 0x0A),
        shadow: Color32::from_black_alpha(90),
    };

    pub fn for_dark(dark: bool) -> Self {
        if dark {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }
}

/// Applies the palette to egui's widgets.
pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut visuals = if p.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.override_text_color = Some(p.text);
    visuals.panel_fill = p.content;
    visuals.window_fill = p.content;
    visuals.extreme_bg_color = p.field;
    visuals.faint_bg_color = p.row_alt;
    visuals.hyperlink_color = p.accent;
    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent_text);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, p.separator);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 30,
        spread: 0,
        color: p.shadow,
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: p.shadow,
    };
    visuals.striped = false;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;

    let radius = CornerRadius::same(6);
    let w = &mut visuals.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    w.noninteractive.corner_radius = radius;
    for (state, fill) in [
        (&mut w.inactive, p.control),
        (&mut w.hovered, p.control_hover),
        (&mut w.active, p.control_hover),
        (&mut w.open, p.control_hover),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0_f32, p.separator);
        state.fg_stroke = Stroke::new(1.0_f32, p.text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    w.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    ctx.set_visuals(visuals);

    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 22.0;
        s.spacing.window_margin = Margin::same(20);
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.combo_width = 160.0;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.text_styles = [
            (
                TextStyle::Small,
                FontId::new(11.0, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(13.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Heading,
                FontId::new(17.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(12.0, FontFamily::Monospace),
            ),
        ]
        .into();
    });
}

/// Candidates for the system UI font, best first.
const SYSTEM_FONTS: &[&str] = &[
    // macOS
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/SFNSText.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    // Windows
    "C:\\Windows\\Fonts\\segoeui.ttf",
    // Linux
    "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
    "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
    "/usr/share/fonts/inter/Inter-Regular.otf",
    "/usr/share/fonts/cantarell/Cantarell-VF.otf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
];

/// Uses the platform's UI font, keeping egui's fonts as fallbacks for symbols and other scripts.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    if let Some(bytes) = SYSTEM_FONTS.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts
            .font_data
            .insert("system-ui".into(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system-ui".into());
    }
    ctx.set_fonts(fonts);
}

/// Whether the OS is in dark mode, as winit reports it.
pub fn system_is_dark(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.raw.system_theme)
        .map(|t| t == egui::Theme::Dark)
        .unwrap_or(false)
}
