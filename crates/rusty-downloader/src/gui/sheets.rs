//! Modal sheets: add a download, a batch from the browser, confirm removal, settings.

use std::path::PathBuf;

use eframe::egui::{self, Align, Layout, RichText};
use rdm_core::hls::VariantChoice;
use rdm_core::util::format_bytes;
use rdm_core::DownloadRequest;
use rdm_manager::category::match_category;
use rdm_manager::{Category, DownloadKind, NewDownload, Settings, Theme};

use super::style::Palette;
use super::widgets::{form_row, primary_button, secondary_button, segmented};
use super::App;

pub enum Sheet {
    NewDownload(Box<NewForm>),
    Batch(BatchForm),
    ConfirmDelete { id: String, delete_file: bool },
    Settings(Box<SettingsForm>),
}

pub struct NewForm {
    url: String,
    name: String,
    folder: String,
    folder_edited: bool,
    category: Option<String>,
    hls: bool,
    start: bool,
    request: DownloadRequest,
    size: Option<u64>,
    page_url: Option<String>,
    from_browser: bool,
    error: Option<String>,
    focus_url: bool,
}

pub struct BatchForm {
    items: Vec<(bool, NewDownload)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Connection,
    Categories,
    Browser,
}

pub struct SettingsForm {
    tab: Tab,
    s: Settings,
    proxy: String,
    user_agent: String,
    ffmpeg: String,
    capture_exts: String,
    blocked: String,
    error: Option<String>,
}

impl Sheet {
    pub fn new_download(
        settings: &Settings,
        d: NewDownload,
        size: Option<u64>,
        from_browser: bool,
    ) -> Self {
        let hls = matches!(d.kind, DownloadKind::Hls { .. });
        let mut form = NewForm {
            url: d.request.url.clone(),
            name: d.file_name.clone().unwrap_or_default(),
            folder: String::new(),
            folder_edited: false,
            category: d.category.clone(),
            hls,
            start: settings.start_immediately,
            request: d.request,
            size,
            page_url: d.page_url,
            from_browser,
            error: None,
            focus_url: !from_browser,
        };
        form.repick_category(settings);
        Sheet::NewDownload(Box::new(form))
    }

    pub fn batch(list: Vec<NewDownload>) -> Self {
        Sheet::Batch(BatchForm {
            items: list.into_iter().map(|d| (true, d)).collect(),
        })
    }

    pub fn confirm_delete(id: String) -> Self {
        Sheet::ConfirmDelete {
            id,
            delete_file: false,
        }
    }

    pub fn settings(s: Settings) -> Self {
        Sheet::Settings(Box::new(SettingsForm {
            tab: Tab::General,
            proxy: s.proxy.clone().unwrap_or_default(),
            user_agent: s.user_agent.clone().unwrap_or_default(),
            ffmpeg: s
                .ffmpeg_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            capture_exts: s.capture_extensions.join(" "),
            blocked: s.blocked_hosts.join("\n"),
            s,
            error: None,
        }))
    }
}

impl NewForm {
    fn guessed_name(&self) -> Option<String> {
        Some(self.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .or_else(|| rdm_core::util::file_name_from_url(self.url.trim()))
    }

    /// Picks the category (and with it the folder) from the name and link, unless the user chose.
    fn repick_category(&mut self, settings: &Settings) {
        let name = self.guessed_name();
        let cat = match_category(
            &settings.categories,
            name.as_deref(),
            Some(self.url.trim()),
            self.page_url.as_deref(),
        );
        self.category = cat.map(|c| c.id.clone());
        if !self.folder_edited {
            self.folder = cat
                .map(|c| c.folder.clone())
                .unwrap_or_else(|| settings.download_dir.clone())
                .display()
                .to_string();
        }
    }
}

enum Action {
    None,
    Close,
}

fn sheet_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.content)
        .corner_radius(12)
        .inner_margin(egui::Margin::same(20))
        .stroke(egui::Stroke::new(1.0_f32, p.separator))
        .shadow(egui::epaint::Shadow {
            offset: [0, 12],
            blur: 36,
            spread: 0,
            color: p.shadow,
        })
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut sheet) = app.sheet.take() else {
        return;
    };
    let p = app.palette;
    let modal = egui::Modal::new(egui::Id::new("sheet"))
        .frame(sheet_frame(&p))
        .backdrop_color(egui::Color32::from_black_alpha(if p.dark {
            110
        } else {
            60
        }));
    let mut action = Action::None;
    let response = modal.show(ctx, |ui| {
        action = match &mut sheet {
            Sheet::NewDownload(form) => new_download(app, ui, &p, form),
            Sheet::Batch(form) => batch(app, ui, &p, form),
            Sheet::ConfirmDelete { id, delete_file } => {
                confirm_delete(app, ui, &p, id, delete_file)
            }
            Sheet::Settings(form) => settings(app, ui, &p, form),
        };
    });
    if response.should_close() && !matches!(sheet, Sheet::Settings(_)) {
        action = Action::Close;
    }
    if let Action::None = action {
        app.sheet = Some(sheet);
    }
}

fn title(ui: &mut egui::Ui, p: &Palette, text: &str, subtitle: Option<&str>) {
    ui.label(
        RichText::new(text)
            .size(15.0)
            .family(super::style::bold_family())
            .color(p.text),
    );
    if let Some(s) = subtitle {
        ui.label(RichText::new(s).size(11.5).color(p.secondary));
    }
    ui.add_space(10.0);
}

fn buttons(ui: &mut egui::Ui, p: &Palette, ok: &str, ok_enabled: bool) -> (bool, bool) {
    ui.add_space(12.0);
    let mut out = (false, false);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        out.0 = primary_button(ui, p, ok, ok_enabled).clicked() || (enter && ok_enabled);
        out.1 = secondary_button(ui, "Cancel").clicked()
            || ui.input(|i| i.key_pressed(egui::Key::Escape));
    });
    out
}

fn pick_folder(current: &str) -> Option<String> {
    rfd::FileDialog::new()
        .set_directory(current)
        .pick_folder()
        .map(|p| p.display().to_string())
}

fn new_download(app: &mut App, ui: &mut egui::Ui, p: &Palette, f: &mut NewForm) -> Action {
    ui.set_width(520.0);
    let subtitle = match (f.from_browser, f.size) {
        (true, Some(s)) => Some(format!("From your browser · {}", format_bytes(s))),
        (true, None) => Some("From your browser".to_string()),
        _ => None,
    };
    title(ui, p, "New Download", subtitle.as_deref());

    let settings = app.settings.clone();
    let mut changed = false;
    form_row(ui, p, "Address:", |ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut f.url)
                .hint_text(egui::RichText::new("https://").color(p.tertiary))
                .desired_width(330.0),
        );
        if f.focus_url {
            r.request_focus();
            f.focus_url = false;
        }
        if r.changed() {
            changed = true;
            let lower = f
                .url
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            f.hls = lower.ends_with(".m3u8");
        }
    });
    form_row(ui, p, "Save as:", |ui| {
        let hint = rdm_core::util::file_name_from_url(f.url.trim())
            .unwrap_or_else(|| "Name from the server".into());
        if ui
            .add(
                egui::TextEdit::singleline(&mut f.name)
                    .hint_text(egui::RichText::new(hint).color(p.tertiary))
                    .desired_width(330.0),
            )
            .changed()
        {
            changed = true;
        }
    });
    if changed {
        f.repick_category(&settings);
    }
    form_row(ui, p, "Category:", |ui| {
        let label = f
            .category
            .as_ref()
            .and_then(|id| settings.categories.iter().find(|c| &c.id == id))
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "None".into());
        egui::ComboBox::from_id_salt("cat")
            .selected_text(label)
            .width(200.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(f.category.is_none(), "None").clicked() {
                    f.category = None;
                    if !f.folder_edited {
                        f.folder = settings.download_dir.display().to_string();
                    }
                }
                for c in &settings.categories {
                    if ui
                        .selectable_label(f.category.as_deref() == Some(c.id.as_str()), &c.name)
                        .clicked()
                    {
                        f.category = Some(c.id.clone());
                        f.folder = c.folder.display().to_string();
                        f.folder_edited = false;
                    }
                }
            });
    });
    form_row(ui, p, "Where:", |ui| {
        if ui
            .add(egui::TextEdit::singleline(&mut f.folder).desired_width(250.0))
            .changed()
        {
            f.folder_edited = true;
        }
        if secondary_button(ui, "Choose…").clicked() {
            if let Some(dir) = pick_folder(&f.folder) {
                f.folder = dir;
                f.folder_edited = true;
            }
        }
    });
    form_row(ui, p, "", |ui| {
        ui.checkbox(&mut f.hls, "HLS stream (.m3u8)");
        ui.checkbox(&mut f.start, "Start now");
    });
    if let Some(e) = &f.error {
        ui.label(RichText::new(e).color(p.red).size(11.5));
    }

    let (ok, cancel) = buttons(
        ui,
        p,
        if f.start { "Download" } else { "Add" },
        !f.url.trim().is_empty(),
    );
    if cancel {
        return Action::Close;
    }
    if ok {
        let mut request = f.request.clone();
        request.url = f.url.trim().to_string();
        let new = NewDownload {
            request,
            kind: if f.hls {
                DownloadKind::Hls {
                    variant: VariantChoice::Best,
                }
            } else {
                DownloadKind::Http
            },
            file_name: Some(f.name.trim().to_string()).filter(|n| !n.is_empty()),
            folder: Some(PathBuf::from(f.folder.trim())).filter(|p| !p.as_os_str().is_empty()),
            category: f.category.clone(),
            start: Some(f.start),
            page_url: f.page_url.clone(),
        };
        match app.manager.add(new) {
            Ok(id) => {
                app.selected = Some(id);
                return Action::Close;
            }
            Err(e) => f.error = Some(e.to_string()),
        }
    }
    Action::None
}

fn batch(app: &mut App, ui: &mut egui::Ui, p: &Palette, f: &mut BatchForm) -> Action {
    ui.set_width(560.0);
    let n = f.items.iter().filter(|(on, _)| *on).count();
    title(
        ui,
        p,
        "Download Links",
        Some(&format!(
            "{} links from your browser · {n} selected",
            f.items.len()
        )),
    );
    ui.horizontal(|ui| {
        if ui.small_button("Select All").clicked() {
            f.items.iter_mut().for_each(|i| i.0 = true);
        }
        if ui.small_button("Select None").clicked() {
            f.items.iter_mut().for_each(|i| i.0 = false);
        }
    });
    egui::ScrollArea::vertical()
        .max_height(300.0)
        .show(ui, |ui| {
            for (on, d) in &mut f.items {
                let name = d
                    .file_name
                    .clone()
                    .or_else(|| rdm_core::util::file_name_from_url(&d.request.url))
                    .unwrap_or_else(|| d.request.url.clone());
                ui.checkbox(on, name).on_hover_text(&d.request.url);
            }
        });
    let (ok, cancel) = buttons(ui, p, "Download", n > 0);
    if cancel {
        return Action::Close;
    }
    if ok {
        for (_, d) in f.items.iter().filter(|(on, _)| *on) {
            let _ = app.manager.add(d.clone());
        }
        return Action::Close;
    }
    Action::None
}

fn confirm_delete(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &Palette,
    id: &str,
    delete_file: &mut bool,
) -> Action {
    ui.set_width(380.0);
    let Some(d) = app.downloads.iter().find(|d| d.id == id).cloned() else {
        return Action::Close;
    };
    title(
        ui,
        p,
        &format!("Remove “{}”?", d.file_name),
        Some("It is removed from the list. Unfinished data is deleted."),
    );
    if d.path.is_some() {
        ui.checkbox(delete_file, "Also move the downloaded file to the trash");
    }
    let (ok, cancel) = buttons(ui, p, "Remove", true);
    if cancel {
        return Action::Close;
    }
    if ok {
        let manager = app.manager.clone();
        let id = id.to_string();
        let delete = *delete_file;
        app.runtime.spawn(async move {
            let _ = manager.remove(&id, delete).await;
        });
        app.selected = None;
        return Action::Close;
    }
    Action::None
}

fn settings(app: &mut App, ui: &mut egui::Ui, p: &Palette, f: &mut SettingsForm) -> Action {
    ui.set_width(600.0);
    ui.vertical_centered(|ui| {
        segmented(
            ui,
            p,
            &mut f.tab,
            &[
                (Tab::General, "General"),
                (Tab::Connection, "Connection"),
                (Tab::Categories, "Categories"),
                (Tab::Browser, "Browser & Video"),
            ],
        );
    });
    ui.add_space(14.0);
    egui::ScrollArea::vertical()
        .max_height(380.0)
        .show(ui, |ui| {
            ui.set_min_height(300.0);
            match f.tab {
                Tab::General => general_tab(ui, p, f),
                Tab::Connection => connection_tab(ui, p, f),
                Tab::Categories => categories_tab(ui, p, f),
                Tab::Browser => browser_tab(ui, p, f),
            }
        });
    if let Some(e) = &f.error {
        ui.label(RichText::new(e).color(p.red).size(11.5));
    }
    let (ok, cancel) = buttons(ui, p, "Save", true);
    if cancel {
        return Action::Close;
    }
    if ok {
        let mut s = f.s.clone();
        s.proxy = Some(f.proxy.trim().to_string()).filter(|v| !v.is_empty());
        s.user_agent = Some(f.user_agent.trim().to_string()).filter(|v| !v.is_empty());
        s.ffmpeg_path = Some(PathBuf::from(f.ffmpeg.trim())).filter(|v| !v.as_os_str().is_empty());
        s.capture_extensions = f
            .capture_exts
            .split([',', ' ', '\n', ';'])
            .map(|e| e.trim().trim_start_matches('.').to_uppercase())
            .filter(|e| !e.is_empty())
            .collect();
        s.blocked_hosts = f
            .blocked
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        match app.manager.update_settings(s) {
            Ok(()) => return Action::Close,
            Err(e) => f.error = Some(e.to_string()),
        }
    }
    Action::None
}

fn general_tab(ui: &mut egui::Ui, p: &Palette, f: &mut SettingsForm) {
    form_row(ui, p, "Download folder:", |ui| {
        let mut dir = f.s.download_dir.display().to_string();
        if ui
            .add(egui::TextEdit::singleline(&mut dir).desired_width(260.0))
            .changed()
        {
            f.s.download_dir = PathBuf::from(dir.clone());
        }
        if secondary_button(ui, "Choose…").clicked() {
            if let Some(d) = pick_folder(&dir) {
                f.s.download_dir = PathBuf::from(d);
            }
        }
    });
    form_row(ui, p, "New downloads:", |ui| {
        ui.checkbox(&mut f.s.start_immediately, "Start immediately");
    });
    form_row(ui, p, "Appearance:", |ui| {
        segmented(
            ui,
            p,
            &mut f.s.theme,
            &[
                (Theme::System, "Auto"),
                (Theme::Light, "Light"),
                (Theme::Dark, "Dark"),
            ],
        );
    });
}

fn connection_tab(ui: &mut egui::Ui, p: &Palette, f: &mut SettingsForm) {
    form_row(ui, p, "Simultaneous downloads:", |ui| {
        ui.add(egui::DragValue::new(&mut f.s.max_concurrent).range(1..=32));
    });
    form_row(ui, p, "Connections per download:", |ui| {
        ui.add(egui::Slider::new(&mut f.s.max_segments, 1..=32));
    });
    form_row(ui, p, "Retries:", |ui| {
        ui.add(egui::DragValue::new(&mut f.s.max_retries).range(0..=100));
    });
    form_row(ui, p, "Speed limit:", |ui| {
        ui.add(
            egui::DragValue::new(&mut f.s.speed_limit_kib)
                .range(0..=10_000_000)
                .suffix(" KiB/s"),
        );
        ui.label(RichText::new("0 = unlimited").size(11.0).color(p.secondary));
    });
    form_row(ui, p, "Proxy:", |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut f.proxy)
                .hint_text(
                    egui::RichText::new("http://host:port or socks5://host:port").color(p.tertiary),
                )
                .desired_width(300.0),
        );
    });
    form_row(ui, p, "User agent:", |ui| {
        ui.add(
            egui::TextEdit::singleline(&mut f.user_agent)
                .hint_text(egui::RichText::new("Default").color(p.tertiary))
                .desired_width(300.0),
        );
    });
    form_row(ui, p, "", |ui| {
        ui.checkbox(
            &mut f.s.insecure_tls,
            "Accept invalid certificates (not recommended)",
        );
    });
}

fn categories_tab(ui: &mut egui::Ui, p: &Palette, f: &mut SettingsForm) {
    let mut remove = None;
    for (i, c) in f.s.categories.iter_mut().enumerate() {
        egui::Frame::new()
            .fill(p.row_alt)
            .corner_radius(8)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(160.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                let mut exts = c.extensions.join(" ");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Types").size(11.5).color(p.secondary));
                    if ui
                        .add(egui::TextEdit::singleline(&mut exts).desired_width(440.0))
                        .changed()
                    {
                        c.extensions = Category::parse_extensions(&exts);
                    }
                });
                let mut folder = c.folder.display().to_string();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Folder").size(11.5).color(p.secondary));
                    if ui
                        .add(egui::TextEdit::singleline(&mut folder).desired_width(360.0))
                        .changed()
                    {
                        c.folder = PathBuf::from(&folder);
                    }
                    if ui.small_button("Choose…").clicked() {
                        if let Some(d) = pick_folder(&folder) {
                            c.folder = PathBuf::from(d);
                        }
                    }
                });
                let mut patterns = c.url_patterns.join(" ");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Sites").size(11.5).color(p.secondary));
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut patterns)
                                .hint_text(
                                    egui::RichText::new("e.g. *.github.com/*").color(p.tertiary),
                                )
                                .desired_width(440.0),
                        )
                        .changed()
                    {
                        c.url_patterns = patterns.split_whitespace().map(str::to_string).collect();
                    }
                });
            });
        ui.add_space(6.0);
    }
    if let Some(i) = remove {
        f.s.categories.remove(i);
    }
    ui.horizontal(|ui| {
        if ui.button("Add Category").clicked() {
            f.s.categories.push(Category {
                id: format!("c{}", rdm_manager::record::now_secs()),
                name: "New Category".into(),
                extensions: Vec::new(),
                url_patterns: Vec::new(),
                file_name_patterns: Vec::new(),
                match_all: false,
                folder: f.s.download_dir.join("Other"),
                color: Some(0x5856D6),
            });
        }
        if ui.button("Restore Defaults").clicked() {
            f.s.categories = Category::defaults(&f.s.download_dir);
        }
    });
}

fn browser_tab(ui: &mut egui::Ui, p: &Palette, f: &mut SettingsForm) {
    form_row(ui, p, "Browser integration:", |ui| {
        ui.checkbox(
            &mut f.s.browser_integration,
            "Take over downloads from the browser",
        );
    });
    form_row(ui, p, "Port:", |ui| {
        ui.add(egui::DragValue::new(&mut f.s.integration_port).range(1024..=65535));
        ui.label(
            RichText::new("restart to apply; the XDM extension uses 8597")
                .size(11.0)
                .color(p.secondary),
        );
    });
    form_row(ui, p, "File types to capture:", |ui| {
        ui.add(
            egui::TextEdit::multiline(&mut f.capture_exts)
                .desired_rows(3)
                .desired_width(320.0),
        );
    });
    form_row(ui, p, "Ignored sites:", |ui| {
        ui.add(
            egui::TextEdit::multiline(&mut f.blocked)
                .desired_rows(2)
                .desired_width(320.0),
        );
    });
    ui.add_space(8.0);
    form_row(ui, p, "ffmpeg:", |ui| {
        let found = rdm_core::hls::find_ffmpeg_on_path().map(|p| p.display().to_string());
        ui.add(
            egui::TextEdit::singleline(&mut f.ffmpeg)
                .hint_text(
                    egui::RichText::new(found.unwrap_or_else(|| "Not found on PATH".into()))
                        .color(p.tertiary),
                )
                .desired_width(300.0),
        );
    });
    form_row(ui, p, "", |ui| {
        ui.checkbox(
            &mut f.s.remux_to_mp4,
            "Convert HLS streams to MP4 (needs ffmpeg)",
        );
    });
}
