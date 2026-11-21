//! Small macOS-style controls.

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Response, Sense, Stroke,
    StrokeKind, Ui,
};

use super::icons::{self, Icon};
use super::style::Palette;

/// A borderless toolbar button: just the glyph, with a rounded highlight on hover.
pub fn toolbar_button(
    ui: &mut Ui,
    p: &Palette,
    icon: Icon,
    tooltip: &str,
    enabled: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(32.0, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if enabled && (response.hovered() || response.is_pointer_button_down_on()) {
        let fill = if response.is_pointer_button_down_on() {
            p.sidebar_selection
        } else {
            p.field
        };
        ui.painter().rect_filled(rect, 6.0, fill);
    }
    let color = if enabled {
        p.secondary
    } else {
        p.tertiary.gamma_multiply(0.6)
    };
    icons::paint(
            ui,
        Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
        icon,
        color,
    );
    response.on_hover_text(tooltip)
}

/// A filled accent button, the default action of a sheet.
pub fn primary_button(ui: &mut Ui, p: &Palette, text: &str, enabled: bool) -> Response {
    let button = egui::Button::new(egui::RichText::new(text).color(if enabled {
        p.accent_text
    } else {
        p.tertiary
    }))
    .fill(if enabled { p.accent } else { p.field })
    .stroke(Stroke::NONE)
    .corner_radius(6.0)
    .min_size(vec2(84.0, 24.0));
    ui.add_enabled(enabled, button)
}

pub fn secondary_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(text)
            .corner_radius(6.0)
            .min_size(vec2(84.0, 24.0)),
    )
}

/// A thin capsule progress bar. `None` draws an indeterminate shimmer.
pub fn progress_bar(ui: &mut Ui, p: &Palette, rect: Rect, fraction: Option<f64>, color: Color32) {
    let painter = ui.painter();
    let radius = CornerRadius::same((rect.height() / 2.0) as u8);
    painter.rect_filled(rect, radius, p.track);
    match fraction {
        Some(f) => {
            let w = (rect.width() * f.clamp(0.0, 1.0) as f32).max(if f > 0.0 {
                rect.height()
            } else {
                0.0
            });
            painter.rect_filled(
                Rect::from_min_size(rect.min, vec2(w, rect.height())),
                radius,
                color,
            );
        }
        None => {
            let t = ui.input(|i| i.time) as f32;
            let span = rect.width() * 0.25;
            let x = rect.left() + ((t * 0.6).fract() * (rect.width() + span)) - span;
            let bar = Rect::from_min_max(
                pos2(x.max(rect.left()), rect.top()),
                pos2((x + span).min(rect.right()), rect.bottom()),
            );
            if bar.width() > 0.0 {
                painter.rect_filled(bar, radius, color);
            }
            ui.ctx().request_repaint();
        }
    }
}

/// The segment map: each connection's range and how far it got.
pub fn segment_map(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    total: u64,
    segments: &[rdm_core::SegmentProgress],
) {
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, p.track);
    if total == 0 {
        return;
    }
    let x = |b: u64| rect.left() + rect.width() * (b as f64 / total as f64) as f32;
    for s in segments {
        let start = x(s.offset);
        let done = x(s.offset + s.downloaded);
        let color = if s.active {
            p.accent
        } else {
            p.accent.gamma_multiply(0.55)
        };
        if done > start {
            painter.rect_filled(
                Rect::from_min_max(pos2(start, rect.top()), pos2(done, rect.bottom())),
                0.0,
                color,
            );
        }
        painter.line_segment(
            [pos2(start, rect.top()), pos2(start, rect.bottom())],
            Stroke::new(1.0_f32, p.content),
        );
    }
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(0.5_f32, p.separator),
        StrokeKind::Inside,
    );
}

/// A segmented control (`NSSegmentedControl`): the selected segment is a raised, lighter pill.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    p: &Palette,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let font = FontId::proportional(12.5);
    let widths: Vec<f32> = options
        .iter()
        .map(|(_, l)| {
            ui.fonts(|f| {
                f.layout_no_wrap(l.to_string(), font.clone(), p.text)
                    .size()
                    .x
            }) + 24.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 24.0), Sense::hover());
    ui.painter().rect_filled(rect, 7.0, p.field);
    let mut x = rect.left() + 2.0;
    let mut changed = false;
    for ((opt, label), w) in options.iter().zip(widths) {
        let r = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, rect.height() - 4.0));
        let resp = ui.interact(r, ui.id().with(label), Sense::click());
        let selected = *value == *opt;
        if selected {
            ui.painter().rect_filled(
                r.translate(vec2(0.0, 0.5)),
                6.0,
                p.shadow.gamma_multiply(0.5),
            );
            ui.painter()
                .rect_filled(r, 6.0, if p.dark { p.control_hover } else { p.content });
        }
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            *label,
            font.clone(),
            if selected || resp.hovered() {
                p.text
            } else {
                p.secondary
            },
        );
        if resp.clicked() && !selected {
            *value = *opt;
            changed = true;
        }
        x += w;
    }
    changed
}

/// A rounded search field with a magnifier.
pub fn search_field(ui: &mut Ui, p: &Palette, text: &mut String, width: f32) -> Response {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(vec2(width, 26.0), layout, |ui| {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 7.0, p.field);
        icons::paint(
            ui,
            Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(12.0, 12.0)),
            Icon::Search,
            p.secondary,
        );
        ui.add_space(24.0);
        ui.add(
            egui::TextEdit::singleline(text)
                .hint_text(egui::RichText::new("Search").color(p.tertiary))
                .frame(false)
                .desired_width(width - 34.0),
        )
    })
    .inner
}

/// Text cut to one line with an ellipsis.
pub fn truncated(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts(|f| f.layout_job(job))
}

/// A label column + control row in a settings form.
pub fn form_row(ui: &mut Ui, p: &Palette, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(170.0, 22.0), Sense::hover());
        ui.painter().text(
            pos2(rect.right() - 4.0, rect.center().y),
            Align2::RIGHT_CENTER,
            label,
            FontId::proportional(13.0),
            p.text,
        );
        add(ui);
    });
}
