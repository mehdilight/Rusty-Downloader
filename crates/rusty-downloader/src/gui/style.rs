//! A macOS look for egui: the system palette (light and dark), the system font where it can be
//! found, 13 pt text, rounded controls and quiet separators.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle,
};

/// The colors the views use, for the current appearance. Modelled on macOS 26: a floating
/// sidebar panel, solid-blue selection, round "glass" toolbar buttons and hairline borders.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Behind everything, and the content area.
    pub window: Color32,
    /// The floating sidebar panel.
    pub sidebar: Color32,
    pub sidebar_border: Color32,
    pub content: Color32,
    pub row_alt: Color32,
    /// Hairlines: under the toolbar, around tables and boxes.
    pub separator: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub tertiary: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    /// Selected row or sidebar item: solid blue with white text.
    pub highlight: Color32,
    pub sidebar_selection: Color32,
    /// Round toolbar buttons.
    pub glass: Color32,
    pub glass_border: Color32,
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
        window: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        sidebar: Color32::from_rgb(0xF2, 0xF2, 0xF4),
        sidebar_border: Color32::from_rgb(0xDE, 0xDE, 0xE1),
        content: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        row_alt: Color32::from_rgb(0xF5, 0xF5, 0xF7),
        separator: Color32::from_rgb(0xE3, 0xE3, 0xE6),
        text: Color32::from_rgb(0x1D, 0x1D, 0x1F),
        secondary: Color32::from_rgb(0x6E, 0x6E, 0x73),
        tertiary: Color32::from_rgb(0xAE, 0xAE, 0xB2),
        accent: Color32::from_rgb(0x00, 0x7A, 0xFF),
        accent_text: Color32::WHITE,
        highlight: Color32::from_rgb(0x0A, 0x64, 0xF0),
        sidebar_selection: Color32::from_rgb(0xE3, 0xE3, 0xE7),
        glass: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        glass_border: Color32::from_rgb(0xD9, 0xD9, 0xDD),
        control: Color32::WHITE,
        control_hover: Color32::from_rgb(0xF0, 0xF0, 0xF2),
        field: Color32::from_rgb(0xEC, 0xEC, 0xEF),
        track: Color32::from_rgb(0xE9, 0xE9, 0xEC),
        green: Color32::from_rgb(0x34, 0xC7, 0x59),
        red: Color32::from_rgb(0xFF, 0x3B, 0x30),
        orange: Color32::from_rgb(0xFF, 0x95, 0x00),
        shadow: Color32::from_black_alpha(30),
    };

    pub const DARK: Palette = Palette {
        dark: true,
        window: Color32::from_rgb(0x1E, 0x1F, 0x1F),
        sidebar: Color32::from_rgb(0x1A, 0x1C, 0x1D),
        sidebar_border: Color32::from_rgb(0x36, 0x38, 0x3A),
        content: Color32::from_rgb(0x1E, 0x1F, 0x1F),
        row_alt: Color32::from_rgb(0x24, 0x25, 0x26),
        separator: Color32::from_rgb(0x32, 0x34, 0x34),
        text: Color32::from_rgb(0xE8, 0xE8, 0xEA),
        secondary: Color32::from_rgb(0x9A, 0x9B, 0x9E),
        tertiary: Color32::from_rgb(0x5E, 0x60, 0x62),
        accent: Color32::from_rgb(0x0A, 0x84, 0xFF),
        accent_text: Color32::WHITE,
        highlight: Color32::from_rgb(0x00, 0x59, 0xD1),
        sidebar_selection: Color32::from_rgb(0x2C, 0x2E, 0x30),
        glass: Color32::from_rgb(0x26, 0x28, 0x28),
        glass_border: Color32::from_rgb(0x3A, 0x3C, 0x3D),
        control: Color32::from_rgb(0x34, 0x36, 0x37),
        control_hover: Color32::from_rgb(0x40, 0x42, 0x44),
        field: Color32::from_rgb(0x2A, 0x2C, 0x2D),
        track: Color32::from_rgb(0x2A, 0x2C, 0x2C),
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

/// Candidates for the bold UI face, best first, as (path, index in a font collection). egui
/// cannot pick a weight from a variable font such as SF Pro, so the bold face is a separate file.
const BOLD_FONTS: &[(&str, u32)] = &[
    // macOS: SF Pro when installed (Xcode, Apple's developer fonts), else Helvetica Neue Bold.
    ("/Library/Fonts/SF-Pro-Text-Semibold.otf", 0),
    ("/Library/Fonts/SF-Pro-Display-Bold.otf", 0),
    ("/System/Library/Fonts/HelveticaNeue.ttc", 1),
    // Windows
    ("C:\\Windows\\Fonts\\segoeuisb.ttf", 0),
    ("C:\\Windows\\Fonts\\segoeuib.ttf", 0),
    // Linux
    ("/usr/share/fonts/opentype/inter/Inter-SemiBold.otf", 0),
    ("/usr/share/fonts/truetype/inter/Inter-SemiBold.ttf", 0),
    ("/usr/share/fonts/inter/Inter-SemiBold.otf", 0),
    ("/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf", 0),
    ("/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf", 0),
    ("/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", 0),
    ("/usr/share/fonts/noto/NotoSans-Bold.ttf", 0),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", 0),
];

/// The family of the bold face (falls back to the regular face when none is found).
pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// A bold font of `size` points: titles, headings and legend labels.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

/// Uses the platform's UI font, keeping egui's fonts as fallbacks for symbols and other scripts,
/// and registers its bold face as the `bold` family.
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
    let mut bold_chain = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some((bytes, index)) = BOLD_FONTS
        .iter()
        .find_map(|(p, i)| std::fs::read(p).ok().map(|b| (b, *i)))
    {
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        fonts
            .font_data
            .insert("system-ui-bold".into(), Arc::new(data));
        bold_chain.insert(0, "system-ui-bold".into());
    }
    fonts.families.insert(bold_family(), bold_chain);
    ctx.set_fonts(fonts);
}

/// Whether the OS is in dark mode, as winit reports it.
pub fn system_is_dark(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.raw.system_theme)
        .map(|t| t == egui::Theme::Dark)
        .unwrap_or(false)
}
