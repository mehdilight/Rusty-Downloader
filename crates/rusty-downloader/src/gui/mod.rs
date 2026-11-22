//! The window: a macOS-style layout with a source-list sidebar, a unified toolbar, the download
//! list, an inspector for the selected download, and sheets for adding downloads and settings.

mod icons;
mod sheets;
mod style;
mod widgets;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Key, Margin, Rect, Sense, Stroke};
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
        .with_inner_size([1120.0, 760.0])
        .with_min_inner_size([820.0, 560.0]);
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
    show_sidebar: bool,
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
            show_sidebar: true,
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

    /// A floating source list, inset from the window edges, as in macOS 26.
    fn sidebar(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        egui::SidePanel::left("sidebar")
            .exact_width(236.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.window).inner_margin(Margin {
                left: 7,
                right: 0,
                top: 7,
                bottom: 7,
            }))
            .show_animated(ctx, self.show_sidebar, |ui| {
                egui::Frame::new()
                    .fill(p.sidebar)
                    .stroke(Stroke::new(1.0_f32, p.sidebar_border))
                    .corner_radius(16)
                    .inner_margin(Margin {
                        left: 9,
                        right: 9,
                        top: if IS_MAC { 40 } else { 14 },
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.sidebar_contents(ui);
                    });
            });
    }

    fn sidebar_contents(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        let downloads = self.downloads.clone();
        let count = |f: &dyn Fn(&DownloadView) -> bool| downloads.iter().filter(|d| f(d)).count();
        let all = downloads.len();
        let active = count(&|d| d.status.is_active());
        let done = count(&|d| d.status == Status::Completed);
        let unfinished = count(&|d| matches!(d.status, Status::Paused | Status::Failed));

        section_header(ui, &p, "Downloads");
        self.sidebar_item(ui, Icon::Tray, "All Downloads", Filter::All, all);
        self.sidebar_item(ui, Icon::Download, "Downloading", Filter::Active, active);
        self.sidebar_item(ui, Icon::Check, "Completed", Filter::Completed, done);
        self.sidebar_item(
            ui,
            Icon::Clock,
            "Unfinished",
            Filter::Unfinished,
            unfinished,
        );

        ui.add_space(12.0);
        section_header(ui, &p, "Categories");
        let categories = self.settings.categories.clone();
        for c in &categories {
            let n = count(&|d| d.category.as_deref() == Some(c.id.as_str()));
            self.sidebar_item(ui, Icon::Tag, &c.name, Filter::Category(c.id.clone()), n);
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            let videos = self.media.items().len();
            let running: Vec<&DownloadView> = downloads
                .iter()
                .filter(|d| d.status == Status::Downloading)
                .collect();
            let speed: f64 = running.iter().map(|d| d.speed).sum();
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            let on = self.integration_on && self.settings.browser_integration;
            ui.painter().circle_filled(
                pos2(rect.left() + 9.0, rect.top() + 10.0),
                3.5,
                if on { p.green } else { p.tertiary },
            );
            ui.painter().text(
                pos2(rect.left() + 19.0, rect.top() + 10.0),
                Align2::LEFT_CENTER,
                if on {
                    "Browser connected"
                } else {
                    "Browser integration off"
                },
                FontId::proportional(11.5),
                p.secondary,
            );
            let line2 = if running.is_empty() {
                format!(
                    "{videos} media found · port {}",
                    self.settings.integration_port
                )
            } else {
                format!(
                    "{} active · {}/s",
                    running.len(),
                    format_bytes(speed as u64)
                )
            };
            ui.painter().text(
                pos2(rect.left() + 19.0, rect.top() + 26.0),
                Align2::LEFT_CENTER,
                line2,
                FontId::proportional(10.5),
                p.tertiary,
            );
        });
    }

    fn sidebar_item(
        &mut self,
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        filter: Filter,
        count: usize,
    ) {
        let p = self.palette;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
        let selected = self.filter == filter;
        if selected {
            ui.painter().rect_filled(rect, 8.0, p.highlight);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, p.sidebar_selection);
        }
        let ink = if selected { p.accent_text } else { p.text };
        icons::paint(
            ui,
            Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(16.0, 16.0)),
            icon,
            ink,
        );
        let label = widgets::truncated(
            ui,
            label,
            FontId::proportional(13.0),
            ink,
            rect.width() - 76.0,
        );
        ui.painter().galley(
            pos2(rect.left() + 35.0, rect.center().y - label.size().y / 2.0),
            label,
            ink,
        );
        if count > 0 {
            ui.painter().text(
                pos2(rect.right() - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                count.to_string(),
                FontId::proportional(11.5),
                if selected {
                    p.accent_text.gamma_multiply(0.8)
                } else {
                    p.secondary
                },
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
            .exact_height(64.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.window).inner_margin(Margin {
                left: 12,
                right: 14,
                top: 8,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    egui::Rangef::new(rect.left() - 12.0, rect.right() + 14.0),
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

                ui.horizontal_top(|ui| {
                    if IS_MAC && !self.show_sidebar {
                        // Room for the traffic lights when the sidebar no longer holds them.
                        ui.add_space(72.0);
                    }
                    if widgets::view_button(ui, &p).clicked() {
                        self.show_sidebar = !self.show_sidebar;
                    }
                    ui.add_space(6.0);
                    let (title_rect, _) = ui.allocate_exact_size(vec2(220.0, 30.0), Sense::hover());
                    let title =
                        widgets::truncated(ui, &self.title(), style::bold(15.5), p.text, 220.0);
                    ui.painter().galley(
                        pos2(
                            title_rect.left(),
                            title_rect.center().y - title.size().y / 2.0 - 0.5,
                        ),
                        title,
                        p.text,
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let sel = self.selected_view().cloned();
                        let has = sel.is_some();
                        if widgets::glass_button(ui, &p, Icon::Gear, "Settings", true).clicked() {
                            self.sheet = Some(Sheet::settings(self.settings.clone()));
                        }
                        if widgets::glass_button(ui, &p, Icon::Folder, "Show", has).clicked() {
                            if let Some(d) = &sel {
                                reveal(d);
                            }
                        }
                        if widgets::glass_button(ui, &p, Icon::Trash, "Remove", has).clicked() {
                            if let Some(d) = &sel {
                                self.sheet = Some(Sheet::confirm_delete(d.id.clone()));
                            }
                        }
                        let can_pause = sel.as_ref().is_some_and(|d| d.status.is_active());
                        let can_resume = sel
                            .as_ref()
                            .is_some_and(|d| matches!(d.status, Status::Paused | Status::Failed));
                        if widgets::glass_button(ui, &p, Icon::Pause, "Pause", can_pause).clicked()
                        {
                            if let Some(d) = &sel {
                                let _ = self.manager.pause(&d.id);
                            }
                        }
                        if widgets::glass_button(ui, &p, Icon::Play, "Resume", can_resume).clicked()
                        {
                            if let Some(d) = &sel {
                                let _ = self.manager.resume(&d.id);
                            }
                        }
                        if self.filter == Filter::Completed {
                            let any = self.downloads.iter().any(|d| d.status == Status::Completed);
                            if widgets::glass_button(ui, &p, Icon::Broom, "Clear", any).clicked() {
                                self.manager.clear_completed();
                            }
                        }
                        if widgets::glass_button(ui, &p, Icon::Plus, "New", true).clicked() {
                            self.open_add_sheet(ctx);
                        }
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            ui.add_space(2.0);
                            widgets::search_field(ui, &p, &mut self.search, 170.0);
                        });
                    });
                });
            });
    }

    fn title(&self) -> String {
        match &self.filter {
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
        }
    }

    // ----- details -----

    /// The selected download in detail: a large header with its size in an outlined box, a
    /// capsule bar of what is done, and an outlined table of facts.
    fn details(&mut self, ctx: &egui::Context) {
        let Some(d) = self.selected_view().cloned() else {
            return;
        };
        let p = self.palette;
        egui::TopBottomPanel::bottom("details")
            .exact_height(304.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.window).inner_margin(Margin {
                left: 26,
                right: 26,
                top: 18,
                bottom: 18,
            }))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().hline(
                    full.x_range().expand(26.0),
                    full.top() - 18.0,
                    Stroke::new(1.0_f32, p.separator),
                );

                // Header
                let (head, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
                let tile = Rect::from_min_size(head.min, vec2(52.0, 52.0));
                ui.painter().rect_filled(tile, 12.0, p.field);
                let glyph = if d.status == Status::Failed {
                    Icon::Warning
                } else {
                    icons::for_file(&d.file_name)
                };
                icons::paint(
                    ui,
                    tile.shrink(13.0),
                    glyph,
                    if d.status == Status::Failed {
                        p.red
                    } else {
                        p.secondary
                    },
                );

                let size_text = d
                    .total
                    .map(format_bytes)
                    .unwrap_or_else(|| format_bytes(d.downloaded));
                let caption = match (d.status, d.total) {
                    (Status::Completed, _) => "file size".to_string(),
                    (_, Some(_)) => format!("{} downloaded", format_bytes(d.downloaded)),
                    (_, None) => "downloaded so far".to_string(),
                };
                widgets::value_box(
                    ui,
                    &p,
                    pos2(head.right(), head.top() + 6.0),
                    &size_text,
                    &caption,
                );

                let text_x = tile.right() + 16.0;
                let max_w = head.right() - 150.0 - text_x;
                let name = widgets::truncated(ui, &d.file_name, style::bold(21.0), p.text, max_w);
                ui.painter()
                    .galley(pos2(text_x, head.top() - 2.0), name, p.text);
                let host = url::Url::parse(&d.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_default();
                let kind = match d.kind {
                    rdm_manager::DownloadKind::Hls { .. } => "HLS stream",
                    rdm_manager::DownloadKind::Http => {
                        if d.resumable {
                            "HTTP · resumable"
                        } else {
                            "HTTP"
                        }
                    }
                };
                ui.painter().text(
                    pos2(text_x, head.top() + 32.0),
                    Align2::LEFT_CENTER,
                    format!("{} • {kind}", status_text(&d)),
                    FontId::proportional(13.0),
                    status_color(&p, &d),
                );
                ui.painter().text(
                    pos2(text_x, head.top() + 49.0),
                    Align2::LEFT_CENTER,
                    host,
                    FontId::proportional(11.5),
                    p.secondary,
                );

                ui.add_space(18.0);

                // Capsule bar
                let total = d.total.unwrap_or(0);
                let done_fraction = d.fraction().unwrap_or(0.0) as f32;
                let remaining = total.saturating_sub(d.downloaded);
                let bar_color = if d.status == Status::Failed {
                    p.red
                } else {
                    p.highlight
                };
                widgets::usage_bar(
                    ui,
                    &p,
                    &[(done_fraction, bar_color)],
                    &[
                        (
                            bar_color,
                            true,
                            "Downloaded",
                            format_bytes(if d.status == Status::Completed {
                                total.max(d.downloaded)
                            } else {
                                d.downloaded
                            }),
                        ),
                        (
                            p.track,
                            false,
                            "Remaining",
                            if d.status == Status::Completed {
                                "—".into()
                            } else if total > 0 {
                                format_bytes(remaining)
                            } else {
                                "Unknown".into()
                            },
                        ),
                        (
                            p.secondary,
                            false,
                            "Speed",
                            if d.speed > 0.0 {
                                format!("{}/s", format_bytes(d.speed as u64))
                            } else {
                                "—".into()
                            },
                        ),
                    ],
                );
                ui.add_space(12.0);

                // Table
                let saved = d
                    .path
                    .clone()
                    .unwrap_or_else(|| d.folder.clone())
                    .display()
                    .to_string();
                let added = ago(d.added_at);
                let left = [
                    ("Source", d.url.clone()),
                    ("Saved to", saved),
                    (
                        "Size",
                        d.total
                            .map(format_bytes)
                            .unwrap_or_else(|| "Unknown".into()),
                    ),
                    ("Added", added),
                ];
                let right = [
                    ("Status", status_text(&d)),
                    (
                        "Connections",
                        if d.connections > 0 {
                            d.connections.to_string()
                        } else {
                            "—".into()
                        },
                    ),
                    (
                        "Time left",
                        d.eta.map(format_duration).unwrap_or_else(|| "—".into()),
                    ),
                    (
                        "Category",
                        d.category
                            .clone()
                            .and_then(|id| {
                                self.settings
                                    .categories
                                    .iter()
                                    .find(|c| c.id == id)
                                    .map(|c| c.name.clone())
                            })
                            .unwrap_or_else(|| "None".into()),
                    ),
                ];
                widgets::info_table(ui, &p, &left, &right);
            });
    }

    // ----- list -----

    fn list(&mut self, ctx: &egui::Context) {
        let p = self.palette;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.window).inner_margin(Margin {
                left: 10,
                right: 10,
                top: 6,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                let visible: Vec<DownloadView> = self.visible().into_iter().cloned().collect();
                if visible.is_empty() {
                    empty_state(ui, &p, self.downloads.is_empty());
                    return;
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        for d in &visible {
                            self.row(ui, d);
                        }
                        ui.add_space(6.0);
                    });
            });
    }

    fn row(&mut self, ui: &mut egui::Ui, d: &DownloadView) {
        let p = self.palette;
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 52.0), Sense::click());
        let selected = self.selected.as_deref() == Some(d.id.as_str());
        if selected {
            ui.painter().rect_filled(rect, 9.0, p.highlight);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 9.0, p.row_alt);
        }
        let ink = if selected { p.accent_text } else { p.text };
        let soft = if selected {
            p.accent_text.gamma_multiply(0.75)
        } else {
            p.secondary
        };

        // File-type glyph, monochrome; only a failure is colored.
        let tile =
            Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(32.0, 32.0));
        ui.painter().rect_filled(
            tile,
            8.0,
            if selected {
                p.accent_text.gamma_multiply(0.18)
            } else {
                p.field
            },
        );
        let (glyph, tint) = if d.status == Status::Failed && !selected {
            (Icon::Warning, p.red)
        } else if d.status == Status::Failed {
            (Icon::Warning, ink)
        } else {
            (
                icons::for_file(&d.file_name),
                if selected { ink } else { p.secondary },
            )
        };
        icons::paint(ui, tile.shrink(8.0), glyph, tint);

        let text_left = tile.right() + 12.0;
        let actions_w = 66.0;
        let text_w = rect.right() - actions_w - text_left;
        let name = widgets::truncated(ui, &d.file_name, FontId::proportional(13.0), ink, text_w);
        ui.painter()
            .galley(pos2(text_left, rect.top() + 8.0), name, ink);

        let bar = Rect::from_min_size(
            pos2(text_left, rect.top() + 27.0),
            vec2(text_w.max(10.0), 4.0),
        );
        let known = d.fraction().or(Some(0.0));
        let (bar_fill, track) = if selected {
            (p.accent_text, p.accent_text.gamma_multiply(0.25))
        } else {
            (p.highlight, p.track)
        };
        let draw = |ui: &mut egui::Ui, fraction: Option<f64>, color: Color32| {
            let mut pal = p;
            pal.track = track;
            widgets::progress_bar(ui, &pal, bar, fraction, color);
        };
        match d.status {
            Status::Completed => {}
            Status::Downloading if d.assembling => draw(ui, None, bar_fill),
            Status::Downloading => draw(ui, d.fraction(), bar_fill),
            Status::Failed => draw(ui, known, if selected { bar_fill } else { p.red }),
            _ => draw(ui, known, if selected { bar_fill } else { p.tertiary }),
        }
        let detail_y = if d.status == Status::Completed {
            rect.top() + 33.0
        } else {
            rect.top() + 42.0
        };
        let detail_color = if selected { soft } else { status_color(&p, d) };
        let detail = widgets::truncated(
            ui,
            &detail_text(d),
            FontId::proportional(11.0),
            detail_color,
            text_w,
        );
        ui.painter().galley(
            pos2(text_left, detail_y - detail.size().y / 2.0),
            detail,
            detail_color,
        );

        // Inline actions, like Safari's downloads list.
        let a1 =
            Rect::from_center_size(pos2(rect.right() - 46.0, rect.center().y), vec2(24.0, 24.0));
        let a2 =
            Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(24.0, 24.0));
        let (icon, action) = match d.status {
            Status::Downloading | Status::Queued => (Icon::Pause, RowAction::Pause),
            Status::Paused | Status::Failed => (Icon::Play, RowAction::Resume),
            Status::Completed => (Icon::Search, RowAction::Reveal),
        };
        if self.round_action(ui, a1, icon, &d.id, "a1", selected) {
            self.do_action(action, d);
        }
        if self.round_action(ui, a2, Icon::Trash, &d.id, "a2", selected) {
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
        on_highlight: bool,
    ) -> bool {
        let p = self.palette;
        let resp = ui.interact(rect, ui.id().with((id, salt)), Sense::click());
        let (fill, ink) = match (on_highlight, resp.hovered()) {
            (true, true) => (p.accent_text, p.highlight),
            (true, false) => (p.accent_text.gamma_multiply(0.2), p.accent_text),
            (false, true) => (p.control_hover, p.text),
            (false, false) => (p.field, p.secondary),
        };
        ui.painter()
            .circle_filled(rect.center(), rect.width() / 2.0, fill);
        icons::paint(ui, rect.shrink(7.0), icon, ink);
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
        // Something is always shown in detail, as in Finder or Disk Utility.
        let visible: Vec<String> = self.visible().iter().map(|d| d.id.clone()).collect();
        if self.selected.as_ref().is_none_or(|s| !visible.contains(s)) {
            self.selected = visible.first().cloned();
        }

        self.sidebar(ctx);
        self.toolbar(ctx);
        self.details(ctx);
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
                .size(11.5)
                .family(style::bold_family())
                .color(p.secondary),
        );
    });
    ui.add_space(1.0);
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
        Some(path) => open::that_detached(path.parent().unwrap_or(std::path::Path::new("."))),
        None => {
            let _ = std::fs::create_dir_all(&d.folder);
            open::that_detached(&d.folder)
        }
    };
    if let Err(e) = result {
        tracing::warn!(error = %e, "could not open the folder");
    }
}
