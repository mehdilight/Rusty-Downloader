//! Small macOS-style controls.

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Response, Sense, Stroke,
    StrokeKind, Ui,
};

use super::icons::{self, Icon};
use super::style::Palette;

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

/// A round toolbar button with its caption underneath, as in macOS 26 toolbars.
pub fn glass_button(
    ui: &mut Ui,
    p: &Palette,
    icon: Icon,
    caption: &str,
    enabled: bool,
) -> Response {
    let font = FontId::proportional(11.0);
    let caption_w = ui.fonts(|f| {
        f.layout_no_wrap(caption.to_string(), font.clone(), p.text)
            .size()
            .x
    });
    let width = caption_w.max(30.0) + 8.0;
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 46.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let center = pos2(rect.center().x, rect.top() + 15.0);
    let pressed = enabled && response.is_pointer_button_down_on();
    let fill = if pressed {
        p.control_hover
    } else if enabled && response.hovered() {
        p.control
    } else {
        p.glass
    };
    ui.painter()
        .circle(center, 15.0, fill, Stroke::new(1.0_f32, p.glass_border));
    let glyph = if enabled { p.text } else { p.tertiary };
    icons::paint(
        ui,
        Rect::from_center_size(center, vec2(16.0, 16.0)),
        icon,
        glyph,
    );
    ui.painter().text(
        pos2(rect.center().x, rect.bottom() - 6.0),
        Align2::CENTER_CENTER,
        caption,
        font,
        if enabled { p.secondary } else { p.tertiary },
    );
    response
}

/// The sidebar toggle: a capsule with the sidebar glyph and a chevron, captioned "View".
pub fn view_button(ui: &mut Ui, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(48.0, 46.0), Sense::click());
    let capsule =
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 15.0), vec2(46.0, 30.0));
    let fill = if response.hovered() {
        p.control
    } else {
        p.glass
    };
    ui.painter().rect(
        capsule,
        15.0,
        fill,
        Stroke::new(1.0_f32, p.glass_border),
        StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Rect::from_center_size(
            pos2(capsule.left() + 17.0, capsule.center().y),
            vec2(16.0, 16.0),
        ),
        Icon::Sidebar,
        p.text,
    );
    icons::paint(
        ui,
        Rect::from_center_size(
            pos2(capsule.right() - 12.0, capsule.center().y),
            vec2(11.0, 11.0),
        ),
        Icon::ChevronDown,
        p.secondary,
    );
    ui.painter().text(
        pos2(rect.center().x, rect.bottom() - 6.0),
        Align2::CENTER_CENTER,
        "View",
        FontId::proportional(11.0),
        p.secondary,
    );
    response.on_hover_text("Show or hide the sidebar")
}

/// A large value in an outlined box with a small upper-case caption under it.
pub fn value_box(ui: &Ui, p: &Palette, right_top: egui::Pos2, value: &str, caption: &str) {
    let value_galley =
        ui.fonts(|f| f.layout_no_wrap(value.to_string(), FontId::proportional(18.0), p.text));
    let caption = caption.to_uppercase();
    let caption_galley =
        ui.fonts(|f| f.layout_no_wrap(caption, FontId::proportional(9.5), p.secondary));
    let w = value_galley.size().x.max(caption_galley.size().x) + 28.0;
    let boxed = Rect::from_min_size(pos2(right_top.x - w, right_top.y), vec2(w, 32.0));
    ui.painter().rect_stroke(
        boxed,
        4.0,
        Stroke::new(1.0_f32, p.tertiary),
        StrokeKind::Inside,
    );
    let vs = value_galley.size();
    ui.painter()
        .galley(boxed.center() - vs / 2.0, value_galley, p.text);
    let cs = caption_galley.size();
    ui.painter().galley(
        pos2(boxed.center().x - cs.x / 2.0, boxed.bottom() + 4.0),
        caption_galley,
        p.secondary,
    );
}

/// An outlined two-column table of `label: value` rows separated by hairlines.
pub fn info_table(ui: &mut Ui, p: &Palette, left: &[(&str, String)], right: &[(&str, String)]) {
    let rows = left.len().max(right.len());
    let row_h = 25.0;
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), rows as f32 * row_h),
        Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, p.separator),
        StrokeKind::Inside,
    );
    let mid = rect.center().x;
    painter.vline(
        mid,
        rect.y_range().shrink(4.0),
        Stroke::new(1.0_f32, p.separator),
    );
    let font = FontId::proportional(12.5);
    for (col, items) in [left, right].into_iter().enumerate() {
        let (x0, x1) = if col == 0 {
            (rect.left() + 10.0, mid - 10.0)
        } else {
            (mid + 10.0, rect.right() - 10.0)
        };
        for (i, (label, value)) in items.iter().enumerate() {
            let y = rect.top() + row_h * i as f32;
            if i > 0 {
                painter.hline(x0 - 4.0..=x1 + 4.0, y, Stroke::new(1.0_f32, p.separator));
            }
            let cy = y + row_h / 2.0;
            let label_g = ui.fonts(|f| f.layout_no_wrap(format!("{label}:"), font.clone(), p.text));
            let lw = label_g.size().x;
            painter.galley(pos2(x0, cy - label_g.size().y / 2.0), label_g, p.text);
            let value_g = truncated(
                ui,
                value,
                font.clone(),
                p.text,
                (x1 - x0 - lw - 12.0).max(10.0),
            );
            painter.galley(
                pos2(x1 - value_g.size().x, cy - value_g.size().y / 2.0),
                value_g,
                p.text,
            );
        }
    }
}

/// A capsule bar in an outline, filled per `parts` (fraction, color), with a legend beneath:
/// a dot, a bold label and a grey value per entry.
pub fn usage_bar(
    ui: &mut Ui,
    p: &Palette,
    parts: &[(f32, Color32)],
    legend: &[(Color32, bool, &str, String)],
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, p.track);
    let mut x = rect.left();
    for (fraction, color) in parts {
        let w = rect.width() * fraction.clamp(0.0, 1.0);
        if w > 0.5 {
            let r = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
            painter.rect_filled(r.intersect(rect), 4.0, *color);
        }
        x += w;
    }
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, p.tertiary),
        StrokeKind::Inside,
    );
    ui.add_space(6.0);
    let (legend_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let col_w = legend_rect.width() / legend.len().max(1) as f32;
    for (i, (color, filled, label, value)) in legend.iter().enumerate() {
        let x = legend_rect.left() + col_w * i as f32;
        let dot = Rect::from_center_size(pos2(x + 5.0, legend_rect.top() + 7.0), vec2(9.0, 9.0));
        if *filled {
            ui.painter().rect_filled(dot, 2.5, *color);
        }
        ui.painter().rect_stroke(
            dot,
            2.5,
            Stroke::new(1.0_f32, p.secondary),
            StrokeKind::Inside,
        );
        ui.painter().text(
            pos2(x + 15.0, legend_rect.top() + 7.0),
            Align2::LEFT_CENTER,
            *label,
            super::style::bold(12.5),
            p.text,
        );
        ui.painter().text(
            pos2(x + 15.0, legend_rect.top() + 24.0),
            Align2::LEFT_CENTER,
            value,
            FontId::proportional(11.5),
            p.secondary,
        );
    }
}
