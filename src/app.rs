use crate::hac::HacClient;
use crate::models::{
    calc_gpa, calc_grade, fmt_num, norm, Category, Course, CourseTier, District, HomeworkItem,
    WhatIfItem,
};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Layout, Margin, Pos2, Rect, ResizeDirection, RichText, ScrollArea, Stroke,
    StrokeKind, Vec2, ViewportCommand,
};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

const DISTRICTS_JSON: &str = include_str!("../district.json");

const BG_DARK: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
const BG_TITLE: Color32 = Color32::from_rgb(0x2d, 0x2d, 0x2d);
const BG_NAV: Color32 = Color32::from_rgb(0x25, 0x25, 0x26);
const BG_CARD: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x2b);
const BG_CARD_HOVER: Color32 = Color32::from_rgb(0x34, 0x34, 0x34);
const BG_SECONDARY: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
const BORDER_COLOR: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);
const WINDOW_BORDER: Color32 = Color32::from_rgb(0x3c, 0x3c, 0x3c);
const DIVIDER_COLOR: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
const ACCENT_BLUE: Color32 = Color32::from_rgb(0x00, 0x7a, 0xcc);
const TEXT_MUTED: Color32 = Color32::from_rgb(0xaa, 0xaa, 0xaa);
const TEXT_LABEL: Color32 = Color32::from_rgb(0xcc, 0xcc, 0xcc);

const GRADE_A: Color32 = Color32::from_rgb(0x5f, 0xd9, 0x7a);
const GRADE_B: Color32 = Color32::from_rgb(0x6c, 0xb8, 0xff);
const GRADE_C: Color32 = Color32::from_rgb(0xf0, 0xc0, 0x5a);
const GRADE_D: Color32 = Color32::from_rgb(0xf0, 0x8a, 0x5a);
const GRADE_F: Color32 = Color32::from_rgb(0xe5, 0x64, 0x6a);
const GRADE_NONE: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);

const WINDOW_RADIUS: u8 = 12;

pub enum SystemEvent {
    ToggleVisible,
    Quit,
}

enum FetchResult {
    Success(Vec<Course>),
    Error { message: String, auto_login: bool },
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Screen {
    Login,
    Main,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Overview,
    Grades,
    Gpa,
    Planner,
    Settings,
}

struct DetailState {
    course_index: usize,
    editing: bool,
    open_categories: HashSet<String>,
    last_key: String,
    next_id: u64,
    items: Vec<WhatIfItem>,
    earned_inputs: HashMap<u64, String>,
    possible_inputs: HashMap<u64, String>,
}

impl DetailState {
    fn new(course_index: usize, course: &Course) -> Self {
        let mut next_id = 1;
        let mut items = Vec::with_capacity(course.assignments.len());
        let mut earned_inputs = HashMap::new();
        let mut possible_inputs = HashMap::new();

        for a in &course.assignments {
            let item = WhatIfItem::from_assignment(next_id, a);
            earned_inputs.insert(next_id, item.earned.map(fmt_num).unwrap_or_default());
            possible_inputs.insert(next_id, item.possible.map(fmt_num).unwrap_or_default());
            items.push(item);
            next_id += 1;
        }

        Self {
            course_index,
            editing: false,
            open_categories: HashSet::new(),
            last_key: String::new(),
            next_id,
            items,
            earned_inputs,
            possible_inputs,
        }
    }

    fn is_dirty(&self) -> bool {
        self.items.iter().any(WhatIfItem::is_changed)
    }
}

pub struct GradeMenuApp {
    rt: tokio::runtime::Handle,
    hac: Arc<HacClient>,
    sys_rx: Receiver<SystemEvent>,
    hwnd: Option<isize>,
    fetch_tx: Sender<FetchResult>,
    fetch_rx: Receiver<FetchResult>,
    window_visible: bool,
    startup_hidden_done: bool,

    districts: Vec<District>,
    selected_district: Option<usize>,
    use_custom_url: bool,
    dropdown_open: bool,
    district_search: String,
    custom_url: String,
    username: String,
    password: String,

    screen: Screen,
    active_tab: Tab,
    loading: bool,
    connection_status: String,
    courses_status: String,
    courses: Vec<Course>,
    detail: Option<DetailState>,

    course_tiers: HashMap<String, CourseTier>,
    homework: Vec<HomeworkItem>,
    next_hw_id: u64,
    new_hw_title: String,
    new_hw_course: String,
    new_hw_due: String,
}

impl GradeMenuApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: tokio::runtime::Handle,
        sys_rx: Receiver<SystemEvent>,
        hwnd: Option<isize>,
    ) -> Self {
        configure_fonts(&cc.egui_ctx);
        configure_theme(&cc.egui_ctx);

        let mut districts: Vec<District> =
            serde_json::from_str(DISTRICTS_JSON).unwrap_or_default();
        districts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

        let mut selected_district = None;
        let mut use_custom_url = false;
        let mut custom_url = String::new();
        let mut username = String::new();
        let mut course_tiers = HashMap::new();
        let mut homework: Vec<HomeworkItem> = Vec::new();

        if let Some(storage) = cc.storage {
            if let Some(saved_name) = storage.get_string("district_name") {
                if saved_name == "__custom__" {
                    use_custom_url = true;
                } else if let Some(idx) = districts.iter().position(|d| d.name == saved_name) {
                    selected_district = Some(idx);
                }
            }
            if let Some(url) = storage.get_string("custom_url") {
                custom_url = url;
            }
            if let Some(user) = storage.get_string("username") {
                username = user;
            }
            if let Some(raw_tiers) = storage.get_string("course_tiers") {
                if let Ok(parsed) = serde_json::from_str(&raw_tiers) {
                    course_tiers = parsed;
                }
            }
            if let Some(raw_hw) = storage.get_string("homework") {
                if let Ok(parsed) = serde_json::from_str(&raw_hw) {
                    homework = parsed;
                }
            }
        }

        let next_hw_id = homework.iter().map(|h| h.id).max().unwrap_or(0) + 1;
        let (fetch_tx, fetch_rx) = mpsc::channel();

        let mut app = Self {
            rt,
            hac: Arc::new(HacClient::new()),
            sys_rx,
            hwnd,
            fetch_tx,
            fetch_rx,
            window_visible: false,
            startup_hidden_done: false,
            districts,
            selected_district,
            use_custom_url,
            dropdown_open: false,
            district_search: String::new(),
            custom_url,
            username,
            password: String::new(),
            screen: Screen::Login,
            active_tab: Tab::Grades,
            loading: false,
            connection_status: String::new(),
            courses_status: String::new(),
            courses: Vec::new(),
            detail: None,
            course_tiers,
            homework,
            next_hw_id,
            new_hw_title: String::new(),
            new_hw_course: String::new(),
            new_hw_due: String::new(),
        };

        if !app.active_district_url().is_empty() {
            app.start_fetch(&cc.egui_ctx, true);
        }

        app
    }

    fn active_district_name(&self) -> String {
        if self.use_custom_url {
            if self.custom_url.trim().is_empty() {
                "Custom URL".to_string()
            } else {
                self.custom_url.trim().to_string()
            }
        } else if let Some(idx) = self.selected_district {
            self.districts[idx].name.clone()
        } else {
            "Not selected".to_string()
        }
    }

    fn active_district_url(&self) -> String {
        let raw = if self.use_custom_url {
            self.custom_url.trim()
        } else if let Some(idx) = self.selected_district {
            self.districts[idx].url.trim()
        } else {
            ""
        };
        raw.trim_end_matches('/').to_string()
    }

    fn start_fetch(&mut self, ctx: &egui::Context, auto_login: bool) {
        let url = self.active_district_url();
        if url.is_empty() {
            self.connection_status = "Failed: Please select your district".to_string();
            return;
        }
        if self.loading {
            return;
        }

        self.loading = true;
        if auto_login {
            self.connection_status = "Checking saved session...".to_string();
        } else if self.screen == Screen::Login {
            self.connection_status = "Connecting...".to_string();
        } else {
            self.courses_status = "Refreshing...".to_string();
        }

        let hac = Arc::clone(&self.hac);
        let tx = self.fetch_tx.clone();
        let ctx = ctx.clone();
        let user = self.username.clone();
        let pass = self.password.clone();

        self.rt.spawn(async move {
            let res = hac.fetch_grades(&url, &user, &pass).await;
            let msg = match res {
                Ok(courses) => FetchResult::Success(courses),
                Err(err) => FetchResult::Error {
                    message: err.to_string(),
                    auto_login,
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn handle_background_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.sys_rx.try_recv() {
            match ev {
                SystemEvent::ToggleVisible => {
                    self.window_visible = !self.window_visible;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(self.window_visible));
                    if self.window_visible {
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                }
                SystemEvent::Quit => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }

        while let Ok(res) = self.fetch_rx.try_recv() {
            self.loading = false;
            match res {
                FetchResult::Success(courses) => {
                    self.courses_status = if courses.is_empty() {
                        "No classes were found on the HAC assignments page.".to_string()
                    } else {
                        format!("Loaded {} classes.", courses.len())
                    };
                    self.courses = courses;
                    self.detail = None;
                    self.connection_status.clear();
                    if self.screen == Screen::Login {
                        self.screen = Screen::Main;
                        self.active_tab = Tab::Grades;
                    }
                }
                FetchResult::Error {
                    message,
                    auto_login,
                } => {
                    if auto_login {
                        self.connection_status.clear();
                    } else if self.screen == Screen::Login {
                        self.connection_status = format!("Failed: {message}");
                    } else {
                        self.courses_status = format!("Refresh failed: {message}");
                    }
                }
            }
        }
    }

    fn draw_title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, in_resize_zone: bool) {
        let top_radius = CornerRadius {
            nw: WINDOW_RADIUS,
            ne: WINDOW_RADIUS,
            sw: 0,
            se: 0,
        };
        Frame::NONE
            .fill(BG_TITLE)
            .corner_radius(top_radius)
            .inner_margin(Margin::symmetric(16, 0))
            .show(ui, |ui| {
                ui.set_height(38.0);
                ui.set_width(ui.available_width());
                let rect = ui.max_rect();
                let drag_resp = ui.interact(
                    rect,
                    ui.id().with("title_drag"),
                    egui::Sense::click_and_drag(),
                );
                if drag_resp.drag_started() && !in_resize_zone {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(bold_text("Grade Menu", 13.5, Color32::WHITE));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hide_btn = ui.add(
                            egui::Button::new(RichText::new("—").size(13.0).color(TEXT_MUTED))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(6)),
                        );
                        if hide_btn.on_hover_text("Hide to tray (Ctrl+Alt+1)").clicked() {
                            self.window_visible = false;
                            hide_window(self.hwnd, ctx);
                        }
                    });
                });
            });
    }

    fn draw_bottom_nav(&mut self, ui: &mut egui::Ui) {
        let bottom_radius = CornerRadius {
            nw: 0,
            ne: 0,
            sw: WINDOW_RADIUS,
            se: WINDOW_RADIUS,
        };

        let divider_rect =
            Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 1.0));
        ui.painter().rect_filled(divider_rect, 0.0, DIVIDER_COLOR);

        Frame::NONE
            .fill(BG_NAV)
            .corner_radius(bottom_radius)
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_height(46.0);
                ui.set_width(ui.available_width());
                let tabs = [
                    (Tab::Overview, "Home"),
                    (Tab::Grades, "Grades"),
                    (Tab::Gpa, "GPA"),
                    (Tab::Planner, "Planner"),
                    (Tab::Settings, "Settings"),
                ];
                let col_w = ui.available_width() / tabs.len() as f32;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (tab, label) in tabs {
                        let active = self.active_tab == tab;
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(col_w, 46.0), egui::Sense::click());
                        let pill_rect = rect.shrink2(Vec2::new(3.0, 1.0));

                        if active {
                            ui.painter().rect_filled(
                                pill_rect,
                                CornerRadius::same(10),
                                Color32::from_rgb(0x28, 0x35, 0x44),
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                pill_rect,
                                CornerRadius::same(10),
                                Color32::from_rgb(0x2e, 0x2e, 0x30),
                            );
                        }
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }

                        let fg = if active { ACCENT_BLUE } else { TEXT_MUTED };
                        let icon_center = Pos2::new(rect.center().x, rect.top() + 15.0);
                        draw_nav_icon(ui.painter(), tab, icon_center, fg);

                        let label_pos = Pos2::new(rect.center().x, rect.bottom() - 10.0);
                        let font = if active {
                            bold_font(10.5)
                        } else {
                            FontId::proportional(10.5)
                        };
                        ui.painter()
                            .text(label_pos, Align2::CENTER_CENTER, label, font, fg);

                        if resp.clicked() {
                            if tab != Tab::Grades {
                                self.detail = None;
                            }
                            self.active_tab = tab;
                        }
                    }
                });
            });
    }

    fn draw_login_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(bold_text("Home Access Center", 22.0, Color32::WHITE));
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Enter your district portal information")
                        .size(13.5)
                        .color(TEXT_MUTED),
                );
                ui.add_space(20.0);

                ui.label(RichText::new("District").size(12.5).color(TEXT_LABEL));
                ui.add_space(6.0);

                let district_label = if self.use_custom_url {
                    "Other (enter URL)".to_string()
                } else if let Some(idx) = self.selected_district {
                    self.districts[idx].name.clone()
                } else {
                    "Select your district".to_string()
                };

                let btn_resp = ui.add_sized(
                    [ui.available_width(), 40.0],
                    egui::Button::new(bold_text(&district_label, 14.0, Color32::WHITE))
                        .fill(ACCENT_BLUE)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8)),
                );
                draw_triangle(
                    ui.painter(),
                    Pos2::new(btn_resp.rect.right() - 18.0, btn_resp.rect.center().y),
                    4.5,
                    !self.dropdown_open,
                    Color32::WHITE,
                );
                if btn_resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if btn_resp.clicked() {
                    self.dropdown_open = !self.dropdown_open;
                    if self.dropdown_open {
                        self.district_search.clear();
                    }
                }

                if self.dropdown_open {
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER_COLOR))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            styled_text_input(
                                ui,
                                &mut self.district_search,
                                "Search districts...",
                                false,
                            );
                            ui.add_space(6.0);
                            let q = self.district_search.trim().to_lowercase();
                            ScrollArea::vertical().max_height(155.0).show(ui, |ui| {
                                for (idx, d) in self.districts.iter().enumerate() {
                                    if !q.is_empty() && !d.name.to_lowercase().contains(&q) {
                                        continue;
                                    }
                                    let resp = ui.add_sized(
                                        [ui.available_width(), 30.0],
                                        egui::Button::new(
                                            RichText::new(&d.name)
                                                .size(13.5)
                                                .color(Color32::WHITE),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(CornerRadius::same(6)),
                                    );
                                    if resp.clicked() {
                                        self.selected_district = Some(idx);
                                        self.use_custom_url = false;
                                        self.dropdown_open = false;
                                    }
                                }
                                ui.separator();
                                let other_resp = ui.add_sized(
                                    [ui.available_width(), 30.0],
                                    egui::Button::new(
                                        RichText::new("Other (enter URL)")
                                            .size(13.5)
                                            .color(GRADE_B),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(6)),
                                );
                                if other_resp.clicked() {
                                    self.selected_district = None;
                                    self.use_custom_url = true;
                                    self.dropdown_open = false;
                                }
                            });
                        });
                }

                if self.use_custom_url {
                    ui.add_space(14.0);
                    ui.label(RichText::new("District HAC URL").size(12.5).color(TEXT_LABEL));
                    ui.add_space(6.0);
                    styled_text_input(ui, &mut self.custom_url, "https://hac.example.org", false);
                }

                ui.add_space(14.0);
                let user_resp = styled_text_input(ui, &mut self.username, "Username", false);

                ui.add_space(12.0);
                let pass_resp = styled_text_input(ui, &mut self.password, "Password", true);

                let enter_pressed = (user_resp.lost_focus() || pass_resp.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));

                ui.add_space(18.0);
                let connect_resp = ui
                    .add_enabled_ui(!self.loading, |ui| {
                        ui.add_sized(
                            [ui.available_width(), 40.0],
                            egui::Button::new(bold_text(
                                if self.loading {
                                    "Connecting..."
                                } else {
                                    "Connect"
                                },
                                14.0,
                                Color32::WHITE,
                            ))
                            .fill(ACCENT_BLUE)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8)),
                        )
                    })
                    .inner;
                if connect_resp.hovered() && !self.loading {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }

                if (connect_resp.clicked() || enter_pressed) && !self.loading {
                    self.start_fetch(ctx, false);
                }

                if !self.connection_status.is_empty() {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(&self.connection_status)
                            .size(13.0)
                            .color(TEXT_MUTED),
                    );
                }
            });
    }

    fn draw_overview_tab(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(bold_text("Overview", 21.0, Color32::WHITE));
                ui.label(
                    RichText::new(self.active_district_name())
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
                ui.add_space(12.0);

                let gpa = calc_gpa(&self.courses, &self.course_tiers);
                let avail_w = (ui.available_width() - 6.0).max(200.0);
                let box_w = (avail_w - 10.0) / 2.0;

                ui.horizontal(|ui| {
                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((box_w - 24.0).max(80.0));
                                ui.label(
                                    RichText::new("UNWEIGHTED GPA")
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(4.0);
                                let val = gpa
                                    .unweighted
                                    .map(|v| format!("{v:.3}"))
                                    .unwrap_or_else(|| "N/A".to_string());
                                ui.label(bold_text(&val, 22.0, GRADE_A));
                            });
                        });
                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((box_w - 24.0).max(80.0));
                                ui.label(
                                    RichText::new("WEIGHTED GPA")
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(4.0);
                                let val = gpa
                                    .weighted
                                    .map(|v| format!("{v:.3}"))
                                    .unwrap_or_else(|| "N/A".to_string());
                                ui.label(bold_text(&val, 22.0, GRADE_B));
                            });
                        });
                });

                ui.add_space(12.0);
                let pending_hw = self.homework.iter().filter(|h| !h.done).count();
                let shortcuts = [
                    (
                        Tab::Grades,
                        "Grades & What-If",
                        format!("View {} courses and test score changes", self.courses.len()),
                    ),
                    (
                        Tab::Gpa,
                        "Estimated GPA",
                        format!(
                            "Based on {} graded courses • customize weights",
                            gpa.counted
                        ),
                    ),
                    (
                        Tab::Planner,
                        "Homework Planner",
                        format!("{pending_hw} upcoming tasks"),
                    ),
                    (
                        Tab::Settings,
                        "Account & Settings",
                        "District, session cookies, and shortcut info".to_string(),
                    ),
                ];

                for (tab, title, subtitle) in shortcuts {
                    let resp = Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_width((ui.available_width() - 6.0).max(120.0));
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new("›").size(18.0).color(TEXT_MUTED));
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(bold_text(title, 14.0, Color32::WHITE));
                                        ui.label(
                                            RichText::new(&subtitle)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                });
                            });
                        })
                        .response;

                    let click = ui.interact(
                        resp.rect,
                        ui.id().with(("overview_link", title)),
                        egui::Sense::click(),
                    );
                    if click.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if click.clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(8.0);
                }
            });
    }

    fn draw_courses_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(bold_text("Grades", 21.0, Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = ui.add_enabled(
                    !self.loading,
                    egui::Button::new(bold_text("Refresh", 12.0, Color32::WHITE))
                        .fill(ACCENT_BLUE)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8)),
                );
                if refresh.clicked() {
                    self.start_fetch(ctx, false);
                }
            });
        });

        ui.add_space(6.0);
        if !self.courses_status.is_empty() {
            ui.label(
                RichText::new(&self.courses_status)
                    .size(12.5)
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
        }

        let mut clicked_idx = None;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let card_w = (ui.available_width() - 8.0).max(160.0);
                for (idx, course) in self.courses.iter().enumerate() {
                    let title = if !course.title.is_empty() {
                        &course.title
                    } else if !course.full_name.is_empty() {
                        &course.full_name
                    } else {
                        "Unnamed course"
                    };

                    let resp = Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new((card_w - 28.0).max(120.0), 40.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    draw_grade_badge(ui, course.average, false);
                                    ui.add_space(10.0);
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(bold_text(title, 14.0, Color32::WHITE))
                                                .truncate(),
                                        );
                                        if !course.code.is_empty() {
                                            ui.label(
                                                RichText::new(&course.code)
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                            );
                                        }
                                    });
                                },
                            );
                        })
                        .response;

                    let card_resp = ui.interact(
                        resp.rect,
                        ui.id().with(("course_card", idx)),
                        egui::Sense::click(),
                    );
                    if card_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if card_resp.clicked() {
                        clicked_idx = Some(idx);
                    }
                    ui.add_space(8.0);
                }
            });

        if let Some(idx) = clicked_idx {
            self.detail = Some(DetailState::new(idx, &self.courses[idx]));
        }
    }

    fn draw_detail_screen(&mut self, ui: &mut egui::Ui) {
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        let course = &self.courses[detail.course_index];

        let back = ui.add(
            egui::Button::new(bold_text("← Back", 12.5, Color32::WHITE))
                .fill(ACCENT_BLUE)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(8)),
        );
        if back.clicked() {
            self.detail = None;
            return;
        }

        ui.add_space(8.0);
        let heading = if !course.title.is_empty() {
            &course.title
        } else {
            &course.full_name
        };
        ui.label(bold_text(heading, 21.0, Color32::WHITE));
        if !course.code.is_empty() {
            ui.label(RichText::new(&course.code).size(13.0).color(TEXT_MUTED));
        }

        let baseline = calc_grade(
            &course.categories,
            &course
                .assignments
                .iter()
                .enumerate()
                .map(|(i, a)| WhatIfItem::from_assignment(i as u64, a))
                .collect::<Vec<_>>(),
        )
        .total;

        let result = calc_grade(&course.categories, &detail.items);
        let dirty = detail.is_dirty();

        ui.add_space(10.0);
        let total_w = (ui.available_width() - 6.0).max(180.0);
        ui.horizontal(|ui| {
            let box_width = if detail.editing || dirty {
                (total_w - 10.0) / 2.0
            } else {
                total_w
            };

            Frame::NONE
                .fill(BG_CARD)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width((box_width - 20.0).max(80.0));
                        ui.label(RichText::new("CURRENT").size(11.0).color(TEXT_MUTED));
                        ui.add_space(6.0);
                        draw_grade_badge(ui, course.average, true);
                        if detail.editing || dirty {
                            ui.add_space(6.0);
                            ui.label(RichText::new(" ").size(11.5));
                        }
                    });
                });

            if detail.editing || dirty {
                Frame::NONE
                    .fill(BG_CARD)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((box_width - 20.0).max(80.0));
                            ui.label(RichText::new("WHAT-IF").size(11.0).color(TEXT_MUTED));
                            ui.add_space(6.0);
                            draw_grade_badge(ui, result.total, true);
                            ui.add_space(6.0);
                            let (delta_text, delta_color) = match (result.total, baseline) {
                                (Some(r), Some(b)) if (r - b).abs() >= 0.05 => {
                                    let d = r - b;
                                    let sign = if d > 0.0 { "+" } else { "" };
                                    let col = if d > 0.0 { GRADE_A } else { GRADE_F };
                                    (format!("{sign}{d:.1}% vs current"), col)
                                }
                                _ => ("No change".to_string(), TEXT_MUTED),
                            };
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new(delta_text).size(11.5).color(delta_color));
                            });
                        });
                    });
            }
        });

        ui.add_space(8.0);
        let category_names: Vec<String> = if !course.categories.is_empty() {
            course.categories.iter().map(|c| c.name.clone()).collect()
        } else {
            let mut seen = HashSet::new();
            detail
                .items
                .iter()
                .filter(|i| !i.category.is_empty() && seen.insert(i.category.clone()))
                .map(|i| i.category.clone())
                .collect()
        };

        ui.horizontal_wrapped(|ui| {
            let edit_label = if detail.editing { "Done" } else { "Edit grades" };
            if ui
                .add(
                    egui::Button::new(bold_text(edit_label, 12.5, Color32::WHITE))
                        .fill(ACCENT_BLUE)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8)),
                )
                .clicked()
            {
                detail.editing = !detail.editing;
            }

            if detail.editing {
                if ui
                    .add(
                        egui::Button::new(bold_text("+ Add assignment", 12.5, Color32::WHITE))
                            .fill(BG_SECONDARY)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    let cat = category_names
                        .iter()
                        .find(|n| norm(n) == detail.last_key)
                        .or_else(|| category_names.first())
                        .cloned()
                        .unwrap_or_default();
                    let id = detail.next_id;
                    detail.next_id += 1;
                    detail.open_categories.insert(norm(&cat));
                    detail.last_key = norm(&cat);
                    detail.earned_inputs.insert(id, String::new());
                    detail.possible_inputs.insert(id, "100".to_string());
                    detail.items.insert(
                        0,
                        WhatIfItem {
                            id,
                            name: "New assignment".to_string(),
                            category: cat,
                            due_date: String::new(),
                            score_text: String::new(),
                            earned: None,
                            possible: Some(100.0),
                            original: None,
                            added: true,
                        },
                    );
                }

                if ui
                    .add(
                        egui::Button::new(bold_text("Reset", 12.5, Color32::WHITE))
                            .fill(BG_SECONDARY)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    detail.items.retain(|i| !i.added);
                    for item in &mut detail.items {
                        item.earned = item.original;
                        detail
                            .earned_inputs
                            .insert(item.id, item.earned.map(fmt_num).unwrap_or_default());
                    }
                }
            }
        });

        if detail.editing || dirty {
            ui.add_space(4.0);
            let mut note = "Estimate only. Your teacher may round, drop scores, or weight things differently.".to_string();
            if let (Some(b), Some(avg)) = (baseline, course.average) {
                if (b - avg).abs() > 0.15 {
                    note.push_str(&format!(
                        " My calculation of your current grade ({b:.1}%) differs from HAC's ({avg:.1}%), so treat the result as approximate."
                    ));
                }
            }
            ui.label(
                RichText::new(note)
                    .size(11.0)
                    .color(Color32::from_gray(0x88)),
            );
        }

        ui.add_space(8.0);
        ui.label(RichText::new("CATEGORIES").size(11.5).color(TEXT_MUTED));
        ui.add_space(4.0);

        let mut groups: Vec<(String, String, Option<&Category>)> = course
            .categories
            .iter()
            .map(|c| {
                let name = if c.name.is_empty() {
                    "Category".to_string()
                } else {
                    c.name.clone()
                };
                (norm(&c.name), name, Some(c))
            })
            .collect();
        let mut known: HashSet<String> = groups.iter().map(|g| g.0.clone()).collect();
        for item in &detail.items {
            let key = norm(&item.category);
            if known.insert(key.clone()) {
                let name = if item.category.is_empty() {
                    "Uncategorized".to_string()
                } else {
                    item.category.clone()
                };
                groups.push((key, name, None));
            }
        }

        if groups.is_empty() {
            ui.label(
                RichText::new("No categories or assignments found for this class.")
                    .size(13.0)
                    .color(TEXT_MUTED),
            );
            return;
        }

        let mut remove_id: Option<u64> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_w = (ui.available_width() - 12.0).max(200.0);

                for (key, name, cat_opt) in &groups {
                    let is_open = detail.open_categories.contains(key);

                    let computed = result.cat_results.get(key).copied().flatten();
                    let hac_pct = cat_opt.and_then(|c| c.percent);
                    let display_pct = if dirty || hac_pct.is_none() {
                        computed
                    } else {
                        hac_pct
                    };

                    let header_resp = ui
                        .allocate_ui_with_layout(
                            Vec2::new(row_w, 32.0),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                let pct_text = display_pct
                                    .map(|v| format!("{}%", fmt_num(v)))
                                    .unwrap_or_else(|| "N/A".to_string());
                                ui.add_sized(
                                    [58.0, 24.0],
                                    egui::Label::new(bold_text(
                                        &pct_text,
                                        13.0,
                                        percent_color(display_pct),
                                    )),
                                );

                                if let Some(pts) = result.by_cat.get(key) {
                                    if pts.possible > 0.0 {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} / {}",
                                                fmt_num(pts.earned),
                                                fmt_num(pts.possible)
                                            ))
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                        );
                                    }
                                }

                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let (tri_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(14.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    draw_triangle(
                                        ui.painter(),
                                        tri_rect.center(),
                                        4.0,
                                        is_open,
                                        TEXT_MUTED,
                                    );
                                    let wt_suffix = cat_opt
                                        .and_then(|c| c.weight)
                                        .map(|w| format!(" ({w}%)"))
                                        .unwrap_or_default();
                                    ui.add(
                                        egui::Label::new(bold_text(name, 13.0, Color32::WHITE))
                                            .truncate(),
                                    );
                                    if !wt_suffix.is_empty() {
                                        ui.label(
                                            RichText::new(wt_suffix)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                    }
                                });
                            },
                        )
                        .response;

                    let click_resp = ui.interact(
                        header_resp.rect,
                        ui.id().with(("cat_hdr", key)),
                        egui::Sense::click(),
                    );
                    if click_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if click_resp.clicked() {
                        if is_open {
                            detail.open_categories.remove(key);
                        } else {
                            detail.open_categories.insert(key.clone());
                            detail.last_key = key.clone();
                        }
                    }

                    if is_open {
                        ui.indent(key, |ui| {
                            let inner_w = (row_w - 18.0).max(160.0);
                            let mut any_in_group = false;
                            for item in &mut detail.items {
                                if norm(&item.category) != *key {
                                    continue;
                                }
                                any_in_group = true;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(inner_w, 30.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        if detail.editing {
                                            if item.added {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("×")
                                                                .size(16.0)
                                                                .color(GRADE_F),
                                                        )
                                                        .fill(Color32::TRANSPARENT)
                                                        .stroke(Stroke::NONE),
                                                    )
                                                    .clicked()
                                                {
                                                    remove_id = Some(item.id);
                                                }
                                                let p_buf = detail
                                                    .possible_inputs
                                                    .entry(item.id)
                                                    .or_default();
                                                let p_resp = ui.add(
                                                    egui::TextEdit::singleline(p_buf)
                                                        .desired_width(44.0)
                                                        .hint_text("Total"),
                                                );
                                                if p_resp.changed() {
                                                    item.possible =
                                                        p_buf.trim().parse::<f64>().ok();
                                                }
                                            } else {
                                                let p_str = item
                                                    .possible
                                                    .map(fmt_num)
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(
                                                    RichText::new(p_str)
                                                        .size(13.0)
                                                        .color(Color32::WHITE),
                                                );
                                            }

                                            ui.label(
                                                RichText::new("/").size(13.0).color(TEXT_MUTED),
                                            );

                                            let e_buf =
                                                detail.earned_inputs.entry(item.id).or_default();
                                            let mut edit = egui::TextEdit::singleline(e_buf)
                                                .desired_width(48.0)
                                                .hint_text("Score");
                                            if item.is_changed() {
                                                edit = edit.text_color(GRADE_C);
                                            }
                                            if ui.add(edit).changed() {
                                                item.earned = e_buf.trim().parse::<f64>().ok();
                                            }

                                            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                                ui.set_width(ui.available_width());
                                                if item.added {
                                                    ui.add(
                                                        egui::TextEdit::singleline(&mut item.name)
                                                            .desired_width(ui.available_width()),
                                                    );
                                                } else {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&item.name)
                                                                .size(13.0)
                                                                .color(Color32::WHITE),
                                                        )
                                                        .truncate(),
                                                    );
                                                    let meta = [&item.category, &item.due_date]
                                                        .into_iter()
                                                        .filter(|s| !s.is_empty())
                                                        .cloned()
                                                        .collect::<Vec<_>>()
                                                        .join(" | ");
                                                    if !meta.is_empty() {
                                                        ui.label(
                                                            RichText::new(meta)
                                                                .size(11.0)
                                                                .color(TEXT_MUTED),
                                                        );
                                                    }
                                                }
                                            });
                                        } else {
                                            let score_label = if item.is_changed() {
                                                let e = item
                                                    .earned
                                                    .map(fmt_num)
                                                    .unwrap_or_else(|| "N/A".to_string());
                                                let p = item
                                                    .possible
                                                    .map(fmt_num)
                                                    .unwrap_or_else(|| "—".to_string());
                                                format!("{e} / {p}")
                                            } else if !item.score_text.is_empty() {
                                                if item.score_text.contains('/') {
                                                    item.score_text.clone()
                                                } else if let Some(p) = item.possible {
                                                    format!("{} / {}", item.score_text, fmt_num(p))
                                                } else {
                                                    item.score_text.clone()
                                                }
                                            } else {
                                                let e = item
                                                    .earned
                                                    .map(fmt_num)
                                                    .unwrap_or_else(|| "N/A".to_string());
                                                match item.possible {
                                                    Some(p) => format!("{e} / {}", fmt_num(p)),
                                                    None => e,
                                                }
                                            };
                                            let pct = match (item.earned, item.possible) {
                                                (Some(e), Some(p)) if p > 0.0 => {
                                                    Some((e / p) * 100.0)
                                                }
                                                _ => None,
                                            };
                                            let mut rt =
                                                bold_text(&score_label, 13.0, percent_color(pct));
                                            if item.is_changed() {
                                                rt = rt.underline();
                                            }
                                            ui.label(rt);

                                            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&item.name)
                                                            .size(13.0)
                                                            .color(Color32::WHITE),
                                                    )
                                                    .truncate(),
                                                );
                                                let mut parts = Vec::new();
                                                if item.added {
                                                    parts.push("What-if");
                                                }
                                                if !item.category.is_empty() {
                                                    parts.push(&item.category);
                                                }
                                                if !item.due_date.is_empty() {
                                                    parts.push(&item.due_date);
                                                }
                                                if !parts.is_empty() {
                                                    ui.label(
                                                        RichText::new(parts.join(" | "))
                                                            .size(11.0)
                                                            .color(TEXT_MUTED),
                                                    );
                                                }
                                            });
                                        }
                                    },
                                );
                                ui.separator();
                            }
                            if !any_in_group {
                                ui.label(
                                    RichText::new("No assignments in this category.")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                        });
                    }
                    ui.separator();
                }
            });

        if let Some(id) = remove_id {
            detail.items.retain(|i| i.id != id);
            detail.earned_inputs.remove(&id);
            detail.possible_inputs.remove(&id);
        }
    }

    fn draw_gpa_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(bold_text("Estimated GPA", 21.0, Color32::WHITE));
        ui.label(
            RichText::new("Click a course level to adjust weighted GPA")
                .size(12.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(10.0);

        let gpa = calc_gpa(&self.courses, &self.course_tiers);
        let avail_w = (ui.available_width() - 6.0).max(180.0);
        let box_w = (avail_w - 10.0) / 2.0;

        ui.horizontal(|ui| {
            Frame::NONE
                .fill(BG_CARD)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width((box_w - 24.0).max(80.0));
                        ui.label(
                            RichText::new("UNWEIGHTED (4.0)")
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(4.0);
                        let val = gpa
                            .unweighted
                            .map(|v| format!("{v:.3}"))
                            .unwrap_or_else(|| "N/A".to_string());
                        ui.label(bold_text(&val, 22.0, GRADE_A));
                    });
                });
            Frame::NONE
                .fill(BG_CARD)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width((box_w - 24.0).max(80.0));
                        ui.label(RichText::new("WEIGHTED").size(11.0).color(TEXT_MUTED));
                        ui.add_space(4.0);
                        let val = gpa
                            .weighted
                            .map(|v| format!("{v:.3}"))
                            .unwrap_or_else(|| "N/A".to_string());
                        ui.label(bold_text(&val, 22.0, GRADE_B));
                    });
                });
        });

        ui.add_space(12.0);
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_w = (ui.available_width() - 8.0).max(160.0);
                for course in &self.courses {
                    let key = if !course.full_name.is_empty() {
                        course.full_name.clone()
                    } else {
                        course.title.clone()
                    };
                    let title = if !course.title.is_empty() {
                        &course.title
                    } else {
                        &course.full_name
                    };
                    let tier = self
                        .course_tiers
                        .get(&key)
                        .copied()
                        .unwrap_or_else(|| CourseTier::infer(title));

                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new((row_w - 24.0).max(120.0), 38.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    let btn = ui.add(
                                        egui::Button::new(
                                            RichText::new(tier.label())
                                                .size(11.5)
                                                .color(Color32::WHITE),
                                        )
                                        .fill(BG_SECONDARY)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(CornerRadius::same(8)),
                                    );
                                    if btn.clicked() {
                                        self.course_tiers.insert(key, tier.next());
                                    }
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(bold_text(title, 13.0, Color32::WHITE))
                                                .truncate(),
                                        );
                                        let avg = course
                                            .average
                                            .map(|a| format!("{a:.1}%"))
                                            .unwrap_or_else(|| "N/A".to_string());
                                        ui.label(RichText::new(avg).size(12.0).color(TEXT_MUTED));
                                    });
                                },
                            );
                        });
                    ui.add_space(6.0);
                }
            });
    }

    fn draw_planner_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(bold_text("Planner", 21.0, Color32::WHITE));
        ui.label(
            RichText::new("Track homework, tests, and reminders")
                .size(12.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(10.0);

        Frame::NONE
            .fill(BG_CARD)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                styled_text_input(
                    ui,
                    &mut self.new_hw_title,
                    "Assignment or test title...",
                    false,
                );
                ui.add_space(6.0);
                let half = ((ui.available_width() - 8.0) / 2.0).max(80.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui(Vec2::new(half, 36.0), |ui| {
                        styled_text_input(ui, &mut self.new_hw_course, "Course", false);
                    });
                    ui.allocate_ui(Vec2::new(half, 36.0), |ui| {
                        styled_text_input(ui, &mut self.new_hw_due, "Due (e.g. Fri)", false);
                    });
                });
                ui.add_space(8.0);
                let add_clicked = ui
                    .add_sized(
                        [ui.available_width(), 36.0],
                        egui::Button::new(bold_text("+ Add Homework", 13.0, Color32::WHITE))
                            .fill(ACCENT_BLUE)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked();
                if add_clicked && !self.new_hw_title.trim().is_empty() {
                    let id = self.next_hw_id;
                    self.next_hw_id += 1;
                    self.homework.insert(
                        0,
                        HomeworkItem {
                            id,
                            title: self.new_hw_title.trim().to_string(),
                            course: self.new_hw_course.trim().to_string(),
                            due_date: self.new_hw_due.trim().to_string(),
                            done: false,
                        },
                    );
                    self.new_hw_title.clear();
                    self.new_hw_course.clear();
                    self.new_hw_due.clear();
                }
            });

        ui.add_space(10.0);
        let mut remove_id: Option<u64> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_w = (ui.available_width() - 8.0).max(160.0);
                if self.homework.is_empty() {
                    ui.label(
                        RichText::new("No homework added yet.")
                            .size(13.0)
                            .color(TEXT_MUTED),
                    );
                }
                for item in &mut self.homework {
                    Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width((row_w - 24.0).max(120.0));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("×").size(16.0).color(GRADE_F),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    remove_id = Some(item.id);
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.checkbox(&mut item.done, "");
                                    ui.vertical(|ui| {
                                        let mut rt = RichText::new(&item.title).size(13.5).color(
                                            if item.done {
                                                TEXT_MUTED
                                            } else {
                                                Color32::WHITE
                                            },
                                        );
                                        if item.done {
                                            rt = rt.strikethrough();
                                        }
                                        ui.label(rt);
                                        let meta = [item.course.as_str(), item.due_date.as_str()]
                                            .into_iter()
                                            .filter(|s| !s.is_empty())
                                            .collect::<Vec<_>>()
                                            .join(" • ");
                                        if !meta.is_empty() {
                                            ui.label(
                                                RichText::new(meta).size(11.5).color(TEXT_MUTED),
                                            );
                                        }
                                    });
                                });
                            });
                        });
                    ui.add_space(6.0);
                }
            });

        if let Some(id) = remove_id {
            self.homework.retain(|h| h.id != id);
        }
    }

    fn draw_settings_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(bold_text("Settings", 21.0, Color32::WHITE));
        ui.add_space(10.0);

        Frame::NONE
            .fill(BG_CARD)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 6.0).max(160.0));
                ui.label(RichText::new("ACCOUNT").size(11.0).color(TEXT_MUTED));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("District: {}", self.active_district_name()))
                        .size(13.5)
                        .color(Color32::WHITE),
                );
                if !self.username.is_empty() {
                    ui.label(
                        RichText::new(format!("Username: {}", self.username))
                            .size(13.0)
                            .color(TEXT_MUTED),
                    );
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(bold_text("Switch Account", 12.5, Color32::WHITE))
                                .fill(ACCENT_BLUE)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(8)),
                        )
                        .clicked()
                    {
                        self.screen = Screen::Login;
                        self.detail = None;
                    }
                    if ui
                        .add(
                            egui::Button::new(bold_text("Refresh Grades", 12.5, Color32::WHITE))
                                .fill(BG_SECONDARY)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(8)),
                        )
                        .clicked()
                    {
                        self.start_fetch(ctx, false);
                    }
                });
            });

        ui.add_space(10.0);
        Frame::NONE
            .fill(BG_CARD)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 6.0).max(160.0));
                ui.label(RichText::new("APP INFO").size(11.0).color(TEXT_MUTED));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Global Hotkey: Ctrl + Alt + 1")
                        .size(13.5)
                        .color(Color32::WHITE),
                );
                ui.label(
                    RichText::new("Drag any window edge or corner to resize.")
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
                ui.label(
                    RichText::new(
                        "Session cookies are saved locally so you stay logged in across restarts.",
                    )
                    .size(12.5)
                    .color(TEXT_MUTED),
                );
            });
    }
}

impl eframe::App for GradeMenuApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let district_name = if self.use_custom_url {
            "__custom__".to_string()
        } else if let Some(idx) = self.selected_district {
            self.districts[idx].name.clone()
        } else {
            String::new()
        };
        storage.set_string("district_name", district_name);
        storage.set_string("custom_url", self.custom_url.clone());
        storage.set_string("username", self.username.clone());
        if let Ok(tiers) = serde_json::to_string(&self.course_tiers) {
            storage.set_string("course_tiers", tiers);
        }
        if let Ok(hw) = serde_json::to_string(&self.homework) {
            storage.set_string("homework", hw);
        }
        self.hac.save_cookies();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.startup_hidden_done {
            self.startup_hidden_done = true;
            if !self.window_visible {
                hide_window(self.hwnd, ctx);
            }
        }
        self.handle_background_events(ctx);
        let in_resize_zone = handle_window_resize(ctx);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let outer_rect = ui.max_rect();
                ui.painter()
                    .rect_filled(outer_rect, CornerRadius::same(WINDOW_RADIUS), BG_DARK);

                ui.allocate_ui_with_layout(
                    outer_rect.size(),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.draw_title_bar(ui, ctx, in_resize_zone);

                        let nav_h = if self.screen == Screen::Main {
                            59.0
                        } else {
                            0.0
                        };
                        let body_h = (ui.available_height() - nav_h).max(120.0);

                        ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
                            Frame::NONE
                                .fill(Color32::TRANSPARENT)
                                .inner_margin(Margin::symmetric(22, 18))
                                .show(ui, |ui| {
                                    ui.set_min_size(ui.available_size());
                                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                    if self.screen == Screen::Login {
                                        self.draw_login_screen(ui, ctx);
                                    } else {
                                        match self.active_tab {
                                            Tab::Overview => self.draw_overview_tab(ui),
                                            Tab::Grades => {
                                                if self.detail.is_some() {
                                                    self.draw_detail_screen(ui);
                                                } else {
                                                    self.draw_courses_screen(ui, ctx);
                                                }
                                            }
                                            Tab::Gpa => self.draw_gpa_tab(ui),
                                            Tab::Planner => self.draw_planner_tab(ui),
                                            Tab::Settings => self.draw_settings_tab(ui, ctx),
                                        }
                                    }
                                });
                        });

                        if self.screen == Screen::Main {
                            self.draw_bottom_nav(ui);
                        }
                    },
                );

                ui.painter().rect_stroke(
                    outer_rect.shrink(0.5),
                    CornerRadius::same(WINDOW_RADIUS),
                    Stroke::new(1.0_f32, WINDOW_BORDER),
                    StrokeKind::Inside,
                );
            });
    }
}

fn handle_window_resize(ctx: &egui::Context) -> bool {
    let rect = ctx.screen_rect();
    let edge = 6.0;
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return false;
    };

    let left = pos.x <= rect.left() + edge;
    let right = pos.x >= rect.right() - edge;
    let top = pos.y <= rect.top() + edge;
    let bottom = pos.y >= rect.bottom() - edge;

    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };

    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
        }
        true
    } else {
        false
    }
}

fn styled_text_input(
    ui: &mut egui::Ui,
    value: &mut String,
    placeholder: &str,
    is_password: bool,
) -> egui::Response {
    let id = ui.make_persistent_id(("input_frame", placeholder));
    let has_focus = ui.memory(|m| m.has_focus(id));
    let stroke_color = if has_focus { ACCENT_BLUE } else { BORDER_COLOR };

    let mut inner_resp = None;
    Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let edit = egui::TextEdit::singleline(value)
                .id(id)
                .password(is_password)
                .frame(false)
                .desired_width(ui.available_width())
                .font(FontId::proportional(14.0))
                .hint_text(RichText::new(placeholder).color(Color32::from_gray(0x7c)));
            inner_resp = Some(ui.add(edit));
        });
    inner_resp.unwrap()
}

fn draw_triangle(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    down: bool,
    color: Color32,
) {
    let pts = if down {
        vec![
            Pos2::new(center.x - radius, center.y - radius * 0.55),
            Pos2::new(center.x + radius, center.y - radius * 0.55),
            Pos2::new(center.x, center.y + radius * 0.65),
        ]
    } else {
        vec![
            Pos2::new(center.x - radius * 0.55, center.y - radius),
            Pos2::new(center.x + radius * 0.65, center.y),
            Pos2::new(center.x - radius * 0.55, center.y + radius),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

fn draw_nav_icon(painter: &egui::Painter, tab: Tab, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.6_f32, color);
    match tab {
        Tab::Overview => {
            let roof = [
                Pos2::new(c.x - 8.0, c.y + 0.5),
                Pos2::new(c.x, c.y - 7.5),
                Pos2::new(c.x + 8.0, c.y + 0.5),
            ];
            painter.line_segment([roof[0], roof[1]], stroke);
            painter.line_segment([roof[1], roof[2]], stroke);
            let body = Rect::from_min_max(
                Pos2::new(c.x - 5.5, c.y - 0.5),
                Pos2::new(c.x + 5.5, c.y + 7.0),
            );
            painter.rect_stroke(body, CornerRadius::same(1), stroke, StrokeKind::Middle);
        }
        Tab::Grades => {
            painter.circle_stroke(c, 8.0, stroke);
            painter.text(
                Pos2::new(c.x, c.y + 0.5),
                Align2::CENTER_CENTER,
                "A+",
                bold_font(8.5),
                color,
            );
        }
        Tab::Gpa => {
            let bars = [(-5.5, 6.0), (0.0, 12.0), (5.5, 9.0)];
            for (dx, h) in bars {
                let r = Rect::from_min_max(
                    Pos2::new(c.x + dx - 1.8, c.y + 7.0 - h),
                    Pos2::new(c.x + dx + 1.8, c.y + 7.0),
                );
                painter.rect_filled(r, CornerRadius::same(1), color);
            }
        }
        Tab::Planner => {
            let box_rect =
                Rect::from_center_size(Pos2::new(c.x, c.y + 1.0), Vec2::new(14.0, 13.0));
            painter.rect_stroke(box_rect, CornerRadius::same(2), stroke, StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(box_rect.left(), box_rect.top() + 4.0),
                    Pos2::new(box_rect.right(), box_rect.top() + 4.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - 3.0, c.y + 2.5),
                    Pos2::new(c.x - 0.5, c.y + 5.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - 0.5, c.y + 5.0),
                    Pos2::new(c.x + 3.5, c.y + 0.5),
                ],
                stroke,
            );
        }
        Tab::Settings => {
            painter.circle_stroke(c, 5.2, stroke);
            painter.circle_filled(c, 1.8, color);
            for k in 0..6 {
                let angle = (k as f32) * std::f32::consts::TAU / 6.0;
                let dir = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment([c + dir * 5.2, c + dir * 8.0], stroke);
            }
        }
    }
}

fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn bold_text(text: &str, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(bold_font(size)).color(color)
}

fn grade_color(avg: Option<f64>) -> Color32 {
    match avg {
        Some(a) if a >= 90.0 => GRADE_A,
        Some(a) if a >= 80.0 => GRADE_B,
        Some(a) if a >= 70.0 => GRADE_D,
        Some(_) => GRADE_F,
        None => GRADE_NONE,
    }
}

fn percent_color(pct: Option<f64>) -> Color32 {
    match pct {
        Some(p) if p >= 90.0 => GRADE_A,
        Some(p) if p >= 80.0 => GRADE_B,
        Some(p) if p >= 70.0 => GRADE_D,
        Some(_) => GRADE_F,
        None => Color32::WHITE,
    }
}

fn draw_grade_badge(ui: &mut egui::Ui, average: Option<f64>, full_width: bool) {
    let bg = grade_color(average);
    let text_color = if average.is_some() {
        Color32::from_rgb(0x11, 0x11, 0x11)
    } else {
        Color32::from_gray(0xcc)
    };
    let label = average
        .map(|a| format!("{a:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());

    let size = if full_width {
        Vec2::new(ui.available_width(), 34.0)
    } else {
        Vec2::new(68.0, 34.0)
    };
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        bold_font(14.5),
        text_color,
    );
}

#[cfg(windows)]
fn hide_window(hwnd: Option<isize>, ctx: &egui::Context) {
    if let Some(h) = hwnd {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_HIDE};
        unsafe {
            ShowWindowAsync(h as HWND, SW_HIDE);
        }
    } else {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }
}

#[cfg(not(windows))]
fn hide_window(_hwnd: Option<isize>, ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
}

fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let regular_candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    let bold_candidates = [
        r"C:\Windows\Fonts\segoeuib.ttf",
        r"C:\Windows\Fonts\arialbd.ttf",
    ];

    if let Some(bytes) = regular_candidates
        .iter()
        .find_map(|p| std::fs::read(p).ok())
    {
        fonts
            .font_data
            .insert("ui_regular".to_owned(), FontData::from_owned(bytes).into());
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.insert(0, "ui_regular".to_owned());
        }
    }

    let bold_family = FontFamily::Name("bold".into());
    if let Some(bytes) = bold_candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        fonts
            .font_data
            .insert("ui_bold".to_owned(), FontData::from_owned(bytes).into());
        let mut chain = vec!["ui_bold".to_owned()];
        if let Some(default_prop) = fonts.families.get(&FontFamily::Proportional) {
            chain.extend(default_prop.iter().cloned());
        }
        fonts.families.insert(bold_family, chain);
    } else if let Some(default_prop) = fonts.families.get(&FontFamily::Proportional).cloned() {
        fonts.families.insert(bold_family, default_prop);
    }

    ctx.set_fonts(fonts);
}

fn configure_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_DARK;
    visuals.window_fill = BG_DARK;
    visuals.extreme_bg_color = BG_CARD;

    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(8);
    }

    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_COLOR);
    visuals.widgets.hovered.bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x5a, 0x5a, 0x5a));
    visuals.widgets.hovered.expansion = 1.0;
    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.selection.bg_fill = ACCENT_BLUE;

    style.visuals = visuals;
    ctx.set_style(style);
}
