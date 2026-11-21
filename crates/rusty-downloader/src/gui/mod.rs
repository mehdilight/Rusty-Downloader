//! The window: a macOS-style layout with a source-list sidebar, a unified toolbar, the download
//! list, an inspector for the selected download, and sheets for adding downloads and settings.

mod icons;
mod sheets;
mod style;
mod widgets;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Key, Margin, Rect, Sense, Stroke, StrokeKind,
};
use rdm_core::util::{format_bytes, format_duration};
use rdm_integration::{capture::MediaTracker, Capture, IntegrationServer};
use rdm_manager::{DownloadManager, DownloadView, Paths, Settings, Status, Theme};
use tokio::sync::mpsc;

use icons::Icon;
use sheets::Sheet;
use style::Palette;

const IS_MAC: bool = cfg!(target_os = "macos");

pub fn run(runtime: tokio::runtime::Runtime, urls: Vec<String>) -> anyhow::Result<()> {
    let _guard = runtime.enter();
    let paths = Paths::for_user();
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();

    // The integration port doubles as the single-instance lock: a second launch hands its links to
    // the running window and exits.
    let (tx, rx) = mpsc::unbounded_channel();
    let listener = runtime.block_on(async {
        let probe = tokio::net::TcpListener::bind(("127.0.0.1", settings.integration_port)).await;
        match probe {
            Ok(l) => Ok(Some(l)),
            Err(_) if rdm_integration::signal_running_instance(settings.integration_port, urls.clone()).await => Err(()),
            Err(e) => {
                tracing::warn!(error = %e, "browser integration is off: port {} is taken", settings.integration_port);
                Ok(None)
            }
        }
    });
    let Ok(listener) = listener else {
        eprintln!("Rusty Downloader is already running; brought it to the front.");
        return Ok(());
    };

    let manager = DownloadManager::open(paths)?;
    let server = IntegrationServer::new(manager.clone(), tx.clone());
    let media = server.media();
    let integration_on = listener.is_some();
    if let Some(l) = listener {
        runtime.spawn(server.serve(l));
    }
    for d in crate::cli::urls_to_downloads(&urls) {
        let _ = tx.send(Capture::Video(d));
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Rusty Downloader")
        .with_app_id("rusty-downloader")
        .with_inner_size([980.0, 620.0])
        .with_min_inner_size([720.0, 420.0]);
    if IS_MAC {
        // Unified title bar: the traffic lights float over the sidebar, as in Finder or Mail.
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    let handle = runtime.handle().clone();
    let shutdown_manager = manager.clone();
    eframe::run_native(
        "Rusty Downloader",
        options,
        Box::new(move |cc| {
            Ok(Box::new(App::new(
                cc,
                manager,
                rx,
                media,
                handle,
                integration_on,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    runtime.block_on(shutdown_manager.shutdown());
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    All,
    Active,
    Completed,
    Unfinished,
    Category(String),
}

pub struct App {
    manager: DownloadManager,
    runtime: tokio::runtime::Handle,
    media: Arc<MediaTracker>,
    captures: Arc<Mutex<VecDeque<Capture>>>,
    integration_on: bool,
    palette: Palette,
    filter: Filter,
    search: String,
    selected: Option<String>,
    sheet: Option<Sheet>,
    /// Cached each frame.
    downloads: Vec<DownloadView>,
    settings: Settings,
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        manager: DownloadManager,
        mut rx: mpsc::UnboundedReceiver<Capture>,
        media: Arc<MediaTracker>,
        runtime: tokio::runtime::Handle,
        integration_on: bool,
    ) -> Self {
        style::install_fonts(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let captures = Arc::new(Mutex::new(VecDeque::new()));

        // Wake the UI when something happens in the background.
        let ctx = cc.egui_ctx.clone();
        let queue = captures.clone();
        runtime.spawn(async move {
            while let Some(c) = rx.recv().await {
                queue.lock().unwrap().push_back(c);
                ctx.request_repaint();
            }
        });
        let ctx = cc.egui_ctx.clone();
        let mut events = manager.subscribe();
        runtime.spawn(async move {
            while events.recv().await.is_ok() {
                ctx.request_repaint();
            }
        });

        let settings = manager.settings();
        let mut app = Self {
            manager,
            runtime,
            media,
            captures,
            integration_on,
            palette: Palette::LIGHT,
            filter: Filter::All,
            search: String::new(),
            selected: None,
            sheet: None,
            downloads: Vec::new(),
            settings,
        };
        app.refresh_theme(&cc.egui_ctx, true);
        app
    }

    fn refresh_theme(&mut self, ctx: &egui::Context, force: bool) {
        let dark = match self.settings.theme {
            Theme::System => style::system_is_dark(ctx),
            Theme::Light => false,
            Theme::Dark => true,
        };
        if force || dark != self.palette.dark {
            self.palette = Palette::for_dark(dark);
            style::apply(ctx, &self.palette);
        }
    }

    fn visible(&self) -> Vec<&DownloadView> {
        let q = self.search.to_lowercase();
        self.downloads
            .iter()
            .filter(|d| match &self.filter {
                Filter::All => true,
                Filter::Active => d.status.is_active(),
                Filter::Completed => d.status == Status::Completed,
                Filter::Unfinished => matches!(d.status, Status::Paused | Status::Failed),
                Filter::Category(c) => d.category.as_deref() == Some(c.as_str()),
            })
            .filter(|d| {
                q.is_empty()
                    || d.file_name.to_lowercase().contains(&q)
                    || d.url.to_lowercase().contains(&q)
            })
            .collect()
    }

    fn selected_view(&self) -> Option<&DownloadView> {
        let id = self.selected.as_ref()?;
        self.downloads.iter().find(|d| &d.id == id)
    }

    fn handle_captures(&mut self, ctx: &egui::Context) {
        if self.sheet.is_some() {
            // One sheet at a time; the rest wait their turn. "Show" never waits.
            let mut q = self.captures.lock().unwrap();
            if let Some(pos) = q.iter().position(|c| matches!(c, Capture::Show(_))) {
                if let Some(Capture::Show(args)) = q.remove(pos) {
                    drop(q);
                    self.bring_to_front(ctx, args);
                }
            }
            return;
        }
        let next = self.captures.lock().unwrap().pop_front();
        match next {
            Some(Capture::Download { download, size }) => {
                self.bring_to_front(ctx, Vec::new());
                self.sheet = Some(Sheet::new_download(&self.settings, download, size, true));
            }
            Some(Capture::Video(download)) => {
                self.bring_to_front(ctx, Vec::new());
                self.sheet = Some(Sheet::new_download(&self.settings, download, None, true));
            }
            Some(Capture::Batch(list)) => {
                self.bring_to_front(ctx, Vec::new());
                self.sheet = Some(Sheet::batch(list));
            }
            Some(Capture::Show(args)) => self.bring_to_front(ctx, args),
            None => {}
        }
    }

    fn bring_to_front(&mut self, ctx: &egui::Context, args: Vec<String>) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        let downloads = crate::cli::urls_to_downloads(&args);
        let mut q = self.captures.lock().unwrap();
        for d in downloads {
            q.push_back(Capture::Video(d));
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.sheet.is_some() || ctx.wants_keyboard_input() {
            return;
        }
        let (new, settings, delete, pasted) = ctx.input(|i| {
            let pasted = i.events.iter().find_map(|e| match e {
                egui::Event::Paste(s) => Some(s.clone()),
                _ => None,
            });
            (
                i.modifiers.command && i.key_pressed(Key::N),
                i.modifiers.command && i.key_pressed(Key::Comma),
                i.key_pressed(Key::Delete)
                    || (i.modifiers.command && i.key_pressed(Key::Backspace)),
                pasted,
            )
        });
        if new {
            self.open_add_sheet(ctx);
        }
        if settings {
            self.sheet = Some(Sheet::settings(self.settings.clone()));
        }
        if delete {
            if let Some(id) = self.selected.clone() {
                self.sheet = Some(Sheet::confirm_delete(id));
            }
        }
        if let Some(text) = pasted {
            let urls: Vec<String> = text
                .split_whitespace()
                .filter(|u| u.starts_with("http"))
                .map(str::to_string)
                .collect();
            if !urls.is_empty() {
                let mut q = self.captures.lock().unwrap();
                for d in crate::cli::urls_to_downloads(&urls) {
                    q.push_back(Capture::Video(d));
                }
            }
        }
    }

    fn open_add_sheet(&mut self, ctx: &egui::Context) {
        // Prefill with a link on the clipboard, like most download managers.
        let _ = ctx;
        self.sheet = Some(Sheet::new_download(
            &self.settings,
            Default::default(),
            None,
            false,
        ));
    }

    // ----- sidebar -----

    fn sidebar(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        egui::SidePanel::left("sidebar")
            .exact_width(212.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin {
                left: 10,
                right: 10,
                top: if IS_MAC { 44 } else { 14 },
                bottom: 10,
            }))
            .show(ctx, |ui| {
                let downloads = self.downloads.clone();
                let count =
                    |f: &dyn Fn(&DownloadView) -> bool| downloads.iter().filter(|d| f(d)).count();
                let all = self.downloads.len();
                let active = count(&|d| d.status.is_active());
                let done = count(&|d| d.status == Status::Completed);
                let unfinished = count(&|d| matches!(d.status, Status::Paused | Status::Failed));

                section_header(ui, &p, "Downloads");
                self.sidebar_item(ui, Icon::Tray, "All Downloads", Filter::All, all, None);
                self.sidebar_item(
                    ui,
                    Icon::Download,
                    "Downloading",
                    Filter::Active,
                    active,
                    None,
                );
                self.sidebar_item(ui, Icon::Check, "Completed", Filter::Completed, done, None);
                self.sidebar_item(
                    ui,
                    Icon::Clock,
                    "Unfinished",
                    Filter::Unfinished,
                    unfinished,
                    None,
                );

                ui.add_space(10.0);
                section_header(ui, &p, "Categories");
                let categories = self.settings.categories.clone();
                for c in &categories {
                    let n = count(&|d| d.category.as_deref() == Some(c.id.as_str()));
                    let color = c
                        .color
                        .map(|rgb| {
                            Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
                        })
                        .unwrap_or(p.secondary);
                    self.sidebar_item(
                        ui,
                        Icon::Tag,
                        &c.name,
                        Filter::Category(c.id.clone()),
                        n,
                        Some(color),
                    );
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    let videos = self.media.items().len();
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                    let dot = if self.integration_on && self.settings.browser_integration {
                        p.green
                    } else {
                        p.tertiary
                    };
                    ui.painter().circle_filled(
                        pos2(rect.left() + 8.0, rect.top() + 10.0),
                        3.5,
                        dot,
                    );
                    ui.painter().text(
                        pos2(rect.left() + 18.0, rect.top() + 10.0),
                        Align2::LEFT_CENTER,
                        if self.integration_on {
                            "Browser integration"
                        } else {
                            "Browser integration off"
                        },
                        FontId::proportional(11.5),
                        p.secondary,
                    );
                    ui.painter().text(
                        pos2(rect.left() + 18.0, rect.top() + 25.0),
                        Align2::LEFT_CENTER,
                        format!(
                            "{videos} media found · port {}",
                            self.settings.integration_port
                        ),
                        FontId::proportional(10.5),
                        p.tertiary,
                    );
                });
            });
    }

    fn sidebar_item(
        &mut self,
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        filter: Filter,
        count: usize,
        tint: Option<Color32>,
    ) {
        let p = self.palette;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
        let selected = self.filter == filter;
        if selected {
            ui.painter().rect_filled(rect, 6.0, p.sidebar_selection);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, 6.0, p.sidebar_selection.gamma_multiply(0.45));
        }
        icons::paint(
            ui,
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(14.0, 14.0)),
            icon,
            tint.unwrap_or(p.accent),
        );
        let label = widgets::truncated(
            ui,
            label,
            FontId::proportional(13.0),
            p.text,
            rect.width() - 70.0,
        );
        ui.painter().galley(
            pos2(rect.left() + 32.0, rect.center().y - label.size().y / 2.0),
            label,
            p.text,
        );
        if count > 0 {
            ui.painter().text(
                pos2(rect.right() - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                count.to_string(),
                FontId::proportional(11.5),
                p.secondary,
            );
        }
        if resp.clicked() {
            self.filter = filter;
        }
    }

    // ----- toolbar -----

    fn toolbar(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        egui::TopBottomPanel::top("toolbar")
            .exact_height(52.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.toolbar)
                    .inner_margin(Margin::symmetric(14, 0)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range().expand(14.0),
                    rect.bottom(),
                    Stroke::new(1.0_f32, p.separator),
                );
                // Lets the window be dragged by its toolbar, as on macOS.
                let drag = ui.interact(rect, ui.id().with("drag"), Sense::click_and_drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }

                ui.horizontal_centered(|ui| {
                    let (title, subtitle) = self.title();
                    ui.vertical(|ui| {
                        ui.add_space(9.0);
                        ui.label(egui::RichText::new(title).strong().size(15.0).color(p.text));
                        ui.label(egui::RichText::new(subtitle).size(11.0).color(p.secondary));
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::search_field(ui, &p, &mut self.search, 180.0);
                        ui.add_space(6.0);
                        if widgets::toolbar_button(ui, &p, Icon::Gear, "Settings (⌘,)", true)
                            .clicked()
                        {
                            self.sheet = Some(Sheet::settings(self.settings.clone()));
                        }
                        separator_v(ui, &p);
                        let sel = self.selected_view().cloned();
                        let has = sel.is_some();
                        if widgets::toolbar_button(ui, &p, Icon::Folder, "Show in folder", has)
                            .clicked()
                        {
                            if let Some(d) = &sel {
                                reveal(d);
                            }
                        }
                        if widgets::toolbar_button(ui, &p, Icon::Trash, "Remove", has).clicked() {
                            if let Some(d) = &sel {
                                self.sheet = Some(Sheet::confirm_delete(d.id.clone()));
                            }
                        }
                        let can_pause = sel.as_ref().is_some_and(|d| d.status.is_active());
                        let can_resume = sel
                            .as_ref()
                            .is_some_and(|d| matches!(d.status, Status::Paused | Status::Failed));
                        if widgets::toolbar_button(ui, &p, Icon::Pause, "Pause", can_pause)
                            .clicked()
                        {
                            if let Some(d) = &sel {
                                let _ = self.manager.pause(&d.id);
                            }
                        }
                        if widgets::toolbar_button(ui, &p, Icon::Play, "Resume", can_resume)
                            .clicked()
                        {
                            if let Some(d) = &sel {
                                let _ = self.manager.resume(&d.id);
                            }
                        }
                        if self.filter == Filter::Completed
                            && widgets::toolbar_button(
                                ui,
                                &p,
                                Icon::Broom,
                                "Clear completed",
                                self.downloads.iter().any(|d| d.status == Status::Completed),
                            )
                            .clicked()
                        {
                            self.manager.clear_completed();
                        }
                        if widgets::toolbar_button(ui, &p, Icon::Plus, "New download (⌘N)", true)
                            .clicked()
                        {
                            self.open_add_sheet(ctx);
                        }
                    });
                });
            });
    }

    fn title(&self) -> (String, String) {
        let title = match &self.filter {
            Filter::All => "All Downloads".to_string(),
            Filter::Active => "Downloading".to_string(),
            Filter::Completed => "Completed".to_string(),
            Filter::Unfinished => "Unfinished".to_string(),
            Filter::Category(id) => self
                .settings
                .categories
                .iter()
                .find(|c| &c.id == id)
                .map(|c| c.name.clone())
                .unwrap_or_default(),
        };
        let running: Vec<&DownloadView> = self
            .downloads
            .iter()
            .filter(|d| d.status == Status::Downloading)
            .collect();
        let speed: f64 = running.iter().map(|d| d.speed).sum();
        let subtitle = if running.is_empty() {
            format!(
                "{} item{}",
                self.visible().len(),
                if self.visible().len() == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "{} active · {}/s",
                running.len(),
                format_bytes(speed as u64)
            )
        };
        (title, subtitle)
    }

    // ----- inspector -----

    fn inspector(&mut self, ctx: &egui::Context) {
        let Some(d) = self.selected_view().cloned() else {
            return;
        };
        let p = self.palette;
        egui::TopBottomPanel::bottom("inspector")
            .exact_height(150.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.toolbar)
                    .inner_margin(Margin::symmetric(18, 12)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range().expand(18.0),
                    rect.top() - 12.0,
                    Stroke::new(1.0_f32, p.separator),
                );
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&d.file_name).strong().color(p.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(status_text(&d))
                                .size(11.5)
                                .color(status_color(&p, &d)),
                        );
                    });
                });
                ui.add_space(4.0);
                egui::Grid::new("inspector-grid")
                    .num_columns(2)
                    .spacing([12.0, 3.0])
                    .show(ui, |ui| {
                        let key = |ui: &mut egui::Ui, k: &str| {
                            ui.label(egui::RichText::new(k).size(11.5).color(p.secondary))
                        };
                        let val = |ui: &mut egui::Ui, v: String| {
                            let g = widgets::truncated(
                                ui,
                                &v,
                                FontId::proportional(11.5),
                                p.text,
                                ui.available_width() - 10.0,
                            );
                            ui.label(egui::WidgetText::from(g)).on_hover_text(v);
                        };
                        key(ui, "Source");
                        val(ui, d.url.clone());
                        ui.end_row();
                        key(ui, "Where");
                        val(
                            ui,
                            d.path
                                .clone()
                                .unwrap_or_else(|| d.folder.clone())
                                .display()
                                .to_string(),
                        );
                        ui.end_row();
                        key(ui, "Size");
                        val(
                            ui,
                            match d.total {
                                Some(t) => format!(
                                    "{} of {}{}",
                                    format_bytes(d.downloaded),
                                    format_bytes(t),
                                    if d.resumable { "  ·  resumable" } else { "" }
                                ),
                                None => format_bytes(d.downloaded),
                            },
                        );
                        ui.end_row();
                    });
                if let (Some(total), false) = (d.total, d.segments.is_empty()) {
                    ui.add_space(6.0);
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
                    widgets::segment_map(ui, &p, r, total, &d.segments);
                }
            });
    }

    // ----- list -----

    fn list(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.content))
            .show(ctx, |ui| {
                let visible: Vec<DownloadView> = self.visible().into_iter().cloned().collect();
                if visible.is_empty() {
                    empty_state(ui, &p, self.downloads.is_empty());
                    return;
                }
                // A click on empty space clears the selection. Registered first, so the rows on top of
                // it get their own clicks.
                if ui
                    .interact(ui.max_rect(), ui.id().with("bg"), Sense::click())
                    .clicked()
                {
                    self.selected = None;
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        for (i, d) in visible.iter().enumerate() {
                            self.row(ui, i, d);
                        }
                        ui.add_space(6.0);
                    });
            });
    }

    fn row(&mut self, ui: &mut egui::Ui, index: usize, d: &DownloadView) {
        let p = self.palette;
        let width = ui.available_width();
        let (outer, resp) = ui.allocate_exact_size(vec2(width, 60.0), Sense::click());
        let rect = outer.shrink2(vec2(8.0, 1.0));
        let selected = self.selected.as_deref() == Some(d.id.as_str());
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, 8.0, p.selection);
        } else if index % 2 == 1 {
            painter.rect_filled(rect, 8.0, p.row_alt);
        }
        if resp.hovered() && !selected {
            painter.rect_stroke(
                rect,
                8.0,
                Stroke::new(1.0_f32, p.separator),
                StrokeKind::Inside,
            );
        }

        // File-type tile.
        let tile =
            Rect::from_center_size(pos2(rect.left() + 30.0, rect.center().y), vec2(34.0, 34.0));
        let tint = self.category_color(d).unwrap_or(p.accent);
        let tile_tint = if d.status == Status::Failed {
            p.red
        } else {
            tint
        };
        painter.rect_filled(
            tile,
            8.0,
            tile_tint.gamma_multiply(if p.dark { 0.35 } else { 0.16 }),
        );
        let (glyph, tint) = if d.status == Status::Failed {
            (Icon::Warning, p.red)
        } else {
            (icons::for_file(&d.file_name), tint)
        };
        icons::paint(ui, tile.shrink(9.0), glyph, tint);

        let text_left = tile.right() + 12.0;
        let actions_w = 70.0;
        let text_w = rect.right() - actions_w - text_left;
        let name = widgets::truncated(ui, &d.file_name, FontId::proportional(13.0), p.text, text_w);
        painter.galley(pos2(text_left, rect.top() + 9.0), name, p.text);

        let bar = Rect::from_min_size(
            pos2(text_left, rect.top() + 30.0),
            vec2(text_w.max(10.0), 5.0),
        );
        // Only a running download with no known size gets the indeterminate bar.
        let known = d.fraction().or(Some(0.0));
        match d.status {
            Status::Completed => {}
            Status::Downloading if d.assembling => {
                widgets::progress_bar(ui, &p, bar, None, p.accent)
            }
            Status::Downloading => widgets::progress_bar(ui, &p, bar, d.fraction(), p.accent),
            Status::Failed => widgets::progress_bar(ui, &p, bar, known, p.red),
            _ => widgets::progress_bar(ui, &p, bar, known, p.tertiary),
        }
        let detail_y = if d.status == Status::Completed {
            rect.top() + 34.0
        } else {
            rect.top() + 46.0
        };
        let detail = widgets::truncated(
            ui,
            &detail_text(d),
            FontId::proportional(11.0),
            status_color(&p, d),
            text_w,
        );
        ui.painter().galley(
            pos2(text_left, detail_y - detail.size().y / 2.0),
            detail,
            p.secondary,
        );

        // Inline actions, like Safari's downloads list.
        let a1 =
            Rect::from_center_size(pos2(rect.right() - 50.0, rect.center().y), vec2(24.0, 24.0));
        let a2 =
            Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(24.0, 24.0));
        let (icon, action) = match d.status {
            Status::Downloading | Status::Queued => (Icon::Pause, RowAction::Pause),
            Status::Paused | Status::Failed => (Icon::Play, RowAction::Resume),
            Status::Completed => (Icon::Search, RowAction::Reveal),
        };
        if self.round_action(ui, a1, icon, &d.id, "a1") {
            self.do_action(action, d);
        }
        if self.round_action(ui, a2, Icon::Trash, &d.id, "a2") {
            self.sheet = Some(Sheet::confirm_delete(d.id.clone()));
        }

        if resp.clicked() {
            self.selected = Some(d.id.clone());
        }
        if resp.double_clicked() && d.status == Status::Completed {
            open_file(d);
        }
        resp.context_menu(|ui| {
            self.selected = Some(d.id.clone());
            if d.status == Status::Completed && ui.button("Open").clicked() {
                open_file(d);
                ui.close_menu();
            }
            if ui.button("Show in Folder").clicked() {
                reveal(d);
                ui.close_menu();
            }
            if ui.button("Copy Link").clicked() {
                ui.ctx().copy_text(d.url.clone());
                ui.close_menu();
            }
            ui.separator();
            if d.status.is_active() && ui.button("Pause").clicked() {
                let _ = self.manager.pause(&d.id);
                ui.close_menu();
            }
            if matches!(d.status, Status::Paused | Status::Failed) && ui.button("Resume").clicked()
            {
                let _ = self.manager.resume(&d.id);
                ui.close_menu();
            }
            if d.status == Status::Completed && ui.button("Download Again").clicked() {
                let _ = self.manager.resume(&d.id);
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Remove…").clicked() {
                self.sheet = Some(Sheet::confirm_delete(d.id.clone()));
                ui.close_menu();
            }
        });
    }

    fn round_action(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        icon: Icon,
        id: &str,
        salt: &str,
    ) -> bool {
        let p = self.palette;
        let resp = ui.interact(rect, ui.id().with((id, salt)), Sense::click());
        let fill = if resp.hovered() { p.accent } else { p.field };
        ui.painter()
            .circle_filled(rect.center(), rect.width() / 2.0, fill);
        icons::paint(
            ui,
            rect.shrink(7.0),
            icon,
            if resp.hovered() {
                p.accent_text
            } else {
                p.secondary
            },
        );
        resp.clicked()
    }

    fn do_action(&mut self, action: RowAction, d: &DownloadView) {
        match action {
            RowAction::Pause => {
                let _ = self.manager.pause(&d.id);
            }
            RowAction::Resume => {
                let _ = self.manager.resume(&d.id);
            }
            RowAction::Reveal => reveal(d),
        }
    }

    fn category_color(&self, d: &DownloadView) -> Option<Color32> {
        let id = d.category.as_ref()?;
        let rgb = self
            .settings
            .categories
            .iter()
            .find(|c| &c.id == id)?
            .color?;
        Some(Color32::from_rgb(
            (rgb >> 16) as u8,
            (rgb >> 8) as u8,
            rgb as u8,
        ))
    }
}

#[derive(Clone, Copy)]
enum RowAction {
    Pause,
    Resume,
    Reveal,
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.settings = self.manager.settings();
        self.refresh_theme(ctx, false);
        self.downloads = self.manager.list();
        self.handle_captures(ctx);
        self.handle_keys(ctx);

        self.sidebar(ctx);
        self.toolbar(ctx);
        self.inspector(ctx);
        self.list(ctx);
        sheets::show(self, ctx);

        // Live progress while anything runs; otherwise only on events.
        if self.downloads.iter().any(|d| d.status.is_active()) {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.palette.window.to_normalized_gamma_f32()
    }
}

fn section_header(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(text)
                .size(11.0)
                .strong()
                .color(p.tertiary),
        );
    });
    ui.add_space(1.0);
}

fn separator_v(ui: &mut egui::Ui, p: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(9.0, 22.0), Sense::hover());
    ui.painter()
        .vline(r.center().x, r.y_range(), Stroke::new(1.0_f32, p.separator));
}

fn empty_state(ui: &mut egui::Ui, p: &Palette, nothing_at_all: bool) {
    let rect = ui.max_rect();
    let c = rect.center() - vec2(0.0, 30.0);
    icons::paint(
            ui,
        Rect::from_center_size(c, vec2(54.0, 54.0)),
        Icon::Download,
        p.tertiary,
    );
    ui.painter().text(
        c + vec2(0.0, 50.0),
        Align2::CENTER_CENTER,
        if nothing_at_all {
            "No Downloads"
        } else {
            "Nothing Here"
        },
        FontId::proportional(17.0),
        p.secondary,
    );
    ui.painter().text(
        c + vec2(0.0, 74.0),
        Align2::CENTER_CENTER,
        if nothing_at_all {
            "Click + or paste a link (⌘V) to start a download."
        } else {
            "No downloads match this view."
        },
        FontId::proportional(12.0),
        p.tertiary,
    );
}

fn status_text(d: &DownloadView) -> String {
    match d.status {
        Status::Downloading if d.assembling => "Assembling…".into(),
        Status::Downloading if d.connections > 0 => format!(
            "Downloading · {} connection{}",
            d.connections,
            if d.connections == 1 { "" } else { "s" }
        ),
        Status::Downloading => "Connecting…".into(),
        s => s.label().into(),
    }
}

fn status_color(p: &Palette, d: &DownloadView) -> Color32 {
    match d.status {
        Status::Failed => p.red,
        Status::Completed => p.secondary,
        Status::Paused => p.orange,
        _ => p.secondary,
    }
}

fn detail_text(d: &DownloadView) -> String {
    let size = match d.total {
        Some(t) if d.status != Status::Completed => {
            format!("{} of {}", format_bytes(d.downloaded), format_bytes(t))
        }
        Some(t) => format_bytes(t),
        None if d.downloaded > 0 => format_bytes(d.downloaded),
        None => String::new(),
    };
    let join = |parts: Vec<String>| {
        parts
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" — ")
    };
    match d.status {
        Status::Downloading if d.assembling => join(vec![size, "Joining segments…".into()]),
        Status::Downloading => join(vec![
            size,
            if d.speed > 0.0 {
                format!("{}/s", format_bytes(d.speed as u64))
            } else {
                "Connecting…".into()
            },
            d.eta
                .map(|e| format!("{} left", format_duration(e)))
                .unwrap_or_default(),
        ]),
        Status::Queued => join(vec![size, "Waiting".into()]),
        Status::Paused => join(vec![size, "Paused".into()]),
        Status::Failed => join(vec![
            size,
            d.error.clone().unwrap_or_else(|| "Failed".into()),
        ]),
        Status::Completed => join(vec![
            size,
            d.folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| d.folder.display().to_string()),
            d.completed_at.map(ago).unwrap_or_default(),
        ]),
    }
}

/// "Just now", "5 min ago", "Yesterday", ...
fn ago(at: u64) -> String {
    let secs = rdm_manager::record::now_secs().saturating_sub(at);
    match secs {
        0..=59 => "Just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86399 => format!("{} h ago", secs / 3600),
        86400..=172799 => "Yesterday".into(),
        _ => format!("{} days ago", secs / 86400),
    }
}

fn open_file(d: &DownloadView) {
    if let Some(path) = &d.path {
        if let Err(e) = open::that_detached(path) {
            tracing::warn!(error = %e, "could not open file");
        }
    }
}

/// Shows the file selected in the platform's file manager.
fn reveal(d: &DownloadView) {
    let target = d.path.clone().filter(|p| p.exists());
    let result = match &target {
        #[cfg(target_os = "macos")]
        Some(path) => std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map(|_| ()),
        #[cfg(target_os = "windows")]
        Some(path) => std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .map(|_| ()),
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        Some(path) => open::that_detached(path.parent().unwrap_or(Path::new("."))),
        None => {
            let _ = std::fs::create_dir_all(&d.folder);
            open::that_detached(&d.folder)
        }
    };
    if let Err(e) = result {
        tracing::warn!(error = %e, "could not open the folder");
    }
}
