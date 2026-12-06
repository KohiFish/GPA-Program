use crate::hac::HacClient;
use crate::models::{calc_grade, fmt_num, norm, Category, Course, District, WhatIfItem};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea,
    Stroke, Vec2, ViewportCommand,
};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

const DISTRICTS_JSON: &str = include_str!("../district.json");

const BG_DARK: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
const BG_TITLE: Color32 = Color32::from_rgb(0x2d, 0x2d, 0x2d);
const BG_CARD: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x2b);
const BG_CARD_HOVER: Color32 = Color32::from_rgb(0x34, 0x34, 0x34);
const BG_SECONDARY: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
const BORDER_COLOR: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);
const ACCENT_BLUE: Color32 = Color32::from_rgb(0x00, 0x7a, 0xcc);
const TEXT_MUTED: Color32 = Color32::from_rgb(0xaa, 0xaa, 0xaa);

const GRADE_A: Color32 = Color32::from_rgb(0x5f, 0xd9, 0x7a);
const GRADE_B: Color32 = Color32::from_rgb(0x6c, 0xb8, 0xff);
const GRADE_C: Color32 = Color32::from_rgb(0xf0, 0xc0, 0x5a);
const GRADE_D: Color32 = Color32::from_rgb(0xf0, 0x8a, 0x5a);
const GRADE_F: Color32 = Color32::from_rgb(0xe5, 0x64, 0x6a);
const GRADE_NONE: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);

pub enum SystemEvent {
    ToggleVisible,
    Quit,
}

enum FetchResult {
    Success(Vec<Course>),
    Error {
        message: String,
        auto_login: bool,
    },
}

#[derive(PartialEq, Eq)]
enum Screen {
    Login,
    Courses,
    Detail,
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
            earned_inputs.insert(
                next_id,
                item.earned.map(|v| fmt_num(v)).unwrap_or_default(),
            );
            possible_inputs.insert(
                next_id,
                item.possible.map(|v| fmt_num(v)).unwrap_or_default(),
            );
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
    fetch_tx: Sender<FetchResult>,
    fetch_rx: Receiver<FetchResult>,
    window_visible: bool,

    districts: Vec<District>,
    selected_district: Option<usize>,
    use_custom_url: bool,
    dropdown_open: bool,
    district_search: String,
    custom_url: String,
    username: String,
    password: String,

    screen: Screen,
    loading: bool,
    connection_status: String,
    courses_status: String,
    courses: Vec<Course>,
    detail: Option<DetailState>,
}

impl GradeMenuApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: tokio::runtime::Handle,
        sys_rx: Receiver<SystemEvent>,
    ) -> Self {
        configure_theme(&cc.egui_ctx);

        let mut districts: Vec<District> =
            serde_json::from_str(DISTRICTS_JSON).unwrap_or_default();
        districts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

        let mut selected_district = None;
        let mut use_custom_url = false;
        let mut custom_url = String::new();
        let mut username = String::new();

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
        }

        let (fetch_tx, fetch_rx) = mpsc::channel();
        let mut app = Self {
            rt,
            hac: Arc::new(HacClient::new()),
            sys_rx,
            fetch_tx,
            fetch_rx,
            window_visible: false,
            districts,
            selected_district,
            use_custom_url,
            dropdown_open: false,
            district_search: String::new(),
            custom_url,
            username,
            password: String::new(),
            screen: Screen::Login,
            loading: false,
            connection_status: String::new(),
            courses_status: String::new(),
            courses: Vec::new(),
            detail: None,
        };

        // If a district was saved from a previous session, try loading grades using
        // persisted disk cookies without requiring the user to re-login.
        if !app.active_district_url().is_empty() {
            app.start_fetch(&cc.egui_ctx, true);
        }

        app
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
                    self.connection_status.clear();
                    if self.screen == Screen::Login {
                        self.screen = Screen::Courses;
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

    fn draw_title_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("title_bar")
            .exact_height(35.0)
            .frame(Frame::NONE.fill(BG_TITLE).inner_margin(Margin::symmetric(14, 0)))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let drag_resp = ui.interact(
                    rect,
                    ui.id().with("title_drag"),
                    egui::Sense::click_and_drag(),
                );
                if drag_resp.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(
                        RichText::new("Grade Menu")
                            .size(13.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hide_btn = ui.add(
                            egui::Button::new(RichText::new("—").size(13.0).color(TEXT_MUTED))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                        );
                        if hide_btn.on_hover_text("Hide to tray (Ctrl+Alt+1)").clicked() {
                            self.window_visible = false;
                            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                        }
                    });
                });
            });
    }

    fn draw_login_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(
            RichText::new("Home Access Center")
                .size(20.0)
                .strong()
                .color(Color32::WHITE),
        );
        ui.label(
            RichText::new("Enter your district portal information")
                .size(13.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(12.0);

        ui.label(RichText::new("District").size(12.0).color(Color32::from_gray(0xcc)));
        ui.add_space(4.0);

        let district_label = if self.use_custom_url {
            "Other (enter URL)".to_string()
        } else if let Some(idx) = self.selected_district {
            self.districts[idx].name.clone()
        } else {
            "Select your district".to_string()
        };

        let btn_resp = ui.add_sized(
            [ui.available_width(), 36.0],
            egui::Button::new(RichText::new(district_label).size(14.0).color(Color32::WHITE))
                .fill(ACCENT_BLUE)
                .stroke(Stroke::new(1.0_f32, BORDER_COLOR))
                .corner_radius(CornerRadius::same(6)),
        );
        if btn_resp.clicked() {
            self.dropdown_open = !self.dropdown_open;
            if self.dropdown_open {
                self.district_search.clear();
            }
        }

        if self.dropdown_open {
            ui.add_space(4.0);
            Frame::NONE
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_COLOR))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.add_sized(
                        [ui.available_width(), 30.0],
                        egui::TextEdit::singleline(&mut self.district_search)
                            .hint_text("Search districts..."),
                    );
                    ui.add_space(6.0);
                    let q = self.district_search.trim().to_lowercase();
                    ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        for (idx, d) in self.districts.iter().enumerate() {
                            if !q.is_empty() && !d.name.to_lowercase().contains(&q) {
                                continue;
                            }
                            let resp = ui.add_sized(
                                [ui.available_width(), 28.0],
                                egui::Button::new(
                                    RichText::new(&d.name).size(13.0).color(Color32::WHITE),
                                )
                                .fill(Color32::TRANSPARENT),
                            );
                            if resp.clicked() {
                                self.selected_district = Some(idx);
                                self.use_custom_url = false;
                                self.dropdown_open = false;
                            }
                        }
                        ui.separator();
                        let other_resp = ui.add_sized(
                            [ui.available_width(), 28.0],
                            egui::Button::new(
                                RichText::new("Other (enter URL)").size(13.0).color(GRADE_B),
                            )
                            .fill(Color32::TRANSPARENT),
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
            ui.add_space(10.0);
            ui.label(
                RichText::new("District HAC URL")
                    .size(12.0)
                    .color(Color32::from_gray(0xcc)),
            );
            ui.add_space(4.0);
            ui.add_sized(
                [ui.available_width(), 34.0],
                egui::TextEdit::singleline(&mut self.custom_url)
                    .hint_text("https://hac.example.org"),
            );
        }

        ui.add_space(10.0);
        ui.label(RichText::new("Username").size(12.0).color(Color32::from_gray(0xcc)));
        ui.add_space(4.0);
        let user_resp = ui.add_sized(
            [ui.available_width(), 34.0],
            egui::TextEdit::singleline(&mut self.username).hint_text("Student ID"),
        );

        ui.add_space(10.0);
        ui.label(RichText::new("Password").size(12.0).color(Color32::from_gray(0xcc)));
        ui.add_space(4.0);
        let pass_resp = ui.add_sized(
            [ui.available_width(), 34.0],
            egui::TextEdit::singleline(&mut self.password)
                .password(true)
                .hint_text("Password"),
        );

        let enter_pressed = (user_resp.lost_focus() || pass_resp.lost_focus())
            && ui.input(|i| i.key_pressed(egui::Key::Enter));

        ui.add_space(14.0);
        let connect_clicked = ui
            .add_enabled(
                !self.loading,
                egui::Button::new(
                    RichText::new(if self.loading {
                        "Connecting..."
                    } else {
                        "Connect"
                    })
                    .size(14.0)
                    .strong()
                    .color(Color32::WHITE),
                )
                .fill(ACCENT_BLUE)
                .corner_radius(CornerRadius::same(6))
                .min_size(Vec2::new(ui.available_width(), 38.0)),
            )
            .clicked();

        if (connect_clicked || enter_pressed) && !self.loading {
            self.start_fetch(ctx, false);
        }

        if !self.connection_status.is_empty() {
            ui.add_space(10.0);
            ui.label(
                RichText::new(&self.connection_status)
                    .size(13.0)
                    .color(TEXT_MUTED),
            );
        }
    }

    fn draw_courses_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Grades")
                    .size(20.0)
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = ui.add_enabled(
                    !self.loading,
                    egui::Button::new(RichText::new("Refresh").size(12.0).color(Color32::WHITE))
                        .fill(ACCENT_BLUE)
                        .corner_radius(CornerRadius::same(6)),
                );
                if refresh.clicked() {
                    self.start_fetch(ctx, false);
                }

                let sign_out = ui.add(
                    egui::Button::new(RichText::new("Account").size(12.0).color(Color32::WHITE))
                        .fill(BG_SECONDARY)
                        .corner_radius(CornerRadius::same(6)),
                );
                if sign_out.clicked() {
                    self.screen = Screen::Login;
                }
            });
        });

        ui.add_space(6.0);
        if !self.courses_status.is_empty() {
            ui.label(RichText::new(&self.courses_status).size(13.0).color(TEXT_MUTED));
            ui.add_space(6.0);
        }

        let mut clicked_idx = None;
        ScrollArea::vertical().show(ui, |ui| {
            for (idx, course) in self.courses.iter().enumerate() {
                let title = if !course.title.is_empty() {
                    &course.title
                } else if !course.full_name.is_empty() {
                    &course.full_name
                } else {
                    "Unnamed course"
                };

                let frame = Frame::NONE
                    .fill(BG_CARD)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 12));
                let resp = frame
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_max_width(ui.available_width() - 78.0);
                                ui.label(
                                    RichText::new(title)
                                        .size(14.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                                if !course.code.is_empty() {
                                    ui.label(
                                        RichText::new(&course.code)
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                draw_grade_badge(ui, course.average);
                            });
                        });
                    })
                    .response;

                let card_resp = ui.interact(
                    resp.rect,
                    ui.id().with(("course_card", idx)),
                    egui::Sense::click(),
                );
                if card_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if card_resp.clicked() {
                    clicked_idx = Some(idx);
                }
                ui.add_space(8.0);
            }
        });

        if let Some(idx) = clicked_idx {
            let detail = DetailState::new(idx, &self.courses[idx]);
            self.detail = Some(detail);
            self.screen = Screen::Detail;
        }
    }

    fn draw_detail_screen(&mut self, ui: &mut egui::Ui) {
        let Some(detail) = self.detail.as_mut() else {
            self.screen = Screen::Courses;
            return;
        };
        let course = &self.courses[detail.course_index];

        let back = ui.add(
            egui::Button::new(RichText::new("← Back").size(12.0).color(Color32::WHITE))
                .fill(ACCENT_BLUE)
                .corner_radius(CornerRadius::same(6)),
        );
        if back.clicked() {
            self.screen = Screen::Courses;
            return;
        }

        ui.add_space(8.0);
        let heading = if !course.title.is_empty() {
            &course.title
        } else {
            &course.full_name
        };
        ui.label(
            RichText::new(heading)
                .size(20.0)
                .strong()
                .color(Color32::WHITE),
        );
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
        ui.horizontal(|ui| {
            let box_width = if detail.editing || dirty {
                (ui.available_width() - 10.0) / 2.0
            } else {
                ui.available_width()
            };

            Frame::NONE
                .fill(BG_CARD)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(box_width - 20.0);
                    ui.label(RichText::new("CURRENT").size(11.0).color(TEXT_MUTED));
                    ui.add_space(4.0);
                    draw_grade_badge(ui, course.average);
                });

            if detail.editing || dirty {
                Frame::NONE
                    .fill(BG_CARD)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(box_width - 20.0);
                        ui.label(RichText::new("WHAT-IF").size(11.0).color(TEXT_MUTED));
                        ui.add_space(4.0);
                        draw_grade_badge(ui, result.total);
                        ui.add_space(4.0);
                        let (delta_text, delta_color) = match (result.total, baseline) {
                            (Some(r), Some(b)) if (r - b).abs() >= 0.05 => {
                                let d = r - b;
                                let sign = if d > 0.0 { "+" } else { "" };
                                let col = if d > 0.0 { GRADE_A } else { GRADE_F };
                                (format!("{sign}{d:.1}% vs current"), col)
                            }
                            _ => ("No change".to_string(), TEXT_MUTED),
                        };
                        ui.label(RichText::new(delta_text).size(11.0).color(delta_color));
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
                    egui::Button::new(RichText::new(edit_label).size(12.0).color(Color32::WHITE))
                        .fill(ACCENT_BLUE)
                        .corner_radius(CornerRadius::same(6)),
                )
                .clicked()
            {
                detail.editing = !detail.editing;
            }

            if detail.editing {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("+ Add assignment")
                                .size(12.0)
                                .color(Color32::WHITE),
                        )
                        .fill(BG_SECONDARY)
                        .corner_radius(CornerRadius::same(6)),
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
                        egui::Button::new(
                            RichText::new("Reset").size(12.0).color(Color32::WHITE),
                        )
                        .fill(BG_SECONDARY)
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .clicked()
                {
                    detail.items.retain(|i| !i.added);
                    for item in &mut detail.items {
                        item.earned = item.original;
                        detail.earned_inputs.insert(
                            item.id,
                            item.earned.map(fmt_num).unwrap_or_default(),
                        );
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
        ui.label(RichText::new("CATEGORIES").size(12.0).color(TEXT_MUTED));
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

        ScrollArea::vertical().show(ui, |ui| {
            for (key, name, cat_opt) in &groups {
                let is_open = detail.open_categories.contains(key);
                let chevron = if is_open { "▾" } else { "▸" };

                let computed = result.cat_results.get(key).copied().flatten();
                let hac_pct = cat_opt.and_then(|c| c.percent);
                let display_pct = if dirty || hac_pct.is_none() {
                    computed
                } else {
                    hac_pct
                };

                let header_resp = ui.horizontal(|ui| {
                    ui.label(RichText::new(chevron).size(13.0).color(TEXT_MUTED));
                    ui.label(RichText::new(name).size(13.0).strong().color(Color32::WHITE));
                    if let Some(wt) = cat_opt.and_then(|c| c.weight) {
                        ui.label(
                            RichText::new(format!("({wt}%)"))
                                .size(12.0)
                                .color(TEXT_MUTED),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let pct_text = display_pct
                            .map(|v| format!("{}%", fmt_num(v)))
                            .unwrap_or_else(|| "N/A".to_string());
                        ui.label(
                            RichText::new(pct_text)
                                .size(13.0)
                                .strong()
                                .color(percent_color(display_pct)),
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
                    });
                });

                let click_resp = ui.interact(
                    header_resp.response.rect,
                    ui.id().with(("cat_hdr", key)),
                    egui::Sense::click(),
                );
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
                        let mut any_in_group = false;
                        for item in &mut detail.items {
                            if norm(&item.category) != *key {
                                continue;
                            }
                            any_in_group = true;
                            ui.horizontal(|ui| {
                                if detail.editing {
                                    ui.vertical(|ui| {
                                        ui.set_max_width(ui.available_width() - 165.0);
                                        if item.added {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut item.name)
                                                    .desired_width(140.0),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(&item.name)
                                                    .size(13.0)
                                                    .color(Color32::WHITE),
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

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if item.added {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("×")
                                                            .size(16.0)
                                                            .color(GRADE_F),
                                                    )
                                                    .fill(Color32::TRANSPARENT),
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
                                                    .desired_width(45.0)
                                                    .hint_text("Total"),
                                            );
                                            if p_resp.changed() {
                                                item.possible = p_buf.trim().parse::<f64>().ok();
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

                                        ui.label(RichText::new("/").size(13.0).color(TEXT_MUTED));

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
                                    });
                                } else {
                                    ui.vertical(|ui| {
                                        ui.set_max_width(ui.available_width() - 95.0);
                                        ui.label(
                                            RichText::new(&item.name)
                                                .size(13.0)
                                                .color(Color32::WHITE),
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

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                                            (Some(e), Some(p)) if p > 0.0 => Some((e / p) * 100.0),
                                            _ => None,
                                        };
                                        let mut rt = RichText::new(score_label)
                                            .size(13.0)
                                            .strong()
                                            .color(percent_color(pct));
                                        if item.is_changed() {
                                            rt = rt.underline();
                                        }
                                        ui.label(rt);
                                    });
                                }
                            });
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
}

impl eframe::App for GradeMenuApp {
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
        self.hac.save_cookies();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_background_events(ctx);
        self.draw_title_bar(ctx);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG_DARK).inner_margin(Margin::same(20)))
            .show(ctx, |ui| match self.screen {
                Screen::Login => self.draw_login_screen(ui, ctx),
                Screen::Courses => self.draw_courses_screen(ui, ctx),
                Screen::Detail => self.draw_detail_screen(ui),
            });
    }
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

fn draw_grade_badge(ui: &mut egui::Ui, average: Option<f64>) {
    let bg = grade_color(average);
    let text_color = if average.is_some() {
        Color32::from_rgb(0x11, 0x11, 0x11)
    } else {
        Color32::from_gray(0xcc)
    };
    let label = average
        .map(|a| format!("{a:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());

    Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(48.0);
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(label)
                        .font(FontId::proportional(15.0))
                        .strong()
                        .color(text_color),
                );
            });
        });
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_DARK;
    visuals.window_fill = BG_DARK;
    visuals.extreme_bg_color = BG_CARD;
    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_COLOR);
    visuals.widgets.hovered.bg_fill = BG_CARD_HOVER;
    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.selection.bg_fill = ACCENT_BLUE;
    ctx.set_visuals(visuals);
}
