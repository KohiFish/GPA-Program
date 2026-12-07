use crate::calendar::{
    CalendarEvent, CalendarSource, SimpleDate, build_merged_calendar_events, today_local,
};
use crate::hac::{HacClient, HacData, MarkingPeriodGrades};
use crate::models::{
    Category, Course, CourseTier, District, HomeworkItem, MarkingPeriod, StudentProfile,
    TranscriptData, WhatIfItem, calc_gpa, calc_grade, fmt_num, norm,
};
pub use crate::theme::{
    CustomColorMode, CustomThemeConfig, DEFAULT_ACCENT_BLUE, GradeColorsConfig, HomePageConfig,
    HomeWidgetKind, PersonalInfoConfig, RgbColor, ThemeMode, ThemePalette, ThemePreset,
    blend_color, contrast_text_for, darken_color, hsv_to_rgb, lighten_color,
};
use directories::ProjectDirs;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Layout, Margin, Pos2, Rect, ResizeDirection, RichText, ScrollArea, Shadow,
    Stroke, StrokeKind, Vec2, ViewportCommand,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

const DISTRICTS_JSON: &str = include_str!("../district.json");

pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [400.0, 550.0];
pub const MIN_WINDOW_SIZE: [f32; 2] = [340.0, 460.0];
const MAX_WINDOW_SIZE: [f32; 2] = [3840.0, 2160.0];

const WINDOW_RADIUS: u8 = 12;

fn window_size_path() -> Option<PathBuf> {
    ProjectDirs::from("com", "kohifish", "GradeMenu")
        .map(|dirs| dirs.data_local_dir().join("window_size.json"))
}

pub fn load_saved_window_size() -> Option<[f32; 2]> {
    let path = window_size_path()?;
    let raw = fs::read_to_string(path).ok()?;
    let size: [f32; 2] = serde_json::from_str(&raw).ok()?;
    if size[0].is_finite()
        && size[1].is_finite()
        && size[0] >= MIN_WINDOW_SIZE[0]
        && size[1] >= MIN_WINDOW_SIZE[1]
        && size[0] <= MAX_WINDOW_SIZE[0]
        && size[1] <= MAX_WINDOW_SIZE[1]
    {
        Some(size)
    } else {
        None
    }
}

pub fn save_window_size(size: [f32; 2]) {
    let Some(path) = window_size_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(&size) {
        let _ = fs::write(path, json);
    }
}

enum FetchResult {
    Success(HacData),
    Error {
        message: String,
        auto_login: bool,
    },
    MarkingPeriodSuccess {
        request_id: u64,
        result: MarkingPeriodGrades,
    },
    MarkingPeriodError {
        request_id: u64,
        requested_value: String,
        message: String,
    },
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

#[derive(PartialEq, Eq, Clone, Copy)]
enum CustomEditorTab {
    Theme,
    Grades,
    Home,
    Personal,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum PlannerSubTab {
    Planner,
    Calendar,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum CalendarFilter {
    All,
    HacOnly,
    PlannerOnly,
}

struct DetailState {
    heading: String,
    subtitle: String,
    average: Option<f64>,
    categories: Vec<Category>,
    baseline: Option<f64>,
    editing: bool,
    open_categories: HashSet<String>,
    last_key: String,
    next_id: u64,
    items: Vec<WhatIfItem>,
    earned_inputs: HashMap<u64, String>,
    possible_inputs: HashMap<u64, String>,
    open_cat_dropdown: Option<u64>,
    focus_item_id: Option<u64>,
}

impl DetailState {
    fn new(course: &Course, mp_label: Option<String>) -> Self {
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

        let heading = if !course.title.is_empty() {
            course.title.clone()
        } else {
            course.full_name.clone()
        };
        let subtitle = match (course.code.is_empty(), mp_label.as_deref()) {
            (false, Some(mp)) => format!("{} • {mp}", course.code),
            (false, None) => course.code.clone(),
            (true, Some(mp)) => mp.to_string(),
            (true, None) => String::new(),
        };
        let baseline = calc_grade(&course.categories, &items).total;

        Self {
            heading,
            subtitle,
            average: course.average,
            categories: course.categories.clone(),
            baseline,
            editing: false,
            open_categories: HashSet::new(),
            last_key: String::new(),
            next_id,
            items,
            earned_inputs,
            possible_inputs,
            open_cat_dropdown: None,
            focus_item_id: None,
        }
    }

    fn is_dirty(&self) -> bool {
        self.items.iter().any(WhatIfItem::is_changed)
    }
}

pub struct GradeMenuApp {
    rt: tokio::runtime::Handle,
    hac: Arc<HacClient>,
    hwnd: Option<isize>,
    fetch_tx: Sender<FetchResult>,
    fetch_rx: Receiver<FetchResult>,
    window_visible: Arc<AtomicBool>,
    startup_hidden_done: bool,
    last_window_size: [f32; 2],
    shared_window_size: Arc<Mutex<[f32; 2]>>,
    window_size_tweaked: bool,
    window_size_dirty: bool,
    _tray: Option<tray_icon::TrayIcon>,

    theme_mode: ThemeMode,
    accent_color: Color32,
    custom_theme: CustomThemeConfig,
    grade_colors: GradeColorsConfig,
    home_config: HomePageConfig,
    personal_config: PersonalInfoConfig,
    show_custom_editor: bool,
    custom_editor_tab: CustomEditorTab,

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
    marking_periods: Vec<MarkingPeriod>,
    current_marking_period: Option<String>,
    selected_marking_period: Option<String>,
    mp_courses: HashMap<String, Vec<Course>>,
    mp_loading: Option<String>,
    mp_request_id: u64,
    transcript: TranscriptData,
    student_profile: StudentProfile,
    show_past_credits: bool,
    show_zero_credit_courses: bool,
    detail: Option<DetailState>,

    course_tiers: HashMap<String, CourseTier>,
    homework: Vec<HomeworkItem>,
    next_hw_id: u64,
    new_hw_title: String,
    new_hw_course: String,
    new_hw_due: String,

    planner_sub_tab: PlannerSubTab,
    calendar_events: Vec<CalendarEvent>,
    cached_calendar: Option<(SimpleDate, Vec<CalendarEvent>, Vec<u64>)>,
    calendar_dirty: bool,
    calendar_year: i32,
    calendar_month: u8,
    calendar_filter: CalendarFilter,
    calendar_show_empty_days: bool,
}

impl GradeMenuApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: tokio::runtime::Handle,
        window_visible: Arc<AtomicBool>,
        shared_window_size: Arc<Mutex<[f32; 2]>>,
        hwnd: Option<isize>,
        initial_size: [f32; 2],
        window_size_tweaked: bool,
        tray: Option<tray_icon::TrayIcon>,
    ) -> Self {
        configure_fonts(&cc.egui_ctx);

        let mut districts: Vec<District> = serde_json::from_str(DISTRICTS_JSON).unwrap_or_default();
        districts.sort_by_key(|a| a.name.to_lowercase());

        let mut selected_district = None;
        let mut use_custom_url = false;
        let mut custom_url = String::new();
        let mut username = String::new();
        let mut course_tiers = HashMap::new();
        let mut homework: Vec<HomeworkItem> = Vec::new();
        let mut theme_mode = ThemeMode::Dark;
        let mut custom_theme = CustomThemeConfig::default();
        let mut grade_colors = GradeColorsConfig::default();
        let mut home_config = HomePageConfig::default();
        let mut personal_config = PersonalInfoConfig::default();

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
            if let Some(raw_tiers) = storage.get_string("course_tiers")
                && let Ok(parsed) = serde_json::from_str(&raw_tiers)
            {
                course_tiers = parsed;
            }
            if let Some(raw_hw) = storage.get_string("homework")
                && let Ok(parsed) = serde_json::from_str::<Vec<HomeworkItem>>(&raw_hw)
            {
                homework = parsed
                    .into_iter()
                    .filter_map(|mut item| {
                        item.title = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
                        item.course = item.course.split_whitespace().collect::<Vec<_>>().join(" ");
                        item.due_date = item
                            .due_date
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if item.title.is_empty() {
                            None
                        } else {
                            Some(item)
                        }
                    })
                    .collect();
            }
            if let Some(mode_str) = storage.get_string("theme_mode") {
                theme_mode = match mode_str.as_str() {
                    "light" => ThemeMode::Light,
                    "custom" => ThemeMode::Custom,
                    _ => ThemeMode::Dark,
                };
            }
            if let Some(raw_custom) = storage.get_string("custom_theme")
                && let Ok(parsed) = serde_json::from_str(&raw_custom)
            {
                custom_theme = parsed;
            }
            if let Some(raw_grades) = storage.get_string("grade_colors")
                && let Ok(parsed) = serde_json::from_str(&raw_grades)
            {
                grade_colors = parsed;
            }
            if let Some(raw_home) = storage.get_string("home_config")
                && let Ok(mut parsed) = serde_json::from_str::<HomePageConfig>(&raw_home)
            {
                parsed.ensure_all_widgets_present();
                if parsed.title.trim() == "Overview" {
                    parsed.title.clear();
                }
                home_config = parsed;
            }
            if let Some(raw_personal) = storage.get_string("personal_config")
                && let Ok(parsed) = serde_json::from_str::<PersonalInfoConfig>(&raw_personal)
            {
                personal_config = parsed;
            }
        }

        let accent_color = DEFAULT_ACCENT_BLUE;
        configure_theme(
            &cc.egui_ctx,
            &ThemePalette::build(theme_mode, accent_color, &custom_theme, &grade_colors),
        );

        let today = today_local();
        let next_hw_id = homework.iter().map(|h| h.id).max().unwrap_or(0) + 1;
        let (fetch_tx, fetch_rx) = mpsc::channel();

        let mut app = Self {
            rt,
            hac: Arc::new(HacClient::new()),
            hwnd,
            fetch_tx,
            fetch_rx,
            window_visible,
            startup_hidden_done: false,
            last_window_size: initial_size,
            shared_window_size,
            window_size_tweaked,
            window_size_dirty: false,
            _tray: tray,
            theme_mode,
            accent_color,
            custom_theme,
            grade_colors,
            home_config,
            personal_config,
            show_custom_editor: false,
            custom_editor_tab: CustomEditorTab::Theme,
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
            marking_periods: MarkingPeriod::defaults(),
            current_marking_period: None,
            selected_marking_period: None,
            mp_courses: HashMap::new(),
            mp_loading: None,
            mp_request_id: 0,
            transcript: TranscriptData::default(),
            student_profile: StudentProfile::default(),
            show_past_credits: false,
            show_zero_credit_courses: false,
            detail: None,
            course_tiers,
            homework,
            next_hw_id,
            new_hw_title: String::new(),
            new_hw_course: String::new(),
            new_hw_due: String::new(),
            planner_sub_tab: PlannerSubTab::Planner,
            calendar_events: Vec::new(),
            cached_calendar: None,
            calendar_dirty: true,
            calendar_year: today.year,
            calendar_month: today.month,
            calendar_filter: CalendarFilter::All,
            calendar_show_empty_days: false,
        };

        if !app.active_district_url().is_empty() {
            app.start_fetch(&cc.egui_ctx, true);
        }

        app
    }

    fn palette(&self) -> ThemePalette {
        ThemePalette::build(
            self.theme_mode,
            self.accent_color,
            &self.custom_theme,
            &self.grade_colors,
        )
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

    fn ensure_calendar_cache(&mut self, today: SimpleDate) {
        let needs_rebuild = self.calendar_dirty
            || self
                .cached_calendar
                .as_ref()
                .is_none_or(|(d, _, _)| *d != today);
        if needs_rebuild {
            let (mut merged, mut unscheduled) = build_merged_calendar_events(
                &self.calendar_events,
                &self.courses,
                &self.homework,
                today,
            );
            merged.shrink_to_fit();
            unscheduled.shrink_to_fit();
            self.cached_calendar = Some((today, merged, unscheduled));
            self.calendar_dirty = false;
        }
    }

    fn active_marking_period_value(&self) -> Option<&str> {
        self.selected_marking_period
            .as_deref()
            .or(self.current_marking_period.as_deref())
            .or_else(|| self.marking_periods.first().map(|p| p.value.as_str()))
    }

    fn marking_period_label(&self, value: &str) -> String {
        self.marking_periods
            .iter()
            .find(|p| p.value == value)
            .map(|p| p.label.clone())
            .unwrap_or_else(|| value.to_string())
    }

    fn displayed_courses(&self) -> &[Course] {
        if let Some(active) = self.active_marking_period_value() {
            if let Some(list) = self.mp_courses.get(active) {
                return list.as_slice();
            }
            if self.current_marking_period.as_deref() == Some(active)
                || self.current_marking_period.is_none()
            {
                return &self.courses;
            }
            return &[];
        }
        &self.courses
    }

    fn select_marking_period(&mut self, ctx: &egui::Context, mp_value: String) {
        self.selected_marking_period = Some(mp_value.clone());
        self.detail = None;
        self.courses_status.clear();

        if self.mp_courses.contains_key(&mp_value) {
            self.mp_request_id += 1;
            self.mp_loading = None;
        } else if !self.loading {
            self.start_marking_period_fetch(ctx, mp_value);
        }
    }

    fn start_marking_period_fetch(&mut self, ctx: &egui::Context, mp_value: String) {
        let url = self.active_district_url();
        if url.is_empty() {
            return;
        }

        self.mp_request_id += 1;
        let request_id = self.mp_request_id;
        self.mp_loading = Some(mp_value.clone());
        self.courses_status.clear();

        let hac = Arc::clone(&self.hac);
        let tx = self.fetch_tx.clone();
        let ctx = ctx.clone();
        let user = self.username.clone();
        let pass = self.password.clone();

        self.rt.spawn(async move {
            let res = hac.fetch_marking_period(&url, &user, &pass, &mp_value).await;
            let msg = match res {
                Ok(result) => FetchResult::MarkingPeriodSuccess { request_id, result },
                Err(err) => FetchResult::MarkingPeriodError {
                    request_id,
                    requested_value: mp_value,
                    message: err.to_string(),
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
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
            self.courses_status.clear();
        }

        let hac = Arc::clone(&self.hac);
        let tx = self.fetch_tx.clone();
        let ctx = ctx.clone();
        let user = self.username.clone();
        let pass = self.password.clone();
        let requested_mp = if !auto_login && self.screen == Screen::Main {
            self.selected_marking_period.clone()
        } else {
            None
        };

        self.rt.spawn(async move {
            let res = hac
                .fetch_grades(&url, &user, &pass, requested_mp.as_deref())
                .await;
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

    fn handle_background_events(&mut self, _ctx: &egui::Context) {
        while let Ok(res) = self.fetch_rx.try_recv() {
            match res {
                FetchResult::Success(data) => {
                    self.loading = false;
                    self.courses_status.clear();
                    self.mp_courses.clear();
                    self.mp_loading = None;
                    self.mp_request_id += 1;

                    self.marking_periods = if data.marking_periods.is_empty() {
                        MarkingPeriod::defaults()
                    } else {
                        data.marking_periods
                    };
                    self.current_marking_period = data
                        .current_marking_period
                        .or_else(|| self.marking_periods.first().map(|p| p.value.clone()));

                    if let Some(cur) = &self.current_marking_period {
                        let mut cur_courses = data.courses.clone();
                        cur_courses.shrink_to_fit();
                        self.mp_courses.insert(cur.clone(), cur_courses);
                    }

                    if let (Some(sel_mp), Some(mut sel_courses)) =
                        (data.selected_marking_period, data.selected_courses)
                    {
                        sel_courses.shrink_to_fit();
                        self.mp_courses.insert(sel_mp.clone(), sel_courses);
                        self.selected_marking_period = Some(sel_mp);
                    } else {
                        self.selected_marking_period = self.current_marking_period.clone();
                    }

                    self.courses = data.courses;
                    self.courses.shrink_to_fit();
                    self.transcript = data.transcript;
                    self.transcript.courses.shrink_to_fit();
                    self.calendar_events = data.calendar_events;
                    self.calendar_events.shrink_to_fit();
                    self.calendar_dirty = true;
                    self.student_profile = data.profile;
                    self.detail = None;
                    self.connection_status.clear();
                    if self.screen == Screen::Login {
                        self.screen = Screen::Main;
                        self.active_tab = Tab::Grades;
                    }
                    if !self.window_visible.load(Ordering::SeqCst) {
                        crate::trim_working_set();
                    }
                }
                FetchResult::Error {
                    message,
                    auto_login,
                } => {
                    self.loading = false;
                    if auto_login {
                        self.connection_status.clear();
                    } else if self.screen == Screen::Login {
                        self.connection_status = format!("Failed: {message}");
                    } else {
                        self.courses_status = format!("Refresh failed: {message}");
                    }
                }
                FetchResult::MarkingPeriodSuccess { request_id, mut result } => {
                    if !result.marking_periods.is_empty() {
                        self.marking_periods = result.marking_periods;
                    }
                    result.courses.shrink_to_fit();
                    self.mp_courses
                        .insert(result.requested_value.clone(), result.courses.clone());
                    if let Some(active) = &result.active_value {
                        self.mp_courses
                            .insert(active.clone(), result.courses.clone());
                        if self.current_marking_period.as_deref() == Some(active.as_str()) {
                            self.courses = result.courses;
                            self.courses.shrink_to_fit();
                            self.calendar_dirty = true;
                        }
                    }
                    if request_id == self.mp_request_id {
                        self.mp_loading = None;
                        self.courses_status.clear();
                        if let Some(active) = result.active_value
                            && self.selected_marking_period.as_deref()
                                == Some(result.requested_value.as_str())
                        {
                            self.selected_marking_period = Some(active);
                        }
                    }
                    if !self.window_visible.load(Ordering::SeqCst) {
                        crate::trim_working_set();
                    }
                }
                FetchResult::MarkingPeriodError {
                    request_id,
                    requested_value,
                    message,
                } => {
                    if request_id == self.mp_request_id {
                        self.mp_loading = None;
                        let label = self.marking_period_label(&requested_value);
                        self.courses_status = format!("Failed to load {label}: {message}");
                    }
                }
            }
        }
    }

    fn draw_title_bar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        in_resize_zone: bool,
        theme: &ThemePalette,
    ) {
        let top_radius = CornerRadius {
            nw: WINDOW_RADIUS,
            ne: WINDOW_RADIUS,
            sw: 0,
            se: 0,
        };
        Frame::NONE
            .fill(theme.bg_title)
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
                    ui.label(bold_text("Grade Menu", 13.5, theme.text_primary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hide_btn = ghost_icon_button(
                            ui,
                            "—",
                            13.0,
                            theme.text_muted,
                            theme.bg_ghost_hover,
                            Vec2::new(28.0, 24.0),
                        );
                        #[cfg(target_os = "macos")]
                        let hide_hover = "Hide to menu bar (⌘⌥1)";
                        #[cfg(not(target_os = "macos"))]
                        let hide_hover = "Hide to tray (Ctrl+Alt+1)";
                        if hide_btn.on_hover_text(hide_hover).clicked() {
                            self.window_visible.store(false, Ordering::SeqCst);
                            hide_window(self.hwnd, ctx);
                        }
                    });
                });
            });
    }

    fn draw_bottom_nav(&mut self, ui: &mut egui::Ui, theme: &ThemePalette) {
        let bottom_radius = CornerRadius {
            nw: 0,
            ne: 0,
            sw: WINDOW_RADIUS,
            se: WINDOW_RADIUS,
        };

        let divider_rect =
            Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 1.0));
        ui.painter().rect_filled(divider_rect, 0.0, theme.divider);

        Frame::NONE
            .fill(theme.bg_nav)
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
                                theme.bg_nav_active,
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                pill_rect,
                                CornerRadius::same(10),
                                theme.bg_nav_hover,
                            );
                        }
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }

                        let fg = if active {
                            theme.accent
                        } else {
                            theme.text_muted
                        };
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
                            if tab != Tab::Gpa {
                                self.show_past_credits = false;
                            }
                            if tab != Tab::Settings {
                                self.show_custom_editor = false;
                            }
                            self.active_tab = tab;
                        }
                    }
                });
            });
    }

    fn draw_login_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &ThemePalette) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(bold_text("Home Access Center", 22.0, theme.text_primary));
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Enter your district portal information")
                        .size(13.5)
                        .color(theme.text_muted),
                );
                ui.add_space(20.0);

                ui.label(
                    RichText::new("District")
                        .size(12.5)
                        .color(theme.text_secondary),
                );
                ui.add_space(6.0);

                let district_label = if self.use_custom_url {
                    "Other (enter URL)".to_string()
                } else if let Some(idx) = self.selected_district {
                    self.districts[idx].name.clone()
                } else {
                    "Select your district".to_string()
                };

                let tri_radius = 4.0_f32;
                let tri_gap = 7.0_f32;
                let padding = Vec2::new(12.0, 6.0);
                let galley = ui.painter().layout_no_wrap(
                    district_label.clone(),
                    bold_font(14.0),
                    theme.accent_text,
                );
                let content_w = galley.size().x + tri_gap + tri_radius * 2.0;
                let desired = Vec2::new(
                    ui.available_width().max(content_w + padding.x * 2.0),
                    40.0_f32.max(galley.size().y + padding.y * 2.0),
                );
                let (rect, btn_resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                let fill = if btn_resp.is_pointer_button_down_on() {
                    theme.accent_active
                } else if btn_resp.hovered() {
                    theme.accent_hover
                } else {
                    theme.accent
                };
                if btn_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(theme.button_radius), fill);
                let start_x = rect.center().x - content_w * 0.5;
                let text_w = galley.size().x;
                ui.painter().galley(
                    Pos2::new(start_x, rect.center().y - galley.size().y * 0.5),
                    galley,
                    theme.accent_text,
                );
                draw_triangle(
                    ui.painter(),
                    Pos2::new(start_x + text_w + tri_gap + tri_radius, rect.center().y + 0.5),
                    tri_radius,
                    !self.dropdown_open,
                    theme.accent_text,
                );
                if btn_resp.clicked() {
                    self.dropdown_open = !self.dropdown_open;
                    if self.dropdown_open {
                        self.district_search.clear();
                    }
                }

                if self.dropdown_open {
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(theme.bg_popup)
                        .stroke(Stroke::new(1.0_f32, theme.border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            styled_text_input(
                                ui,
                                &mut self.district_search,
                                "Search districts...",
                                false,
                                theme,
                            );
                            ui.add_space(6.0);
                            let q = self.district_search.trim().to_lowercase();
                            ScrollArea::vertical().max_height(155.0).show(ui, |ui| {
                                let item_w = ui.available_width();
                                for (idx, d) in self.districts.iter().enumerate() {
                                    if !q.is_empty() && !d.name.to_lowercase().contains(&q) {
                                        continue;
                                    }
                                    if list_item_button(
                                        ui,
                                        &d.name,
                                        13.5,
                                        theme.text_primary,
                                        item_w,
                                        theme,
                                    )
                                    .clicked()
                                    {
                                        self.selected_district = Some(idx);
                                        self.use_custom_url = false;
                                        self.dropdown_open = false;
                                    }
                                }
                                draw_divider(ui, item_w, theme.divider);
                                if list_item_button(
                                    ui,
                                    "Other (enter URL)",
                                    13.5,
                                    theme.pct_b,
                                    item_w,
                                    theme,
                                )
                                .clicked()
                                {
                                    self.selected_district = None;
                                    self.use_custom_url = true;
                                    self.dropdown_open = false;
                                }
                            });
                        });
                }

                if self.use_custom_url {
                    ui.add_space(14.0);
                    ui.label(
                        RichText::new("District HAC URL")
                            .size(12.5)
                            .color(theme.text_secondary),
                    );
                    ui.add_space(6.0);
                    styled_text_input(
                        ui,
                        &mut self.custom_url,
                        "https://hac.example.org",
                        false,
                        theme,
                    );
                }

                ui.add_space(14.0);
                let user_resp = styled_text_input(ui, &mut self.username, "Username", false, theme);

                ui.add_space(12.0);
                let pass_resp = styled_text_input(ui, &mut self.password, "Password", true, theme);

                let enter_pressed = (user_resp.lost_focus() || pass_resp.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));

                ui.add_space(18.0);
                let connect_resp = accent_button(
                    ui,
                    if self.loading {
                        "Connecting..."
                    } else {
                        "Connect"
                    },
                    14.0,
                    Some(Vec2::new(ui.available_width(), 40.0)),
                    !self.loading,
                    theme,
                );

                if (connect_resp.clicked() || enter_pressed) && !self.loading {
                    self.start_fetch(ctx, false);
                }

                if !self.connection_status.is_empty() {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(&self.connection_status)
                            .size(13.0)
                            .color(theme.text_muted),
                    );
                }
            });
    }

    fn draw_overview_tab(&mut self, ui: &mut egui::Ui, theme: &ThemePalette) {
        let cfg = self.home_config.clone();
        let card_bg = if cfg.use_custom_colors {
            cfg.card_bg_color.to_color32()
        } else {
            theme.bg_card
        };
        let card_hover = if theme.is_dark {
            lighten_color(card_bg, 0.08)
        } else {
            darken_color(card_bg, 0.94)
        };
        let card_active = if theme.is_dark {
            lighten_color(card_bg, 0.14)
        } else {
            darken_color(card_bg, 0.89)
        };
        let title_color = if cfg.use_custom_colors {
            cfg.title_color.to_color32()
        } else {
            theme.text_primary
        };
        let uw_color = if cfg.use_custom_colors {
            cfg.unweighted_gpa_color.to_color32()
        } else {
            theme.pct_a
        };
        let w_color = if cfg.use_custom_colors {
            cfg.weighted_gpa_color.to_color32()
        } else {
            theme.pct_b
        };

        let make_card = |margin: Margin| -> Frame {
            let mut f = Frame::NONE
                .fill(card_bg)
                .corner_radius(CornerRadius::same(theme.card_radius))
                .inner_margin(margin);
            if theme.border_width > 0.0 {
                f = f.stroke(Stroke::new(theme.border_width, theme.divider));
            }
            f
        };

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let custom_title = cfg.title.trim();
                let header_title = if !custom_title.is_empty() && custom_title != "Overview" {
                    custom_title
                } else if self.personal_config.show_name_on_home
                    && !self.student_profile.name.is_empty()
                {
                    self.student_profile.name.as_str()
                } else {
                    "Overview"
                };
                ui.label(bold_text(header_title, 21.0, title_color));
                if cfg.show_district_subtitle {
                    ui.label(
                        RichText::new(self.active_district_name())
                            .size(12.5)
                            .color(theme.text_muted),
                    );
                }
                if !cfg.custom_subtitle.trim().is_empty() {
                    ui.label(
                        RichText::new(cfg.custom_subtitle.trim())
                            .size(12.5)
                            .color(theme.text_secondary),
                    );
                }
                ui.add_space(10.0);

                let gpa = calc_gpa(&self.courses, &self.transcript.courses, &self.course_tiers);
                let avail_w = (ui.available_width() - 6.0).max(200.0);

                for kind in cfg.widget_order.iter().copied() {
                    match kind {
                        HomeWidgetKind::GpaSummary => {
                            if !cfg.show_gpa_summary
                                || (!cfg.show_unweighted_gpa && !cfg.show_weighted_gpa)
                            {
                                continue;
                            }
                            let both = cfg.show_unweighted_gpa && cfg.show_weighted_gpa;
                            let box_w = if both {
                                (avail_w - 10.0) / 2.0
                            } else {
                                avail_w
                            };

                            ui.horizontal(|ui| {
                                if cfg.show_unweighted_gpa {
                                    make_card(Margin::same(theme.card_padding)).show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width((box_w - 24.0).max(80.0));
                                            ui.label(
                                                RichText::new("UNWEIGHTED GPA")
                                                    .size(11.0)
                                                    .color(theme.text_muted),
                                            );
                                            ui.add_space(4.0);
                                            let val = gpa
                                                .unweighted
                                                .or(self.transcript.official_unweighted_gpa)
                                                .map(|v| format!("{v:.3}"))
                                                .unwrap_or_else(|| "N/A".to_string());
                                            ui.label(bold_text(&val, 22.0, uw_color));
                                            if let Some(off_uw) =
                                                self.transcript.official_unweighted_gpa
                                            {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Transcript: {off_uw:.3}"
                                                    ))
                                                    .size(11.0)
                                                    .color(theme.text_muted),
                                                );
                                            }
                                        });
                                    });
                                }
                                if cfg.show_weighted_gpa {
                                    make_card(Margin::same(theme.card_padding)).show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width((box_w - 24.0).max(80.0));
                                            ui.label(
                                                RichText::new("WEIGHTED GPA")
                                                    .size(11.0)
                                                    .color(theme.text_muted),
                                            );
                                            ui.add_space(4.0);
                                            let val = gpa
                                                .weighted
                                                .or(self.transcript.official_weighted_gpa)
                                                .map(|v| format!("{v:.3}"))
                                                .unwrap_or_else(|| "N/A".to_string());
                                            ui.label(bold_text(&val, 22.0, w_color));
                                            if let Some(off_w) =
                                                self.transcript.official_weighted_gpa
                                            {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Transcript: {off_w:.3}"
                                                    ))
                                                    .size(11.0)
                                                    .color(theme.text_muted),
                                                );
                                            }
                                        });
                                    });
                                }
                            });
                            ui.add_space(10.0);
                        }
                        HomeWidgetKind::GradesSnapshot => {
                            if !cfg.show_grades_snapshot {
                                continue;
                            }
                            let mut open_course: Option<usize> = None;
                            make_card(Margin::same(theme.card_padding)).show(ui, |ui| {
                                ui.set_width((avail_w - 24.0).max(120.0));
                                ui.horizontal(|ui| {
                                    ui.label(bold_text("GRADES SNAPSHOT", 11.0, theme.text_muted));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new("All Grades ›")
                                                        .size(11.5)
                                                        .color(theme.accent),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            self.active_tab = Tab::Grades;
                                            self.detail = None;
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                if self.courses.is_empty() {
                                    ui.label(
                                        RichText::new("No courses loaded yet.")
                                            .size(12.5)
                                            .color(theme.text_muted),
                                    );
                                } else {
                                    for (idx, course) in self.courses.iter().enumerate() {
                                        let label = if !course.title.is_empty() {
                                            course.title.as_str()
                                        } else {
                                            course.full_name.as_str()
                                        };
                                        ui.horizontal(|ui| {
                                            let row_resp = ui
                                                .add(
                                                    egui::Label::new(
                                                        RichText::new(label)
                                                            .size(12.5)
                                                            .color(theme.text_primary),
                                                    )
                                                    .truncate()
                                                    .sense(egui::Sense::click()),
                                                )
                                                .on_hover_cursor(CursorIcon::PointingHand);
                                            if row_resp.clicked() {
                                                open_course = Some(idx);
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let grade_str = course
                                                        .average
                                                        .map(|a| format!("{a:.1}%"))
                                                        .unwrap_or_else(|| "N/A".to_string());
                                                    ui.label(bold_text(
                                                        &grade_str,
                                                        12.5,
                                                        percent_color(course.average, theme),
                                                    ));
                                                },
                                            );
                                        });
                                        if idx + 1 < self.courses.len() {
                                            ui.add_space(2.0);
                                        }
                                    }
                                }
                            });
                            if let Some(idx) = open_course {
                                self.active_tab = Tab::Grades;
                                let cur_label = self
                                    .current_marking_period
                                    .as_deref()
                                    .map(|v| self.marking_period_label(v));
                                self.detail = Some(DetailState::new(&self.courses[idx], cur_label));
                            }
                            ui.add_space(10.0);
                        }
                        HomeWidgetKind::UpcomingSchedule => {
                            if !cfg.show_upcoming_schedule {
                                continue;
                            }
                            let today = today_local();
                            self.ensure_calendar_cache(today);
                            let mut open_calendar = false;
                            let upcoming: Vec<&CalendarEvent> = self
                                .cached_calendar
                                .as_ref()
                                .map(|(_, merged, _)| {
                                    merged
                                        .iter()
                                        .filter(|ev| ev.date >= today && !ev.done)
                                        .take(5)
                                        .collect()
                                })
                                .unwrap_or_default();

                            make_card(Margin::same(theme.card_padding)).show(ui, |ui| {
                                ui.set_width((avail_w - 24.0).max(120.0));
                                ui.horizontal(|ui| {
                                    ui.label(bold_text(
                                        "UPCOMING SCHEDULE",
                                        11.0,
                                        theme.text_muted,
                                    ));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new("View Calendar ›")
                                                        .size(11.5)
                                                        .color(theme.accent),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            open_calendar = true;
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                if upcoming.is_empty() {
                                    ui.label(
                                        RichText::new("No upcoming events or planner tasks.")
                                            .size(12.5)
                                            .color(theme.text_muted),
                                    );
                                } else {
                                    for ev in &upcoming {
                                        let pill_bg = match ev.source {
                                            CalendarSource::Planner => theme.calendar_planner,
                                            _ => theme.calendar_hac,
                                        };
                                        let display_title = match ev.source {
                                            CalendarSource::Planner => format!("* {}", ev.title),
                                            _ => ev.title.clone(),
                                        };
                                        ui.horizontal(|ui| {
                                            let date_txt = format!(
                                                "{} {}/{}",
                                                ev.date.weekday_short(),
                                                ev.date.month,
                                                ev.date.day
                                            );
                                            ui.label(
                                                RichText::new(date_txt)
                                                    .size(11.5)
                                                    .color(theme.text_muted),
                                            );
                                            let (dot_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(8.0, 8.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                dot_rect.center(),
                                                4.0,
                                                pill_bg,
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(display_title)
                                                        .size(12.5)
                                                        .color(theme.text_primary),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    }
                                }
                            });
                            if open_calendar {
                                self.active_tab = Tab::Planner;
                                self.planner_sub_tab = PlannerSubTab::Calendar;
                            }
                            ui.add_space(10.0);
                        }
                        HomeWidgetKind::CustomNote => {
                            if !cfg.show_custom_note || cfg.custom_note_text.trim().is_empty() {
                                continue;
                            }
                            let note_bg = if cfg.use_custom_colors {
                                cfg.note_bg_color.to_color32()
                            } else {
                                theme.bg_nav_active
                            };
                            let note_fg = if cfg.use_custom_colors {
                                cfg.note_text_color.to_color32()
                            } else {
                                contrast_text_for(note_bg)
                            };
                            let mut note_frame = Frame::NONE
                                .fill(note_bg)
                                .corner_radius(CornerRadius::same(theme.card_radius))
                                .inner_margin(Margin::same(theme.card_padding));
                            if theme.border_width > 0.0 {
                                note_frame = note_frame
                                    .stroke(Stroke::new(theme.border_width, theme.border));
                            }
                            note_frame.show(ui, |ui| {
                                ui.set_width((avail_w - 24.0).max(120.0));
                                ui.label(
                                    RichText::new(cfg.custom_note_text.trim())
                                        .size(13.0)
                                        .color(note_fg),
                                );
                            });
                            ui.add_space(10.0);
                        }
                        HomeWidgetKind::QuickShortcuts => {
                            if !cfg.show_quick_shortcuts {
                                continue;
                            }
                            let pending_hw = self.homework.iter().filter(|h| !h.done).count();
                            let mut shortcuts: Vec<(Tab, Option<PlannerSubTab>, &str, String)> =
                                Vec::new();
                            if cfg.shortcut_grades {
                                shortcuts.push((
                                    Tab::Grades,
                                    None,
                                    "Grades & What-If",
                                    format!(
                                        "View {} courses and test score changes",
                                        self.courses.len()
                                    ),
                                ));
                            }
                            if cfg.shortcut_gpa {
                                shortcuts.push((
                                    Tab::Gpa,
                                    None,
                                    "Estimated GPA",
                                    if gpa.past_counted > 0 {
                                        format!(
                                            "{} current + {} past classes • customize weights",
                                            gpa.current_counted, gpa.past_counted
                                        )
                                    } else {
                                        format!(
                                            "Based on {} graded courses • customize weights",
                                            gpa.counted
                                        )
                                    },
                                ));
                            }
                            if cfg.shortcut_planner {
                                shortcuts.push((
                                    Tab::Planner,
                                    Some(PlannerSubTab::Planner),
                                    "Homework Planner",
                                    format!("{pending_hw} upcoming tasks"),
                                ));
                            }
                            if cfg.shortcut_calendar {
                                shortcuts.push((
                                    Tab::Planner,
                                    Some(PlannerSubTab::Calendar),
                                    "Schedule Calendar",
                                    format!(
                                        "{} HAC calendar events synced",
                                        self.calendar_events.len()
                                    ),
                                ));
                            }
                            if cfg.shortcut_settings {
                                shortcuts.push((
                                    Tab::Settings,
                                    None,
                                    "Account & Settings",
                                    "District, theme editor, and shortcut info".to_string(),
                                ));
                            }

                            for (tab, sub_tab, title, subtitle) in shortcuts {
                                let bg_idx = ui.painter().add(egui::Shape::Noop);
                                let resp = Frame::NONE
                                    .corner_radius(CornerRadius::same(theme.card_radius))
                                    .inner_margin(Margin::symmetric(14, 12))
                                    .show(ui, |ui| {
                                        ui.set_width((ui.available_width() - 6.0).max(120.0));
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new("›")
                                                            .size(18.0)
                                                            .color(theme.text_muted),
                                                    );
                                                    ui.with_layout(
                                                        Layout::top_down(Align::LEFT),
                                                        |ui| {
                                                            ui.set_width(ui.available_width());
                                                            ui.label(bold_text(
                                                                title,
                                                                14.0,
                                                                theme.text_primary,
                                                            ));
                                                            ui.label(
                                                                RichText::new(&subtitle)
                                                                    .size(12.0)
                                                                    .color(theme.text_muted),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response;

                                let click = ui.interact(
                                    resp.rect,
                                    ui.id().with(("overview_link", title)),
                                    egui::Sense::click(),
                                );
                                let fill = if click.is_pointer_button_down_on() {
                                    card_active
                                } else if click.hovered() {
                                    card_hover
                                } else {
                                    card_bg
                                };
                                ui.painter().set(
                                    bg_idx,
                                    egui::Shape::rect_filled(
                                        resp.rect,
                                        CornerRadius::same(theme.card_radius),
                                        fill,
                                    ),
                                );
                                if theme.border_width > 0.0 {
                                    ui.painter().rect_stroke(
                                        resp.rect,
                                        CornerRadius::same(theme.card_radius),
                                        Stroke::new(theme.border_width, theme.divider),
                                        StrokeKind::Inside,
                                    );
                                }
                                if click.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                }
                                if click.clicked() {
                                    if let Some(sub) = sub_tab {
                                        self.planner_sub_tab = sub;
                                    }
                                    self.active_tab = tab;
                                }
                                ui.add_space(8.0);
                            }
                        }
                    }
                }
            });
    }

    fn draw_courses_screen(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &ThemePalette,
    ) {
        ui.horizontal(|ui| {
            ui.label(bold_text("Grades", 21.0, theme.text_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = accent_button(
                    ui,
                    if self.loading {
                        "Refreshing..."
                    } else {
                        "Refresh"
                    },
                    12.0,
                    None,
                    !self.loading,
                    theme,
                );
                if refresh.clicked() {
                    self.start_fetch(ctx, false);
                }
            });
        });

        ui.add_space(8.0);
        if let Some(clicked_mp) = self.draw_marking_period_bar(ui, theme) {
            self.select_marking_period(ctx, clicked_mp);
        }
        ui.add_space(6.0);

        if !self.courses_status.is_empty() {
            ui.label(
                RichText::new(&self.courses_status)
                    .size(12.5)
                    .color(theme.pct_f),
            );
            ui.add_space(6.0);
        }

        let active_mp = self.active_marking_period_value().map(str::to_string);
        let active_label = active_mp
            .as_deref()
            .map(|v| self.marking_period_label(v))
            .unwrap_or_else(|| "MP1".to_string());
        let is_mp_loading = active_mp.is_some() && self.mp_loading == active_mp;
        let displayed = self.displayed_courses();

        let mut clicked_idx = None;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if displayed.is_empty() {
                    let empty_msg = if is_mp_loading {
                        format!("Loading {active_label}...")
                    } else if self.loading {
                        "Loading classes...".to_string()
                    } else {
                        format!("No classes found for {active_label}.")
                    };
                    ui.add_space(6.0);
                    ui.label(RichText::new(empty_msg).size(13.0).color(theme.text_muted));
                    return;
                }

                let card_w = (ui.available_width() - 8.0).max(160.0);
                for (idx, course) in displayed.iter().enumerate() {
                    let title = if !course.title.is_empty() {
                        &course.title
                    } else if !course.full_name.is_empty() {
                        &course.full_name
                    } else {
                        "Unnamed course"
                    };

                    let bg_idx = ui.painter().add(egui::Shape::Noop);
                    let resp = Frame::NONE
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new((card_w - 28.0).max(120.0), 40.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    draw_grade_badge(ui, course.average, false, theme);
                                    ui.add_space(10.0);
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(bold_text(
                                                title,
                                                14.0,
                                                theme.text_primary,
                                            ))
                                            .truncate(),
                                        );
                                        if !course.code.is_empty() {
                                            ui.label(
                                                RichText::new(&course.code)
                                                    .size(12.0)
                                                    .color(theme.text_muted),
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
                    let fill = if card_resp.is_pointer_button_down_on() {
                        theme.bg_card_active
                    } else if card_resp.hovered() {
                        theme.bg_card_hover
                    } else {
                        theme.bg_card
                    };
                    ui.painter().set(
                        bg_idx,
                        egui::Shape::rect_filled(
                            resp.rect,
                            CornerRadius::same(theme.card_radius),
                            fill,
                        ),
                    );
                    if theme.border_width > 0.0 {
                        ui.painter().rect_stroke(
                            resp.rect,
                            CornerRadius::same(theme.card_radius),
                            Stroke::new(theme.border_width, theme.divider),
                            StrokeKind::Inside,
                        );
                    }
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
            let course = self.displayed_courses()[idx].clone();
            self.detail = Some(DetailState::new(&course, Some(active_label)));
        }
    }

    fn draw_marking_period_bar(&self, ui: &mut egui::Ui, theme: &ThemePalette) -> Option<String> {
        let count = self.marking_periods.len();
        if count == 0 {
            return None;
        }
        let active_value = self.active_marking_period_value();
        let outer_radius = if self.theme_mode == ThemeMode::Custom {
            theme.card_radius
        } else {
            12
        };
        let inner_radius = outer_radius.saturating_sub(2);
        let mut clicked: Option<String> = None;

        let mut frame = Frame::NONE
            .fill(theme.bg_card)
            .corner_radius(CornerRadius::same(outer_radius))
            .inner_margin(Margin::same(3));
        if theme.border_width > 0.0 {
            frame = frame.stroke(Stroke::new(theme.border_width, theme.divider));
        }

        frame.show(ui, |ui| {
            let total_w = ui.available_width().max(120.0);
            let gap = 3.0;
            let seg_w = ((total_w - gap * (count.saturating_sub(1) as f32)) / count as f32)
                .max(36.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for mp in &self.marking_periods {
                    let is_active = active_value == Some(mp.value.as_str());
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(seg_w, 28.0), egui::Sense::click());
                    if is_active {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(inner_radius),
                            theme.accent,
                        );
                    } else if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(inner_radius),
                            theme.bg_card_hover,
                        );
                    }
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let text_color = if is_active {
                        theme.accent_text
                    } else if resp.hovered() {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    };
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        &mp.label,
                        bold_font(12.5),
                        text_color,
                    );
                    if resp.clicked() && !is_active {
                        clicked = Some(mp.value.clone());
                    }
                }
            });
        });

        clicked
    }

    fn draw_detail_screen(&mut self, ui: &mut egui::Ui, theme: &ThemePalette) {
        let Some(detail) = self.detail.as_mut() else {
            return;
        };

        let back = accent_button(ui, "← Back", 12.5, None, true, theme);
        if back.clicked() {
            self.detail = None;
            return;
        }

        ui.add_space(6.0);

        let baseline = detail.baseline;
        let result = calc_grade(&detail.categories, &detail.items);
        let dirty = detail.is_dirty();

        let category_names: Vec<String> = if !detail.categories.is_empty() {
            detail.categories.iter().map(|c| c.name.clone()).collect()
        } else {
            let mut seen = HashSet::new();
            detail
                .items
                .iter()
                .filter(|i| !i.category.is_empty() && seen.insert(i.category.clone()))
                .map(|i| i.category.clone())
                .collect()
        };

        let mut remove_id: Option<u64> = None;
        let mut pending_dropdown: Option<(u64, Rect, String)> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(bold_text(&detail.heading, 20.0, theme.text_primary));
                if !detail.subtitle.is_empty() {
                    ui.label(RichText::new(&detail.subtitle).size(12.5).color(theme.text_muted));
                }

                ui.add_space(8.0);
                let total_w = (ui.available_width() - 6.0).max(180.0);
                ui.horizontal(|ui| {
                    let box_width = if detail.editing || dirty {
                        (total_w - 10.0) / 2.0
                    } else {
                        total_w
                    };

                    card_frame(theme, Margin::same(10)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((box_width - 20.0).max(80.0));
                            ui.label(RichText::new("CURRENT").size(11.0).color(theme.text_muted));
                            ui.add_space(6.0);
                            draw_grade_badge(ui, detail.average, true, theme);
                            if detail.editing || dirty {
                                ui.add_space(6.0);
                                ui.label(RichText::new(" ").size(11.5));
                            }
                        });
                    });

                    if detail.editing || dirty {
                        card_frame(theme, Margin::same(10)).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((box_width - 20.0).max(80.0));
                                ui.label(
                                    RichText::new("WHAT-IF").size(11.0).color(theme.text_muted),
                                );
                                ui.add_space(6.0);
                                draw_grade_badge(ui, result.total, true, theme);
                                ui.add_space(6.0);
                                let (delta_text, delta_color) = match (result.total, baseline) {
                                    (Some(r), Some(b)) if (r - b).abs() >= 0.05 => {
                                        let d = r - b;
                                        let sign = if d > 0.0 { "+" } else { "" };
                                        let col = if d > 0.0 { theme.pct_a } else { theme.pct_f };
                                        (format!("{sign}{d:.1}% vs current"), col)
                                    }
                                    _ => ("No change".to_string(), theme.text_muted),
                                };
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(delta_text).size(11.5).color(delta_color),
                                    );
                                });
                            });
                        });
                    }
                });

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let edit_label = if detail.editing { "Done" } else { "Edit grades" };
                    if accent_button(ui, edit_label, 12.5, None, true, theme).clicked() {
                        detail.editing = !detail.editing;
                        if !detail.editing {
                            detail.open_cat_dropdown = None;
                        }
                    }

                    if detail.editing {
                        if secondary_button(ui, "+ Add assignment", 12.5, true, None, theme)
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
                            detail.focus_item_id = Some(id);
                            detail.open_cat_dropdown = None;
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

                        if secondary_button(ui, "Reset", 12.5, true, None, theme).clicked() {
                            detail.items.retain(|i| !i.added);
                            for item in &mut detail.items {
                                item.earned = item.original;
                                detail
                                    .earned_inputs
                                    .insert(item.id, item.earned.map(fmt_num).unwrap_or_default());
                            }
                            detail.open_cat_dropdown = None;
                        }
                    }
                });

                if detail.editing || dirty {
                    ui.add_space(4.0);
                    let mut note = "Estimate only. Your teacher may round, drop scores, or weight things differently.".to_string();
                    if let (Some(b), Some(avg)) = (baseline, detail.average)
                        && (b - avg).abs() > 0.15
                    {
                        note.push_str(&format!(
                            " My calculation of your current grade ({b:.1}%) differs from HAC's ({avg:.1}%), so treat the result as approximate."
                        ));
                    }
                    ui.label(RichText::new(note).size(11.0).color(theme.text_muted));
                }

                ui.add_space(8.0);
                ui.label(RichText::new("CATEGORIES").size(11.5).color(theme.text_muted));
                ui.add_space(4.0);

                let mut groups: Vec<(String, String, Option<&Category>)> = detail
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
                            .color(theme.text_muted),
                    );
                    return;
                }

                let row_w = (ui.available_width() - 8.0).max(200.0);

                for (key, name, cat_opt) in &groups {
                    let is_open = detail.open_categories.contains(key);

                    let computed = result.cat_results.get(key).copied().flatten();
                    let hac_pct = cat_opt.and_then(|c| c.percent);
                    let display_pct = if dirty || hac_pct.is_none() {
                        computed
                    } else {
                        hac_pct
                    };

                    let hdr_bg_idx = ui.painter().add(egui::Shape::Noop);
                    let header_resp = ui
                        .allocate_ui_with_layout(
                            Vec2::new(row_w, 34.0),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                ui.add_space(4.0);
                                let pct_text = display_pct
                                    .map(|v| format!("{}%", fmt_num(v)))
                                    .unwrap_or_else(|| "N/A".to_string());
                                ui.add_sized(
                                    [54.0, 24.0],
                                    egui::Label::new(bold_text(
                                        &pct_text,
                                        13.0,
                                        percent_color(display_pct, theme),
                                    )),
                                );

                                if let Some(pts) = result.by_cat.get(key)
                                    && pts.possible > 0.0
                                {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} / {}",
                                            fmt_num(pts.earned),
                                            fmt_num(pts.possible)
                                        ))
                                        .size(12.0)
                                        .color(theme.text_muted),
                                    );
                                }

                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add_space(4.0);
                                    let (tri_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(14.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    draw_triangle(
                                        ui.painter(),
                                        tri_rect.center(),
                                        4.0,
                                        is_open,
                                        theme.text_muted,
                                    );
                                    let wt_suffix = cat_opt
                                        .and_then(|c| c.weight)
                                        .map(|w| format!(" ({w}%)"))
                                        .unwrap_or_default();
                                    ui.add(
                                        egui::Label::new(bold_text(
                                            name,
                                            13.0,
                                            theme.text_primary,
                                        ))
                                        .truncate(),
                                    );
                                    if !wt_suffix.is_empty() {
                                        ui.label(
                                            RichText::new(wt_suffix)
                                                .size(12.0)
                                                .color(theme.text_muted),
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
                    if click_resp.is_pointer_button_down_on() {
                        ui.painter().set(
                            hdr_bg_idx,
                            egui::Shape::rect_filled(
                                header_resp.rect,
                                CornerRadius::same(6),
                                theme.bg_row_active,
                            ),
                        );
                    } else if click_resp.hovered() {
                        ui.painter().set(
                            hdr_bg_idx,
                            egui::Shape::rect_filled(
                                header_resp.rect,
                                CornerRadius::same(6),
                                theme.bg_row_hover,
                            ),
                        );
                    }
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
                        let matching_indices: Vec<usize> = detail
                            .items
                            .iter()
                            .enumerate()
                            .filter_map(|(idx, it)| (norm(&it.category) == *key).then_some(idx))
                            .collect();

                        ui.indent(key, |ui| {
                            let inner_w = (row_w - 16.0).max(180.0);
                            if matching_indices.is_empty() {
                                ui.label(
                                    RichText::new("No assignments in this category.")
                                        .size(12.0)
                                        .color(theme.text_muted),
                                );
                            }

                            for (pos, &item_idx) in matching_indices.iter().enumerate() {
                                let item = &mut detail.items[item_idx];
                                let is_last = pos + 1 == matching_indices.len();

                                if detail.editing {
                                    if item.added {
                                        let right_w = 148.0_f32;
                                        let gap = 10.0_f32;
                                        let left_w = (inner_w - right_w - gap).max(110.0);

                                        ui.add_space(6.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(inner_w, 64.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = gap;
                                                ui.vertical(|ui| {
                                                    ui.set_width(left_w);
                                                    ui.spacing_mut().item_spacing.y = 6.0;
                                                    compact_text_input(
                                                        ui,
                                                        ("wi_name", item.id),
                                                        &mut item.name,
                                                        "Assignment name",
                                                        left_w,
                                                        28.0,
                                                        false,
                                                        None,
                                                        theme,
                                                    );

                                                    if !category_names.is_empty() {
                                                        let dd_open = detail.open_cat_dropdown
                                                            == Some(item.id);
                                                        let (dd_rect, dd_resp) = ui
                                                            .allocate_exact_size(
                                                                Vec2::new(left_w, 28.0),
                                                                egui::Sense::click(),
                                                            );
                                                        let dd_fill = if dd_resp.hovered()
                                                            && !dd_open
                                                        {
                                                            theme.bg_input_hover
                                                        } else {
                                                            theme.bg_input
                                                        };
                                                        let dd_border = if dd_open {
                                                            theme.accent
                                                        } else if dd_resp.hovered() {
                                                            theme.border_hover
                                                        } else {
                                                            theme.border
                                                        };
                                                        ui.painter().rect_filled(
                                                            dd_rect,
                                                            CornerRadius::same(6),
                                                            dd_fill,
                                                        );
                                                        ui.painter().rect_stroke(
                                                            dd_rect,
                                                            CornerRadius::same(6),
                                                            Stroke::new(1.0_f32, dd_border),
                                                            StrokeKind::Inside,
                                                        );
                                                        let cat_galley = ui.painter().layout(
                                                            item.category.clone(),
                                                            FontId::proportional(12.5),
                                                            theme.text_primary,
                                                            (left_w - 28.0).max(40.0),
                                                        );
                                                        ui.painter().galley(
                                                            Pos2::new(
                                                                dd_rect.left() + 8.0,
                                                                dd_rect.center().y
                                                                    - cat_galley.size().y * 0.5,
                                                            ),
                                                            cat_galley,
                                                            theme.text_primary,
                                                        );
                                                        draw_chevron_down(
                                                            ui.painter(),
                                                            Pos2::new(
                                                                dd_rect.right() - 12.0,
                                                                dd_rect.center().y,
                                                            ),
                                                            3.5,
                                                            theme.text_primary,
                                                        );
                                                        if dd_resp.hovered() {
                                                            ui.ctx().set_cursor_icon(
                                                                CursorIcon::PointingHand,
                                                            );
                                                        }
                                                        if dd_resp.clicked() {
                                                            detail.open_cat_dropdown = if dd_open {
                                                                None
                                                            } else {
                                                                Some(item.id)
                                                            };
                                                        }
                                                        if detail.open_cat_dropdown == Some(item.id)
                                                        {
                                                            pending_dropdown = Some((
                                                                item.id,
                                                                dd_rect,
                                                                item.category.clone(),
                                                            ));
                                                        }
                                                    }
                                                });

                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    let e_buf = detail
                                                        .earned_inputs
                                                        .entry(item.id)
                                                        .or_default();
                                                    let e_border = if item.is_changed() {
                                                        Some(theme.changed_border)
                                                    } else {
                                                        None
                                                    };
                                                    let e_resp = compact_text_input(
                                                        ui,
                                                        ("wi_earned", item.id),
                                                        e_buf,
                                                        "Score",
                                                        54.0,
                                                        28.0,
                                                        true,
                                                        e_border,
                                                        theme,
                                                    );
                                                    if detail.focus_item_id == Some(item.id) {
                                                        e_resp.request_focus();
                                                        detail.focus_item_id = None;
                                                    }
                                                    if e_resp.changed() {
                                                        item.earned =
                                                            e_buf.trim().parse::<f64>().ok();
                                                    }

                                                    ui.label(bold_text(
                                                        "/",
                                                        13.0,
                                                        theme.text_primary,
                                                    ));

                                                    let p_buf = detail
                                                        .possible_inputs
                                                        .entry(item.id)
                                                        .or_default();
                                                    let p_resp = compact_text_input(
                                                        ui,
                                                        ("wi_possible", item.id),
                                                        p_buf,
                                                        "Total",
                                                        50.0,
                                                        28.0,
                                                        true,
                                                        None,
                                                        theme,
                                                    );
                                                    if p_resp.changed() {
                                                        item.possible =
                                                            p_buf.trim().parse::<f64>().ok();
                                                    }

                                                    if ghost_icon_button(
                                                        ui,
                                                        "×",
                                                        16.0,
                                                        theme.pct_f,
                                                        theme.danger_hover,
                                                        Vec2::new(22.0, 24.0),
                                                    )
                                                    .on_hover_text("Remove")
                                                    .clicked()
                                                    {
                                                        remove_id = Some(item.id);
                                                    }
                                                });
                                            },
                                        );
                                        ui.add_space(6.0);
                                    } else {
                                        ui.add_space(4.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(inner_w, 40.0),
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let p_str = item
                                                    .possible
                                                    .map(fmt_num)
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(bold_text(
                                                    &p_str,
                                                    13.0,
                                                    theme.text_primary,
                                                ));
                                                ui.label(bold_text(
                                                    "/",
                                                    13.0,
                                                    theme.text_primary,
                                                ));

                                                let e_buf = detail
                                                    .earned_inputs
                                                    .entry(item.id)
                                                    .or_default();
                                                let e_border = if item.is_changed() {
                                                    Some(theme.changed_border)
                                                } else {
                                                    None
                                                };
                                                let e_resp = compact_text_input(
                                                    ui,
                                                    ("wi_earned", item.id),
                                                    e_buf,
                                                    "Score",
                                                    54.0,
                                                    28.0,
                                                    true,
                                                    e_border,
                                                    theme,
                                                );
                                                if e_resp.changed() {
                                                    item.earned = e_buf.trim().parse::<f64>().ok();
                                                }

                                                ui.with_layout(
                                                    Layout::top_down(Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&item.name)
                                                                    .size(13.0)
                                                                    .color(theme.text_primary),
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
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(meta)
                                                                        .size(11.0)
                                                                        .color(theme.text_muted),
                                                                )
                                                                .truncate(),
                                                            );
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                        ui.add_space(4.0);
                                    }
                                } else {
                                    ui.add_space(4.0);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(inner_w, 34.0),
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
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
                                            let mut rt = bold_text(
                                                &score_label,
                                                13.0,
                                                percent_color(pct, theme),
                                            );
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
                                                            .color(theme.text_primary),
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
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(parts.join(" | "))
                                                                .size(11.0)
                                                                .color(theme.text_muted),
                                                        )
                                                        .truncate(),
                                                    );
                                                }
                                            });
                                        },
                                    );
                                    ui.add_space(4.0);
                                }

                                if !is_last {
                                    draw_divider(ui, inner_w, theme.divider);
                                }
                            }
                        });
                    }
                    draw_divider(ui, row_w, theme.divider);
                }
            });

        if let Some((item_id, trigger_rect, current_cat)) = pending_dropdown {
            let popup_w = trigger_rect.width().max(130.0);
            let popup_pos = Pos2::new(trigger_rect.left(), trigger_rect.bottom() + 2.0);
            let mut chosen_cat: Option<String> = None;

            let area_resp = egui::Area::new(ui.id().with(("cat_dd_popup", item_id)))
                .order(egui::Order::Foreground)
                .fixed_pos(popup_pos)
                .constrain(true)
                .show(ui.ctx(), |ui| {
                    Frame::NONE
                        .fill(theme.bg_popup)
                        .stroke(Stroke::new(1.0_f32, theme.border))
                        .corner_radius(CornerRadius::same(4))
                        .shadow(Shadow {
                            offset: [0, 4],
                            blur: 10,
                            spread: 0,
                            color: Color32::from_black_alpha(if theme.is_dark { 100 } else { 35 }),
                        })
                        .inner_margin(Margin::same(0))
                        .show(ui, |ui| {
                            ui.set_width(popup_w);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for cat_name in &category_names {
                                let selected = norm(cat_name) == norm(&current_cat);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(popup_w, 28.0),
                                    egui::Sense::click(),
                                );
                                let fill = if selected {
                                    if resp.hovered() {
                                        theme.accent_hover
                                    } else {
                                        theme.accent
                                    }
                                } else if resp.hovered() {
                                    theme.bg_card_hover
                                } else {
                                    Color32::TRANSPARENT
                                };
                                let fg = if selected {
                                    theme.accent_text
                                } else {
                                    theme.text_primary
                                };
                                ui.painter().rect_filled(rect, CornerRadius::same(0), fill);
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                }
                                let galley = ui.painter().layout(
                                    cat_name.clone(),
                                    FontId::proportional(13.0),
                                    fg,
                                    (popup_w - 16.0).max(40.0),
                                );
                                ui.painter().galley(
                                    Pos2::new(
                                        rect.left() + 8.0,
                                        rect.center().y - galley.size().y * 0.5,
                                    ),
                                    galley,
                                    fg,
                                );
                                if resp.clicked() {
                                    chosen_cat = Some(cat_name.clone());
                                }
                            }
                        });
                });

            if let Some(new_cat) = chosen_cat {
                if let Some(item) = detail.items.iter_mut().find(|i| i.id == item_id) {
                    item.category = new_cat.clone();
                }
                detail.open_categories.insert(norm(&new_cat));
                detail.last_key = norm(&new_cat);
                detail.focus_item_id = Some(item_id);
                detail.open_cat_dropdown = None;
            } else if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                detail.open_cat_dropdown = None;
            } else if ui.ctx().input(|i| i.pointer.primary_pressed()) {
                let pointer_pos = ui.ctx().input(|i| i.pointer.interact_pos());
                let inside_popup = pointer_pos.is_some_and(|p| area_resp.response.rect.contains(p));
                let inside_trigger = pointer_pos.is_some_and(|p| trigger_rect.contains(p));
                if !inside_popup && !inside_trigger {
                    detail.open_cat_dropdown = None;
                }
            }
        }

        if let Some(id) = remove_id {
            detail.items.retain(|i| i.id != id);
            detail.earned_inputs.remove(&id);
            detail.possible_inputs.remove(&id);
            if detail.open_cat_dropdown == Some(id) {
                detail.open_cat_dropdown = None;
            }
        }
    }

    fn draw_gpa_tab(&mut self, ui: &mut egui::Ui, theme: &ThemePalette) {
        if self.show_past_credits {
            self.draw_past_credits_screen(ui, theme);
            return;
        }

        ui.label(bold_text("Estimated GPA", 21.0, theme.text_primary));
        ui.label(
            RichText::new("Defaults to Regular (+0.0) • Click any class to adjust weight")
                .size(12.5)
                .color(theme.text_muted),
        );
        ui.add_space(10.0);

        let gpa = calc_gpa(&self.courses, &self.transcript.courses, &self.course_tiers);
        let avail_w = (ui.available_width() - 6.0).max(180.0);
        let box_w = (avail_w - 10.0) / 2.0;

        let bg_idx = ui.painter().add(egui::Shape::Noop);
        let past_resp = Frame::NONE
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width((avail_w - 24.0).max(120.0));
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("›").size(18.0).color(theme.text_muted));
                        ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("PAST CREDITS")
                                    .size(11.0)
                                    .color(theme.text_muted),
                            );
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.label(bold_text(
                                    &format!("{} credits", fmt_num(self.transcript.total_credits)),
                                    17.0,
                                    theme.text_primary,
                                ));
                                let credited = self.transcript.credited_course_count();
                                let sub = if credited > 0 {
                                    let noun = if credited == 1 { "class" } else { "classes" };
                                    format!("• {credited} credited {noun} • View breakdown")
                                } else if !self.transcript.courses.is_empty() {
                                    format!(
                                        "• {} classes (0 cr) • View breakdown",
                                        self.transcript.courses.len()
                                    )
                                } else {
                                    "• No transcript credits loaded".to_string()
                                };
                                ui.label(RichText::new(sub).size(12.0).color(theme.text_muted));
                            });
                        });
                    });
                });
            })
            .response;

        let past_click = ui.interact(
            past_resp.rect,
            ui.id().with("past_credits_bar"),
            egui::Sense::click(),
        );
        let past_fill = if past_click.is_pointer_button_down_on() {
            theme.bg_card_active
        } else if past_click.hovered() {
            theme.bg_card_hover
        } else {
            theme.bg_card
        };
        ui.painter().set(
            bg_idx,
            egui::Shape::rect_filled(
                past_resp.rect,
                CornerRadius::same(theme.card_radius),
                past_fill,
            ),
        );
        if theme.border_width > 0.0 {
            ui.painter().rect_stroke(
                past_resp.rect,
                CornerRadius::same(theme.card_radius),
                Stroke::new(theme.border_width, theme.divider),
                StrokeKind::Inside,
            );
        }
        if past_click.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if past_click.clicked() {
            self.show_past_credits = true;
        }

        if !self.transcript.gpa_entries.is_empty() {
            ui.add_space(8.0);
            card_frame(theme, Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width((avail_w - 24.0).max(120.0));
                ui.label(
                    RichText::new("TRANSCRIPT GPA (HAC)")
                        .size(11.0)
                        .color(theme.text_muted),
                );
                ui.add_space(4.0);
                for entry in &self.transcript.gpa_entries {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&entry.label)
                                .size(12.5)
                                .color(theme.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(bold_text(&entry.value, 13.0, theme.text_primary));
                        });
                    });
                }
            });
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            card_frame(theme, Margin::same(12)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((box_w - 24.0).max(80.0));
                    ui.label(
                        RichText::new("UNWEIGHTED (4.0)")
                            .size(11.0)
                            .color(theme.text_muted),
                    );
                    ui.add_space(4.0);
                    let val = gpa
                        .unweighted
                        .or(self.transcript.official_unweighted_gpa)
                        .map(|v| format!("{v:.3}"))
                        .unwrap_or_else(|| "N/A".to_string());
                    ui.label(bold_text(&val, 22.0, theme.pct_a));
                });
            });
            card_frame(theme, Margin::same(12)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((box_w - 24.0).max(80.0));
                    ui.label(RichText::new("WEIGHTED").size(11.0).color(theme.text_muted));
                    ui.add_space(4.0);
                    let val = gpa
                        .weighted
                        .or(self.transcript.official_weighted_gpa)
                        .map(|v| format!("{v:.3}"))
                        .unwrap_or_else(|| "N/A".to_string());
                    ui.label(bold_text(&val, 22.0, theme.pct_b));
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
                        .unwrap_or(CourseTier::Regular);

                    card_frame(theme, Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new((row_w - 24.0).max(120.0), 38.0),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                if secondary_button(ui, tier.label(), 11.5, false, None, theme)
                                    .clicked()
                                {
                                    let next = tier.next();
                                    if next == CourseTier::Regular {
                                        self.course_tiers.remove(&key);
                                    } else {
                                        self.course_tiers.insert(key, next);
                                    }
                                }
                                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(bold_text(
                                            title,
                                            13.0,
                                            theme.text_primary,
                                        ))
                                        .truncate(),
                                    );
                                    let avg = course
                                        .average
                                        .map(|a| format!("{a:.1}%"))
                                        .unwrap_or_else(|| "N/A".to_string());
                                    ui.label(RichText::new(avg).size(12.0).color(theme.text_muted));
                                });
                            },
                        );
                    });
                    ui.add_space(6.0);
                }
            });
    }

    fn draw_past_credits_screen(&mut self, ui: &mut egui::Ui, theme: &ThemePalette) {
        if accent_button(ui, "← Back", 12.5, None, true, theme).clicked() {
            self.show_past_credits = false;
            return;
        }

        ui.add_space(6.0);
        ui.label(bold_text("Past Credits", 20.0, theme.text_primary));
        let credited_count = self.transcript.credited_course_count();
        let zero_count = self.transcript.courses.len().saturating_sub(credited_count);
        let subtitle = if self.transcript.courses.is_empty() {
            "No past transcript credits loaded".to_string()
        } else if credited_count > 0 {
            let noun = if credited_count == 1 {
                "class"
            } else {
                "classes"
            };
            format!(
                "{} credits across {} credited {} • Defaults to Regular (+0.0)",
                fmt_num(self.transcript.total_credits),
                credited_count,
                noun
            )
        } else {
            format!(
                "0 earned credits across {} transcript classes",
                self.transcript.courses.len()
            )
        };
        ui.label(RichText::new(subtitle).size(12.0).color(theme.text_muted));

        if zero_count > 0 {
            ui.add_space(6.0);
            let toggle_label = if self.show_zero_credit_courses {
                format!("Hide 0-credit classes ({zero_count})")
            } else {
                format!("Show 0-credit classes ({zero_count})")
            };
            if secondary_button(ui, &toggle_label, 11.5, false, None, theme).clicked() {
                self.show_zero_credit_courses = !self.show_zero_credit_courses;
            }
        }
        ui.add_space(10.0);

        if self.transcript.courses.is_empty() && self.transcript.gpa_entries.is_empty() {
            card_frame(theme, Margin::same(14)).show(ui, |ui| {
                ui.set_width((ui.available_width() - 6.0).max(160.0));
                ui.label(
                    RichText::new(
                        "No past transcript credits were found on your HAC Transcript page.",
                    )
                    .size(13.0)
                    .color(theme.text_muted),
                );
            });
            return;
        }

        let mut groups: Vec<(String, f64, Vec<usize>)> = Vec::new();
        let mut group_idx_by_key: HashMap<String, usize> = HashMap::new();
        for (idx, tc) in self.transcript.courses.iter().enumerate() {
            let has_credit = tc.credits.is_finite() && tc.credits > 0.0;
            if !has_credit && !self.show_zero_credit_courses {
                continue;
            }
            let header = match (tc.year.trim().is_empty(), tc.grade_level.trim().is_empty()) {
                (false, false) => format!("{} • Grade {}", tc.year.trim(), tc.grade_level.trim()),
                (false, true) => tc.year.trim().to_string(),
                (true, false) => format!("Grade {}", tc.grade_level.trim()),
                (true, true) => "Past Courses".to_string(),
            };
            if let Some(&g_idx) = group_idx_by_key.get(&header) {
                groups[g_idx].1 += tc.credits;
                groups[g_idx].2.push(idx);
            } else {
                let g_idx = groups.len();
                group_idx_by_key.insert(header.clone(), g_idx);
                groups.push((header, tc.credits, vec![idx]));
            }
        }

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_w = (ui.available_width() - 8.0).max(160.0);

                if !self.transcript.gpa_entries.is_empty() {
                    card_frame(theme, Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.set_width((row_w - 24.0).max(120.0));
                        ui.label(
                            RichText::new("TRANSCRIPT GPA (HAC)")
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                        ui.add_space(4.0);
                        for entry in &self.transcript.gpa_entries {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&entry.label)
                                        .size(12.5)
                                        .color(theme.text_secondary),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(bold_text(&entry.value, 13.0, theme.text_primary));
                                });
                            });
                        }
                    });
                    ui.add_space(10.0);
                }

                if groups.is_empty() {
                    card_frame(theme, Margin::same(14)).show(ui, |ui| {
                        ui.set_width((row_w - 28.0).max(120.0));
                        ui.label(
                            RichText::new(
                                "No earned-credit classes are on your transcript yet. Use \"Show 0-credit classes\" above to view uncredited rows.",
                            )
                            .size(12.5)
                            .color(theme.text_muted),
                        );
                    });
                    return;
                }

                for (header, group_credits, indices) in groups {
                    ui.horizontal(|ui| {
                        ui.label(bold_text(&header, 13.0, theme.text_secondary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} credits", fmt_num(group_credits)))
                                    .size(12.0)
                                    .color(theme.text_muted),
                            );
                        });
                    });
                    ui.add_space(4.0);

                    for idx in indices {
                        let tc = &self.transcript.courses[idx];
                        let has_credit = tc.credits.is_finite() && tc.credits > 0.0;
                        let key = tc.tier_key();
                        let tier = self
                            .course_tiers
                            .get(&key)
                            .copied()
                            .unwrap_or(CourseTier::Regular);

                        card_frame(theme, Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new((row_w - 24.0).max(120.0), 38.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if has_credit && !tc.grades.is_empty() {
                                        if secondary_button(ui, tier.label(), 11.5, false, None, theme)
                                            .clicked()
                                        {
                                            let next = tier.next();
                                            if next == CourseTier::Regular {
                                                self.course_tiers.remove(&key);
                                            } else {
                                                self.course_tiers.insert(key, next);
                                            }
                                        }
                                    } else {
                                        let badge = if has_credit {
                                            "Pass / Non-GPA"
                                        } else {
                                            "No credit"
                                        };
                                        ui.label(
                                            RichText::new(badge)
                                                .size(11.5)
                                                .color(theme.text_muted),
                                        );
                                    }
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(bold_text(
                                                &tc.title,
                                                13.0,
                                                theme.text_primary,
                                            ))
                                            .truncate(),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            let cr_color = if has_credit {
                                                theme.pct_b
                                            } else {
                                                theme.text_muted
                                            };
                                            ui.label(bold_text(
                                                &format!("{} cr", fmt_num(tc.credits)),
                                                11.5,
                                                cr_color,
                                            ));
                                            let mut extra = Vec::new();
                                            if !tc.grade_labels.is_empty() {
                                                extra.push(tc.grade_labels.join(", "));
                                            }
                                            if !tc.code.is_empty() {
                                                extra.push(tc.code.clone());
                                            }
                                            if !extra.is_empty() {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!(
                                                            "• {}",
                                                            extra.join(" • ")
                                                        ))
                                                        .size(11.5)
                                                        .color(theme.text_muted),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                        });
                                    });
                                },
                            );
                        });
                        ui.add_space(6.0);
                    }
                    ui.add_space(6.0);
                }
            });
    }

    fn draw_planner_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &ThemePalette) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let (title, sub) = match self.planner_sub_tab {
                    PlannerSubTab::Planner => ("Planner", "Track homework, tests, and reminders"),
                    PlannerSubTab::Calendar => {
                        ("Calendar", "HAC schedule, due dates & * Planner tasks")
                    }
                };
                ui.label(bold_text(title, 21.0, theme.text_primary));
                ui.label(RichText::new(sub).size(12.0).color(theme.text_muted));
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let cal_active = self.planner_sub_tab == PlannerSubTab::Calendar;
                let cal_clicked = if cal_active {
                    accent_button(ui, "Calendar", 12.0, None, true, theme).clicked()
                } else {
                    secondary_button(ui, "Calendar", 12.0, true, None, theme).clicked()
                };
                if cal_clicked {
                    self.planner_sub_tab = PlannerSubTab::Calendar;
                }

                let plan_active = self.planner_sub_tab == PlannerSubTab::Planner;
                let plan_clicked = if plan_active {
                    accent_button(ui, "Planner", 12.0, None, true, theme).clicked()
                } else {
                    secondary_button(ui, "Planner", 12.0, true, None, theme).clicked()
                };
                if plan_clicked {
                    self.planner_sub_tab = PlannerSubTab::Planner;
                }
            });
        });
        ui.add_space(10.0);

        if self.planner_sub_tab == PlannerSubTab::Calendar {
            self.draw_calendar_view(ui, ctx, theme);
            return;
        }

        card_frame(theme, Margin::same(theme.card_padding)).show(ui, |ui| {
            styled_text_input(
                ui,
                &mut self.new_hw_title,
                "Assignment or test title...",
                false,
                theme,
            );
            ui.add_space(6.0);
            let half = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).max(80.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui(Vec2::new(half, 0.0), |ui| {
                    styled_text_input(ui, &mut self.new_hw_course, "Course", false, theme);
                });
                ui.allocate_ui(Vec2::new(half, 0.0), |ui| {
                    styled_text_input(
                        ui,
                        &mut self.new_hw_due,
                        "Due (e.g. Fri or 12/10)",
                        false,
                        theme,
                    );
                });
            });
            ui.add_space(8.0);
            let add_clicked = accent_button(
                ui,
                "+ Add Homework",
                13.0,
                Some(Vec2::new(ui.available_width(), 36.0)),
                true,
                theme,
            )
            .clicked();
            let clean_title = self
                .new_hw_title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if add_clicked && !clean_title.is_empty() {
                let id = self.next_hw_id;
                self.next_hw_id += 1;
                self.homework.insert(
                    0,
                    HomeworkItem {
                        id,
                        title: clean_title,
                        course: self
                            .new_hw_course
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                        due_date: self
                            .new_hw_due
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                        done: false,
                    },
                );
                self.new_hw_title.clear();
                self.new_hw_course.clear();
                self.new_hw_due.clear();
                self.calendar_dirty = true;
            }
        });

        ui.add_space(10.0);
        let mut remove_id: Option<u64> = None;
        let mut hw_toggled = false;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_w = (ui.available_width() - 8.0).max(160.0);
                if self.homework.is_empty() {
                    ui.label(
                        RichText::new("No homework added yet.")
                            .size(13.0)
                            .color(theme.text_muted),
                    );
                }
                for item in &mut self.homework {
                    let display_title = {
                        let cleaned = item.title.split_whitespace().collect::<Vec<_>>().join(" ");
                        if cleaned.is_empty() {
                            "(Untitled task)".to_string()
                        } else {
                            cleaned
                        }
                    };
                    card_frame(theme, Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.set_width((row_w - 24.0).max(120.0));
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut item.done, "").changed() {
                                hw_toggled = true;
                            }
                            let text_w = (ui.available_width() - 32.0).max(80.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(text_w, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    let mut rt = RichText::new(display_title).size(13.5).color(
                                        if item.done {
                                            theme.text_muted
                                        } else {
                                            theme.text_primary
                                        },
                                    );
                                    if item.done {
                                        rt = rt.strikethrough();
                                    }
                                    ui.add(egui::Label::new(rt).wrap());
                                    let meta = [item.course.as_str(), item.due_date.as_str()]
                                        .into_iter()
                                        .map(|s| s.trim())
                                        .filter(|s| !s.is_empty())
                                        .collect::<Vec<_>>()
                                        .join(" • ");
                                    if !meta.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(meta)
                                                    .size(11.5)
                                                    .color(theme.text_muted),
                                            )
                                            .wrap(),
                                        );
                                    }
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ghost_icon_button(
                                    ui,
                                    "×",
                                    16.0,
                                    theme.pct_f,
                                    theme.danger_hover,
                                    Vec2::new(24.0, 24.0),
                                )
                                .clicked()
                                {
                                    remove_id = Some(item.id);
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
            });

        if hw_toggled {
            self.calendar_dirty = true;
        }
        if let Some(id) = remove_id {
            self.homework.retain(|h| h.id != id);
            self.calendar_dirty = true;
        }
    }

    fn draw_calendar_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &ThemePalette) {
        let today = today_local();

        // Month navigation + Refresh bar
        ui.horizontal(|ui| {
            if secondary_button(ui, "‹", 13.0, true, Some(Vec2::new(30.0, 28.0)), theme).clicked()
            {
                let (y, m) = SimpleDate::prev_month(self.calendar_year, self.calendar_month);
                self.calendar_year = y;
                self.calendar_month = m;
            }
            ui.label(bold_text(
                &format!(
                    "{} {}",
                    SimpleDate::month_name(self.calendar_month),
                    self.calendar_year
                ),
                15.0,
                theme.text_primary,
            ));
            if secondary_button(ui, "›", 13.0, true, Some(Vec2::new(30.0, 28.0)), theme).clicked()
            {
                let (y, m) = SimpleDate::next_month(self.calendar_year, self.calendar_month);
                self.calendar_year = y;
                self.calendar_month = m;
            }
            if secondary_button(ui, "Today", 11.5, false, None, theme).clicked() {
                self.calendar_year = today.year;
                self.calendar_month = today.month;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = accent_button(
                    ui,
                    if self.loading {
                        "Refreshing..."
                    } else {
                        "Refresh"
                    },
                    11.5,
                    None,
                    !self.loading,
                    theme,
                );
                if refresh.clicked() {
                    self.start_fetch(ctx, false);
                }
            });
        });

        ui.add_space(6.0);

        // Filter & legend row
        ui.horizontal_wrapped(|ui| {
            for (filter, label) in [
                (CalendarFilter::All, "All"),
                (CalendarFilter::HacOnly, "HAC"),
                (CalendarFilter::PlannerOnly, "* Planner"),
            ] {
                let active = self.calendar_filter == filter;
                let clicked = if active {
                    accent_button(ui, label, 11.0, None, true, theme).clicked()
                } else {
                    secondary_button(ui, label, 11.0, false, None, theme).clicked()
                };
                if clicked {
                    self.calendar_filter = filter;
                }
            }
            let empty_label = if self.calendar_show_empty_days {
                "Empty Days: On"
            } else {
                "Empty Days: Off"
            };
            if secondary_button(ui, empty_label, 11.0, false, None, theme).clicked() {
                self.calendar_show_empty_days = !self.calendar_show_empty_days;
            }
        });

        ui.add_space(6.0);

        self.ensure_calendar_cache(today);
        let (_, merged, unscheduled_ids) = self
            .cached_calendar
            .as_ref()
            .expect("calendar cache initialized");

        let mut by_day: HashMap<u8, Vec<&CalendarEvent>> = HashMap::new();
        for ev in merged {
            let keep = match self.calendar_filter {
                CalendarFilter::All => true,
                CalendarFilter::HacOnly => ev.source != CalendarSource::Planner,
                CalendarFilter::PlannerOnly => ev.source == CalendarSource::Planner,
            };
            if keep && ev.date.year == self.calendar_year && ev.date.month == self.calendar_month {
                by_day.entry(ev.date.day).or_default().push(ev);
            }
        }

        let days_in_month = SimpleDate::days_in_month(self.calendar_year, self.calendar_month);
        let mut toggle_hw_id: Option<u64> = None;
        let mut open_course_idx: Option<usize> = None;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut rendered_any_day = false;
                let avail_w = (ui.available_width() - 6.0).max(160.0);

                for day in 1..=days_in_month {
                    let Some(date) = SimpleDate::new(self.calendar_year, self.calendar_month, day)
                    else {
                        continue;
                    };
                    let is_today = date == today;
                    let day_events = by_day.get(&day).map(Vec::as_slice).unwrap_or(&[]);

                    if day_events.is_empty() && !self.calendar_show_empty_days && !is_today {
                        continue;
                    }
                    rendered_any_day = true;

                    ui.horizontal_top(|ui| {
                        // Left date column (Google Calendar style)
                        ui.allocate_ui_with_layout(
                            Vec2::new(44.0, 44.0),
                            Layout::top_down(Align::Center),
                            |ui| {
                                ui.label(
                                    RichText::new(date.weekday_short())
                                        .size(11.0)
                                        .color(if is_today {
                                            theme.calendar_today
                                        } else {
                                            theme.text_muted
                                        }),
                                );
                                let (circle_rect, _) = ui
                                    .allocate_exact_size(Vec2::new(28.0, 28.0), egui::Sense::hover());
                                if is_today {
                                    ui.painter().circle_filled(
                                        circle_rect.center(),
                                        14.0,
                                        theme.calendar_today,
                                    );
                                    ui.painter().text(
                                        circle_rect.center(),
                                        Align2::CENTER_CENTER,
                                        format!("{day}"),
                                        bold_font(13.5),
                                        contrast_text_for(theme.calendar_today),
                                    );
                                } else {
                                    ui.painter().text(
                                        circle_rect.center(),
                                        Align2::CENTER_CENTER,
                                        format!("{day}"),
                                        bold_font(14.5),
                                        theme.text_primary,
                                    );
                                }
                            },
                        );

                        // Right events column
                        ui.vertical(|ui| {
                            let event_w = (avail_w - 54.0).max(110.0);
                            if day_events.is_empty() {
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new("No events today")
                                        .size(12.0)
                                        .color(theme.text_hint),
                                );
                            } else {
                                for (ev_idx, ev) in day_events.iter().enumerate() {
                                    let base_bg = match ev.source {
                                        CalendarSource::Planner => theme.calendar_planner,
                                        _ => theme.calendar_hac,
                                    };
                                    let card_bg = if ev.done {
                                        blend_color(base_bg, theme.bg_card, 0.55)
                                    } else {
                                        base_bg
                                    };
                                    let fg = contrast_text_for(card_bg);
                                    let sub_fg = blend_color(fg, card_bg, 0.25);

                                    let display_title = match ev.source {
                                        CalendarSource::Planner => format!("* {}", ev.title),
                                        _ => ev.title.clone(),
                                    };

                                    let resp = Frame::NONE
                                        .fill(card_bg)
                                        .corner_radius(CornerRadius::same(
                                            theme.button_radius.max(6),
                                        ))
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((event_w - 20.0).max(90.0));
                                            let mut title_rt =
                                                RichText::new(&display_title)
                                                    .font(bold_font(12.5))
                                                    .color(fg);
                                            if ev.done {
                                                title_rt = title_rt.strikethrough();
                                            }
                                            ui.label(title_rt);
                                            let meta = if ev.time_label.is_empty() {
                                                ev.subtitle.clone()
                                            } else {
                                                format!("{} • {}", ev.time_label, ev.subtitle)
                                            };
                                            if !meta.is_empty() {
                                                ui.label(
                                                    RichText::new(meta).size(11.0).color(sub_fg),
                                                );
                                            }
                                        })
                                        .response;

                                    let click = ui.interact(
                                        resp.rect,
                                        ui.id().with(("cal_ev", day, ev_idx, &ev.title)),
                                        egui::Sense::click(),
                                    );
                                    if click.hovered()
                                        && (ev.homework_id.is_some() || ev.course_index.is_some())
                                    {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                    }
                                    if click.clicked() {
                                        if let Some(hw_id) = ev.homework_id {
                                            toggle_hw_id = Some(hw_id);
                                        } else if let Some(c_idx) = ev.course_index {
                                            open_course_idx = Some(c_idx);
                                        }
                                    }
                                    ui.add_space(4.0);
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    draw_divider(ui, avail_w, theme.divider);
                    ui.add_space(6.0);
                }

                if !rendered_any_day {
                    card_frame(theme, Margin::same(theme.card_padding)).show(ui, |ui| {
                        ui.set_width((avail_w - 24.0).max(120.0));
                        ui.label(
                            RichText::new(format!(
                                "No events in {} {}. Add a due date in Planner (e.g. Fri or 12/10) or click Refresh.",
                                SimpleDate::month_name(self.calendar_month),
                                self.calendar_year
                            ))
                            .size(12.5)
                            .color(theme.text_muted),
                        );
                    });
                }

                if self.calendar_filter != CalendarFilter::HacOnly && !unscheduled_ids.is_empty() {
                    ui.add_space(8.0);
                    ui.label(bold_text(
                        "UNSCHEDULED PLANNER ITEMS",
                        11.0,
                        theme.text_muted,
                    ));
                    ui.add_space(4.0);
                    for hw in &self.homework {
                        if !unscheduled_ids.contains(&hw.id) {
                            continue;
                        }
                        let bg = if hw.done {
                            blend_color(theme.calendar_planner, theme.bg_card, 0.55)
                        } else {
                            theme.calendar_planner
                        };
                        let fg = contrast_text_for(bg);
                        let resp = Frame::NONE
                            .fill(bg)
                            .corner_radius(CornerRadius::same(theme.button_radius.max(6)))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width((avail_w - 24.0).max(120.0));
                                let mut rt = RichText::new(format!("* {}", hw.title))
                                    .font(bold_font(12.0))
                                    .color(fg);
                                if hw.done {
                                    rt = rt.strikethrough();
                                }
                                ui.label(rt);
                            })
                            .response;
                        let click = ui.interact(
                            resp.rect,
                            ui.id().with(("cal_unsched", hw.id)),
                            egui::Sense::click(),
                        );
                        if click.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if click.clicked() {
                            toggle_hw_id = Some(hw.id);
                        }
                        ui.add_space(4.0);
                    }
                }
            });

        if let Some(id) = toggle_hw_id
            && let Some(item) = self.homework.iter_mut().find(|h| h.id == id)
        {
            item.done = !item.done;
            self.calendar_dirty = true;
        }
        if let Some(idx) = open_course_idx
            && idx < self.courses.len()
        {
            self.active_tab = Tab::Grades;
            let cur_label = self
                .current_marking_period
                .as_deref()
                .map(|v| self.marking_period_label(v));
            self.detail = Some(DetailState::new(&self.courses[idx], cur_label));
        }
    }

    fn draw_settings_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &ThemePalette) {
        if self.show_custom_editor {
            self.draw_custom_editor_screen(ui, ctx, theme);
            return;
        }

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(bold_text("Settings", 21.0, theme.text_primary));
                ui.add_space(10.0);

                card_frame(theme, Margin::same(14)).show(ui, |ui| {
                    ui.set_width((ui.available_width() - 6.0).max(160.0));
                    ui.label(RichText::new("ACCOUNT").size(11.0).color(theme.text_muted));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("District: {}", self.active_district_name()))
                            .size(13.5)
                            .color(theme.text_primary),
                    );
                    if !self.username.is_empty() {
                        ui.label(
                            RichText::new(format!("Username: {}", self.username))
                                .size(13.0)
                                .color(theme.text_muted),
                        );
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if accent_button(ui, "Switch Account", 12.5, None, true, theme).clicked() {
                            self.screen = Screen::Login;
                            self.detail = None;
                            self.courses.clear();
                            self.courses_status.clear();
                            self.mp_courses.clear();
                            self.mp_loading = None;
                            self.current_marking_period = None;
                            self.selected_marking_period = None;
                            self.marking_periods = MarkingPeriod::defaults();
                            self.cached_calendar = None;
                            self.calendar_dirty = true;
                            self.show_past_credits = false;
                            self.student_profile = StudentProfile::default();
                        }
                        if secondary_button(ui, "Refresh Grades", 12.5, true, None, theme).clicked()
                        {
                            self.start_fetch(ctx, false);
                        }
                    });
                });

                if self.personal_config.show_in_settings {
                    ui.add_space(10.0);
                    card_frame(theme, Margin::same(14)).show(ui, |ui| {
                        ui.set_width((ui.available_width() - 6.0).max(160.0));
                        ui.label(
                            RichText::new("PERSONAL INFORMATION")
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                        ui.add_space(6.0);

                        let any_enabled = self.personal_config.show_name
                            || self.personal_config.show_email
                            || self.personal_config.show_grade;
                        if !any_enabled {
                            ui.label(
                                RichText::new(
                                    "All fields are hidden (configure in Customize → Personal).",
                                )
                                .size(12.5)
                                .color(theme.text_muted),
                            );
                        } else if self.student_profile.is_empty() {
                            ui.label(
                                RichText::new("Not loaded yet — click Refresh Grades.")
                                    .size(12.5)
                                    .color(theme.text_muted),
                            );
                        } else {
                            if self.personal_config.show_name {
                                let name_val = if self.student_profile.name.is_empty() {
                                    "Not available"
                                } else {
                                    self.student_profile.name.as_str()
                                };
                                ui.label(
                                    RichText::new(format!("Name: {name_val}"))
                                        .size(13.5)
                                        .color(theme.text_primary),
                                );
                            }
                            if self.personal_config.show_email {
                                let email_val = if self.student_profile.email.is_empty() {
                                    "Not available"
                                } else {
                                    self.student_profile.email.as_str()
                                };
                                ui.label(
                                    RichText::new(format!("Email: {email_val}"))
                                        .size(13.0)
                                        .color(theme.text_secondary),
                                );
                            }
                            if self.personal_config.show_grade {
                                let grade_val = if self.student_profile.grade.is_empty() {
                                    "Not available"
                                } else {
                                    self.student_profile.grade.as_str()
                                };
                                ui.label(
                                    RichText::new(format!("Grade: {grade_val}"))
                                        .size(13.0)
                                        .color(theme.text_muted),
                                );
                            }
                        }
                    });
                }

                ui.add_space(10.0);
                card_frame(theme, Margin::same(14)).show(ui, |ui| {
                    ui.set_width((ui.available_width() - 6.0).max(160.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("APPEARANCE")
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                        if edit_notebook_icon_button(ui, theme)
                            .on_hover_text("Open Theme, Grades, Home & Personal Editor")
                            .clicked()
                        {
                            self.show_custom_editor = true;
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Theme")
                                .size(13.5)
                                .color(theme.text_primary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let custom_active = self.theme_mode == ThemeMode::Custom;
                            let custom_clicked = if custom_active {
                                accent_button(ui, "Custom", 12.0, None, true, theme).clicked()
                            } else {
                                secondary_button(ui, "Custom", 12.0, true, None, theme).clicked()
                            };
                            if custom_clicked && !custom_active {
                                self.theme_mode = ThemeMode::Custom;
                                configure_theme(ctx, &self.palette());
                            }

                            let light_active = self.theme_mode == ThemeMode::Light;
                            let light_clicked = if light_active {
                                accent_button(ui, "Light", 12.0, None, true, theme).clicked()
                            } else {
                                secondary_button(ui, "Light", 12.0, true, None, theme).clicked()
                            };
                            if light_clicked && !light_active {
                                self.theme_mode = ThemeMode::Light;
                                configure_theme(ctx, &self.palette());
                            }

                            let dark_active = self.theme_mode == ThemeMode::Dark;
                            let dark_clicked = if dark_active {
                                accent_button(ui, "Dark", 12.0, None, true, theme).clicked()
                            } else {
                                secondary_button(ui, "Dark", 12.0, true, None, theme).clicked()
                            };
                            if dark_clicked && !dark_active {
                                self.theme_mode = ThemeMode::Dark;
                                configure_theme(ctx, &self.palette());
                            }
                        });
                    });
                });

                ui.add_space(10.0);
                card_frame(theme, Margin::same(14)).show(ui, |ui| {
                    ui.set_width((ui.available_width() - 6.0).max(160.0));
                    ui.label(RichText::new("APP INFO").size(11.0).color(theme.text_muted));
                    ui.add_space(6.0);
                    #[cfg(target_os = "macos")]
                    let hotkey_label = "Global Hotkey: Cmd + Option + 1";
                    #[cfg(not(target_os = "macos"))]
                    let hotkey_label = "Global Hotkey: Ctrl + Alt + 1";
                    ui.label(
                        RichText::new(hotkey_label)
                            .size(13.5)
                            .color(theme.text_primary),
                    );
                    ui.label(
                        RichText::new("Drag any window edge or corner to resize.")
                            .size(12.5)
                            .color(theme.text_muted),
                    );
                    ui.label(
                        RichText::new(
                            "Session cookies are saved locally so you stay logged in across restarts.",
                        )
                        .size(12.5)
                        .color(theme.text_muted),
                    );
                });
            });
    }

    fn draw_custom_editor_screen(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &ThemePalette,
    ) {
        let mut theme_changed = false;

        ui.horizontal(|ui| {
            if accent_button(ui, "← Back", 12.0, None, true, theme).clicked() {
                self.show_custom_editor = false;
                return;
            }
            ui.label(bold_text("Customize", 18.0, theme.text_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, "Reset", 11.5, false, None, theme).clicked() {
                    match self.custom_editor_tab {
                        CustomEditorTab::Theme => {
                            self.custom_theme = CustomThemeConfig::default();
                            theme_changed = true;
                        }
                        CustomEditorTab::Grades => {
                            self.grade_colors.reset_defaults();
                            theme_changed = true;
                        }
                        CustomEditorTab::Home => {
                            self.home_config = HomePageConfig::default();
                        }
                        CustomEditorTab::Personal => {
                            self.personal_config = PersonalInfoConfig::default();
                        }
                    }
                }
            });
        });
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let tab_w = ((ui.available_width() - 18.0) / 4.0).max(60.0);
            for (tab, label) in [
                (CustomEditorTab::Theme, "Theme"),
                (CustomEditorTab::Grades, "Grades"),
                (CustomEditorTab::Home, "Home"),
                (CustomEditorTab::Personal, "Personal"),
            ] {
                let active = self.custom_editor_tab == tab;
                let clicked = if active {
                    accent_button(ui, label, 11.5, Some(Vec2::new(tab_w, 30.0)), true, theme)
                        .clicked()
                } else {
                    secondary_button(ui, label, 11.5, true, Some(Vec2::new(tab_w, 30.0)), theme)
                        .clicked()
                };
                if clicked {
                    self.custom_editor_tab = tab;
                }
            }
        });
        ui.add_space(8.0);

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail_w = (ui.available_width() - 6.0).max(160.0);

                match self.custom_editor_tab {
                    CustomEditorTab::Theme => {
                        // Live Preview Card (Schoology Plus style)
                        let preview_palette = ThemePalette::build(
                            ThemeMode::Custom,
                            self.accent_color,
                            &self.custom_theme,
                            &self.grade_colors,
                        );
                        Frame::NONE
                            .fill(preview_palette.bg_window)
                            .corner_radius(CornerRadius::same(preview_palette.card_radius))
                            .stroke(Stroke::new(1.0_f32, preview_palette.window_border))
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                ui.set_width((avail_w - 16.0).max(140.0));
                                Frame::NONE
                                    .fill(preview_palette.bg_title)
                                    .corner_radius(CornerRadius::same(
                                        preview_palette.button_radius,
                                    ))
                                    .inner_margin(Margin::symmetric(8, 4))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(bold_text(
                                            "Theme Preview",
                                            11.5,
                                            preview_palette.text_primary,
                                        ));
                                    });
                                ui.add_space(6.0);
                                Frame::NONE
                                    .fill(preview_palette.bg_card)
                                    .corner_radius(CornerRadius::same(preview_palette.card_radius))
                                    .stroke(Stroke::new(
                                        preview_palette.border_width.max(0.5),
                                        preview_palette.border,
                                    ))
                                    .inner_margin(Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(bold_text(
                                                "Sample Card",
                                                12.0,
                                                preview_palette.text_primary,
                                            ));
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    Frame::NONE
                                                        .fill(preview_palette.accent)
                                                        .corner_radius(CornerRadius::same(
                                                            preview_palette.button_radius,
                                                        ))
                                                        .inner_margin(Margin::symmetric(8, 3))
                                                        .show(ui, |ui| {
                                                            ui.label(bold_text(
                                                                "Accent",
                                                                10.5,
                                                                preview_palette.accent_text,
                                                            ));
                                                        });
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            for (pct, col) in [
                                                ("95%", preview_palette.grade_a),
                                                ("85%", preview_palette.grade_b),
                                                ("75%", preview_palette.grade_d),
                                                ("62%", preview_palette.grade_f),
                                            ] {
                                                Frame::NONE
                                                    .fill(col)
                                                    .corner_radius(CornerRadius::same(4))
                                                    .inner_margin(Margin::symmetric(5, 2))
                                                    .show(ui, |ui| {
                                                        ui.label(bold_text(
                                                            pct,
                                                            10.0,
                                                            contrast_text_for(col),
                                                        ));
                                                    });
                                            }
                                            Frame::NONE
                                                .fill(preview_palette.calendar_hac)
                                                .corner_radius(CornerRadius::same(4))
                                                .inner_margin(Margin::symmetric(5, 2))
                                                .show(ui, |ui| {
                                                    ui.label(bold_text(
                                                        "HAC",
                                                        10.0,
                                                        contrast_text_for(
                                                            preview_palette.calendar_hac,
                                                        ),
                                                    ));
                                                });
                                            Frame::NONE
                                                .fill(preview_palette.calendar_planner)
                                                .corner_radius(CornerRadius::same(4))
                                                .inner_margin(Margin::symmetric(5, 2))
                                                .show(ui, |ui| {
                                                    ui.label(bold_text(
                                                        "* Plan",
                                                        10.0,
                                                        contrast_text_for(
                                                            preview_palette.calendar_planner,
                                                        ),
                                                    ));
                                                });
                                        });
                                    });
                            });

                        ui.add_space(10.0);

                        // Presets
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("PRESETS", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                for preset in ThemePreset::ALL {
                                    if secondary_button(
                                        ui,
                                        preset.label(),
                                        11.0,
                                        false,
                                        None,
                                        theme,
                                    )
                                    .clicked()
                                    {
                                        self.theme_mode = ThemeMode::Custom;
                                        self.custom_theme.apply_preset(*preset);
                                        theme_changed = true;
                                    }
                                }
                            });
                        });

                        ui.add_space(10.0);

                        // Color Hue / Custom Colors
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("COLOR", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .radio_value(
                                        &mut self.custom_theme.color_mode,
                                        CustomColorMode::Hue,
                                        "Color Hue",
                                    )
                                    .changed()
                                {
                                    self.theme_mode = ThemeMode::Custom;
                                    self.custom_theme.apply_hue();
                                    theme_changed = true;
                                }
                                if ui
                                    .radio_value(
                                        &mut self.custom_theme.color_mode,
                                        CustomColorMode::CustomColors,
                                        "Custom Colors",
                                    )
                                    .changed()
                                {
                                    self.theme_mode = ThemeMode::Custom;
                                    theme_changed = true;
                                }
                            });

                            ui.add_space(6.0);
                            if self.custom_theme.color_mode == CustomColorMode::Hue {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Base:")
                                            .size(12.0)
                                            .color(theme.text_secondary),
                                    );
                                    if ui
                                        .radio_value(
                                            &mut self.custom_theme.dark_base,
                                            true,
                                            "Dark",
                                        )
                                        .changed()
                                    {
                                        self.theme_mode = ThemeMode::Custom;
                                        self.custom_theme.apply_hue();
                                        theme_changed = true;
                                    }
                                    if ui
                                        .radio_value(
                                            &mut self.custom_theme.dark_base,
                                            false,
                                            "Light",
                                        )
                                        .changed()
                                    {
                                        self.theme_mode = ThemeMode::Custom;
                                        self.custom_theme.apply_hue();
                                        theme_changed = true;
                                    }
                                });

                                ui.add_space(4.0);
                                // Rainbow hue spectrum bar
                                let bar_w = ui.available_width().max(120.0);
                                let (bar_rect, bar_resp) = ui.allocate_exact_size(
                                    Vec2::new(bar_w, 14.0),
                                    egui::Sense::click_and_drag(),
                                );
                                let steps = 36;
                                let seg_w = bar_rect.width() / steps as f32;
                                for i in 0..steps {
                                    let h = (i as f32 / steps as f32) * 360.0;
                                    let seg = Rect::from_min_max(
                                        Pos2::new(
                                            bar_rect.left() + i as f32 * seg_w,
                                            bar_rect.top(),
                                        ),
                                        Pos2::new(
                                            bar_rect.left() + (i + 1) as f32 * seg_w + 0.5,
                                            bar_rect.bottom(),
                                        ),
                                    );
                                    ui.painter().rect_filled(
                                        seg,
                                        CornerRadius::ZERO,
                                        hsv_to_rgb(h, 0.9, 0.9).to_color32(),
                                    );
                                }
                                let marker_x = bar_rect.left()
                                    + (self.custom_theme.hue.clamp(0.0, 360.0) / 360.0)
                                        * bar_rect.width();
                                ui.painter().rect_stroke(
                                    Rect::from_center_size(
                                        Pos2::new(marker_x, bar_rect.center().y),
                                        Vec2::new(6.0, 16.0),
                                    ),
                                    CornerRadius::same(2),
                                    Stroke::new(2.0_f32, Color32::WHITE),
                                    StrokeKind::Outside,
                                );
                                if (bar_resp.clicked() || bar_resp.dragged())
                                    && let Some(pos) = bar_resp.interact_pointer_pos()
                                {
                                    let t = ((pos.x - bar_rect.left()) / bar_rect.width())
                                        .clamp(0.0, 1.0);
                                    self.custom_theme.hue = (t * 360.0).round();
                                    self.theme_mode = ThemeMode::Custom;
                                    self.custom_theme.apply_hue();
                                    theme_changed = true;
                                }

                                ui.add_space(4.0);
                                if ui
                                    .add(
                                        egui::Slider::new(&mut self.custom_theme.hue, 0.0..=360.0)
                                            .text("Hue"),
                                    )
                                    .changed()
                                {
                                    self.theme_mode = ThemeMode::Custom;
                                    self.custom_theme.apply_hue();
                                    theme_changed = true;
                                }
                            } else {
                                let mut any_color = false;
                                any_color |= color_picker_row(
                                    ui,
                                    "Window Background",
                                    &mut self.custom_theme.bg_window,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Title Bar",
                                    &mut self.custom_theme.bg_title,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Bottom Nav Bar",
                                    &mut self.custom_theme.bg_nav,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Card Background",
                                    &mut self.custom_theme.bg_card,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Accent Color",
                                    &mut self.custom_theme.accent,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Border Color",
                                    &mut self.custom_theme.border,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Primary Text",
                                    &mut self.custom_theme.text_primary,
                                    theme,
                                );
                                any_color |= color_picker_row(
                                    ui,
                                    "Muted Text",
                                    &mut self.custom_theme.text_muted,
                                    theme,
                                );
                                if any_color {
                                    self.theme_mode = ThemeMode::Custom;
                                    theme_changed = true;
                                }
                            }

                            ui.add_space(6.0);
                            draw_divider(ui, ui.available_width(), theme.divider);
                            ui.add_space(6.0);
                            ui.label(bold_text("CALENDAR COLORS", 11.0, theme.text_muted));
                            ui.add_space(4.0);
                            let mut cal_col = false;
                            cal_col |= color_picker_row(
                                ui,
                                "HAC Events",
                                &mut self.custom_theme.calendar_hac,
                                theme,
                            );
                            cal_col |= color_picker_row(
                                ui,
                                "Planner Tasks (*)",
                                &mut self.custom_theme.calendar_planner,
                                theme,
                            );
                            cal_col |= color_picker_row(
                                ui,
                                "Today Highlight",
                                &mut self.custom_theme.calendar_today,
                                theme,
                            );
                            if cal_col {
                                self.theme_mode = ThemeMode::Custom;
                                theme_changed = true;
                            }
                        });

                        ui.add_space(10.0);

                        // Options (Border Radius, Border Size, Element Padding)
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("OPTIONS", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            let mut rad = self.custom_theme.border_radius as i32;
                            if ui
                                .add(egui::Slider::new(&mut rad, 0..=18).text("Border Radius (px)"))
                                .changed()
                            {
                                self.custom_theme.border_radius = rad as u8;
                                self.theme_mode = ThemeMode::Custom;
                                theme_changed = true;
                            }
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut self.custom_theme.border_size,
                                        0.0..=3.0,
                                    )
                                    .step_by(0.5)
                                    .text("Border Size (px)"),
                                )
                                .changed()
                            {
                                self.theme_mode = ThemeMode::Custom;
                                theme_changed = true;
                            }
                            let mut pad = self.custom_theme.element_padding as i32;
                            if ui
                                .add(
                                    egui::Slider::new(&mut pad, 6..=18)
                                        .text("Element Padding (px)"),
                                )
                                .changed()
                            {
                                self.custom_theme.element_padding = pad as i8;
                                self.theme_mode = ThemeMode::Custom;
                                theme_changed = true;
                            }
                        });
                    }
                    CustomEditorTab::Grades => {
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("GRADE COLOR RANGES", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            if ui
                                .checkbox(
                                    &mut self.grade_colors.apply_to_all_themes,
                                    "Apply custom grade colors in Dark & Light modes too",
                                )
                                .changed()
                            {
                                theme_changed = true;
                            }
                            ui.add_space(8.0);

                            for (label, sample, color) in [
                                ("90%+ (A)", 95.0, &mut self.grade_colors.grade_a),
                                ("80–89% (B)", 85.0, &mut self.grade_colors.grade_b),
                                ("70–79% (C/D)", 75.0, &mut self.grade_colors.grade_c),
                                ("Below 70% (F)", 62.0, &mut self.grade_colors.grade_f),
                            ] {
                                ui.horizontal(|ui| {
                                    if color_picker_row(ui, label, color, theme) {
                                        theme_changed = true;
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        draw_grade_badge(ui, Some(sample), false, theme);
                                    });
                                });
                                ui.add_space(4.0);
                            }
                        });
                    }
                    CustomEditorTab::Home => {
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("HOME HEADER", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Page Title")
                                    .size(12.0)
                                    .color(theme.text_secondary),
                            );
                            styled_text_input(
                                ui,
                                &mut self.home_config.title,
                                "Student name (auto)",
                                false,
                                theme,
                            );
                            ui.add_space(6.0);
                            ui.checkbox(
                                &mut self.home_config.show_district_subtitle,
                                "Show district subtitle",
                            );
                            ui.label(
                                RichText::new("Custom Subtitle")
                                    .size(12.0)
                                    .color(theme.text_secondary),
                            );
                            styled_text_input(
                                ui,
                                &mut self.home_config.custom_subtitle,
                                "Optional subtitle...",
                                false,
                                theme,
                            );
                        });

                        ui.add_space(10.0);
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("HOME COLORS", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            ui.checkbox(
                                &mut self.home_config.use_custom_colors,
                                "Use custom colors on Home page",
                            );
                            if self.home_config.use_custom_colors {
                                ui.add_space(6.0);
                                color_picker_row(
                                    ui,
                                    "Title Color",
                                    &mut self.home_config.title_color,
                                    theme,
                                );
                                color_picker_row(
                                    ui,
                                    "Card Background",
                                    &mut self.home_config.card_bg_color,
                                    theme,
                                );
                                color_picker_row(
                                    ui,
                                    "Unweighted GPA Color",
                                    &mut self.home_config.unweighted_gpa_color,
                                    theme,
                                );
                                color_picker_row(
                                    ui,
                                    "Weighted GPA Color",
                                    &mut self.home_config.weighted_gpa_color,
                                    theme,
                                );
                                color_picker_row(
                                    ui,
                                    "Note Banner BG",
                                    &mut self.home_config.note_bg_color,
                                    theme,
                                );
                                color_picker_row(
                                    ui,
                                    "Note Banner Text",
                                    &mut self.home_config.note_text_color,
                                    theme,
                                );
                            }
                        });

                        ui.add_space(10.0);
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("WIDGETS & ORDER", 11.0, theme.text_muted));
                            ui.add_space(6.0);

                            let len = self.home_config.widget_order.len();
                            let mut swap: Option<(usize, usize)> = None;
                            let order_copy = self.home_config.widget_order.clone();

                            for (idx, kind) in order_copy.into_iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let enabled_ref = match kind {
                                        HomeWidgetKind::GpaSummary => {
                                            &mut self.home_config.show_gpa_summary
                                        }
                                        HomeWidgetKind::GradesSnapshot => {
                                            &mut self.home_config.show_grades_snapshot
                                        }
                                        HomeWidgetKind::UpcomingSchedule => {
                                            &mut self.home_config.show_upcoming_schedule
                                        }
                                        HomeWidgetKind::CustomNote => {
                                            &mut self.home_config.show_custom_note
                                        }
                                        HomeWidgetKind::QuickShortcuts => {
                                            &mut self.home_config.show_quick_shortcuts
                                        }
                                    };
                                    ui.checkbox(enabled_ref, kind.label());
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if idx + 1 < len
                                            && secondary_button(
                                                ui,
                                                "↓",
                                                11.0,
                                                true,
                                                Some(Vec2::new(26.0, 22.0)),
                                                theme,
                                            )
                                            .clicked()
                                        {
                                            swap = Some((idx, idx + 1));
                                        }
                                        if idx > 0
                                            && secondary_button(
                                                ui,
                                                "↑",
                                                11.0,
                                                true,
                                                Some(Vec2::new(26.0, 22.0)),
                                                theme,
                                            )
                                            .clicked()
                                        {
                                            swap = Some((idx, idx - 1));
                                        }
                                    });
                                });

                                match kind {
                                    HomeWidgetKind::GpaSummary
                                        if self.home_config.show_gpa_summary =>
                                    {
                                        ui.indent("gpa_sub_opts", |ui| {
                                            ui.horizontal(|ui| {
                                                ui.checkbox(
                                                    &mut self.home_config.show_unweighted_gpa,
                                                    "Unweighted",
                                                );
                                                ui.checkbox(
                                                    &mut self.home_config.show_weighted_gpa,
                                                    "Weighted",
                                                );
                                            });
                                        });
                                    }
                                    HomeWidgetKind::CustomNote
                                        if self.home_config.show_custom_note =>
                                    {
                                        ui.indent("note_sub_opts", |ui| {
                                            styled_text_input(
                                                ui,
                                                &mut self.home_config.custom_note_text,
                                                "Write a banner note or goal...",
                                                false,
                                                theme,
                                            );
                                        });
                                    }
                                    HomeWidgetKind::QuickShortcuts
                                        if self.home_config.show_quick_shortcuts =>
                                    {
                                        ui.indent("shortcut_sub_opts", |ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.checkbox(
                                                    &mut self.home_config.shortcut_grades,
                                                    "Grades",
                                                );
                                                ui.checkbox(
                                                    &mut self.home_config.shortcut_gpa,
                                                    "GPA",
                                                );
                                                ui.checkbox(
                                                    &mut self.home_config.shortcut_planner,
                                                    "Planner",
                                                );
                                                ui.checkbox(
                                                    &mut self.home_config.shortcut_calendar,
                                                    "Calendar",
                                                );
                                                ui.checkbox(
                                                    &mut self.home_config.shortcut_settings,
                                                    "Settings",
                                                );
                                            });
                                        });
                                    }
                                    _ => {}
                                }
                                ui.add_space(4.0);
                            }

                            if let Some((a, b)) = swap {
                                self.home_config.widget_order.swap(a, b);
                            }
                        });
                    }
                    CustomEditorTab::Personal => {
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("PERSONAL INFORMATION", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            ui.checkbox(
                                &mut self.personal_config.show_in_settings,
                                "Show Personal Information in Settings",
                            );
                            ui.add_space(4.0);
                            ui.indent("personal_fields_indent", |ui| {
                                ui.add_enabled_ui(self.personal_config.show_in_settings, |ui| {
                                    ui.checkbox(&mut self.personal_config.show_name, "Show Name");
                                    ui.checkbox(
                                        &mut self.personal_config.show_email,
                                        "Show Email",
                                    );
                                    ui.checkbox(
                                        &mut self.personal_config.show_grade,
                                        "Show Grade",
                                    );
                                });
                            });
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "",
                                )
                                .size(11.5)
                                .color(theme.text_muted),
                            );
                        });

                        ui.add_space(10.0);
                        card_frame(theme, Margin::same(12)).show(ui, |ui| {
                            ui.set_width((avail_w - 24.0).max(120.0));
                            ui.label(bold_text("HOME HEADER", 11.0, theme.text_muted));
                            ui.add_space(6.0);
                            ui.checkbox(
                                &mut self.personal_config.show_name_on_home,
                                "Display student name on Home tab header",
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Replaces \"Overview\" at the top of the Home tab when Page Title is blank.",
                                )
                                .size(11.5)
                                .color(theme.text_muted),
                            );
                        });
                    }
                }
            });

        if theme_changed {
            configure_theme(ctx, &self.palette());
        }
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
        storage.set_string(
            "theme_mode",
            match self.theme_mode {
                ThemeMode::Dark => "dark",
                ThemeMode::Light => "light",
                ThemeMode::Custom => "custom",
            }
            .to_string(),
        );
        if let Ok(custom_json) = serde_json::to_string(&self.custom_theme) {
            storage.set_string("custom_theme", custom_json);
        }
        if let Ok(grades_json) = serde_json::to_string(&self.grade_colors) {
            storage.set_string("grade_colors", grades_json);
        }
        if let Ok(home_json) = serde_json::to_string(&self.home_config) {
            storage.set_string("home_config", home_json);
        }
        if let Ok(personal_json) = serde_json::to_string(&self.personal_config) {
            storage.set_string("personal_config", personal_json);
        }
        if let Ok(tiers) = serde_json::to_string(&self.course_tiers) {
            storage.set_string("course_tiers", tiers);
        }
        if let Ok(hw) = serde_json::to_string(&self.homework) {
            storage.set_string("homework", hw);
        }
        if self.window_size_tweaked || self.window_size_dirty {
            save_window_size(self.last_window_size);
        }
        self.hac.save_cookies();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.startup_hidden_done {
            self.startup_hidden_done = true;
            if !self.window_visible.load(Ordering::SeqCst) {
                hide_window(self.hwnd, ctx);
            }
        } else {
            let size = ctx
                .input(|i| i.viewport().inner_rect.map(|r| r.size()))
                .unwrap_or_else(|| ctx.screen_rect().size());
            if size.x >= MIN_WINDOW_SIZE[0]
                && size.y >= MIN_WINDOW_SIZE[1]
                && ((size.x - self.last_window_size[0]).abs() > 1.5
                    || (size.y - self.last_window_size[1]).abs() > 1.5)
            {
                self.last_window_size = [size.x.round(), size.y.round()];
                if let Ok(mut shared) = self.shared_window_size.lock() {
                    *shared = self.last_window_size;
                }
                self.window_size_tweaked = true;
                self.window_size_dirty = true;
            }
            if self.window_size_dirty && !ctx.input(|i| i.pointer.any_down()) {
                save_window_size(self.last_window_size);
                self.window_size_dirty = false;
            }
        }
        self.handle_background_events(ctx);
        let in_resize_zone = handle_window_resize(ctx);
        let theme = self.palette();

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let outer_rect = ui.max_rect();
                ui.painter().rect_filled(
                    outer_rect,
                    CornerRadius::same(WINDOW_RADIUS),
                    theme.bg_window,
                );

                ui.allocate_ui_with_layout(
                    outer_rect.size(),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.draw_title_bar(ui, ctx, in_resize_zone, &theme);

                        let nav_h = if self.screen == Screen::Main {
                            59.0
                        } else {
                            0.0
                        };
                        let body_h = (ui.available_height() - nav_h).max(120.0);

                        ui.allocate_ui(Vec2::new(ui.available_width(), body_h), |ui| {
                            Frame::NONE
                                .fill(Color32::TRANSPARENT)
                                .inner_margin(Margin::symmetric(18, 14))
                                .show(ui, |ui| {
                                    ui.set_min_size(ui.available_size());
                                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                    if self.screen == Screen::Login {
                                        self.draw_login_screen(ui, ctx, &theme);
                                    } else {
                                        match self.active_tab {
                                            Tab::Overview => self.draw_overview_tab(ui, &theme),
                                            Tab::Grades => {
                                                if self.detail.is_some() {
                                                    self.draw_detail_screen(ui, &theme);
                                                } else {
                                                    self.draw_courses_screen(ui, ctx, &theme);
                                                }
                                            }
                                            Tab::Gpa => self.draw_gpa_tab(ui, &theme),
                                            Tab::Planner => self.draw_planner_tab(ui, ctx, &theme),
                                            Tab::Settings => {
                                                self.draw_settings_tab(ui, ctx, &theme)
                                            }
                                        }
                                    }
                                });
                        });

                        if self.screen == Screen::Main {
                            self.draw_bottom_nav(ui, &theme);
                        }
                    },
                );

                ui.painter().rect_stroke(
                    outer_rect.shrink(0.5),
                    CornerRadius::same(WINDOW_RADIUS),
                    Stroke::new(1.0_f32, theme.window_border),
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
    theme: &ThemePalette,
) -> egui::Response {
    let id = ui.make_persistent_id(("input_frame", placeholder));
    let has_focus = ui.memory(|m| m.has_focus(id));
    let stroke_color = if has_focus {
        theme.accent
    } else {
        theme.border
    };

    let mut inner_resp = None;
    Frame::NONE
        .fill(theme.bg_input)
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let edit = egui::TextEdit::singleline(value)
                .id(id)
                .password(is_password)
                .frame(false)
                .text_color(theme.text_primary)
                .desired_width(ui.available_width())
                .font(FontId::proportional(14.0))
                .hint_text(RichText::new(placeholder).color(theme.text_hint));
            inner_resp = Some(ui.add(edit));
        });
    inner_resp.unwrap()
}

#[allow(clippy::too_many_arguments)]
fn compact_text_input(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    value: &mut String,
    placeholder: &str,
    width: f32,
    height: f32,
    align_right: bool,
    border_override: Option<Color32>,
    theme: &ThemePalette,
) -> egui::Response {
    let id = ui.make_persistent_id(id_salt);
    let has_focus = ui.memory(|m| m.has_focus(id));

    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let mut inner_resp = None;
    let frame_resp = Frame::NONE
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width((width - 16.0).max(20.0));
            ui.set_height((height - 8.0).max(16.0));
            let mut edit = egui::TextEdit::singleline(value)
                .id(id)
                .frame(false)
                .text_color(theme.text_primary)
                .desired_width(ui.available_width())
                .font(FontId::proportional(13.0))
                .hint_text(RichText::new(placeholder).color(theme.text_hint));
            if align_right {
                edit = edit.horizontal_align(Align::RIGHT);
            }
            inner_resp = Some(ui.add(edit));
        })
        .response;

    let resp = inner_resp.unwrap();
    let hovered = frame_resp.hovered() || resp.hovered();
    let fill = if hovered && !has_focus {
        theme.bg_input_hover
    } else {
        theme.bg_input
    };
    let stroke_color = if let Some(col) = border_override {
        col
    } else if has_focus {
        theme.accent
    } else if hovered {
        theme.border_hover
    } else {
        theme.border
    };

    ui.painter().set(
        bg_idx,
        egui::Shape::rect_filled(frame_resp.rect, CornerRadius::same(6), fill),
    );
    ui.painter().rect_stroke(
        frame_resp.rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, stroke_color),
        StrokeKind::Inside,
    );

    if frame_resp.clicked() {
        resp.request_focus();
    }

    resp
}

fn card_frame(theme: &ThemePalette, margin: Margin) -> Frame {
    let mut frame = Frame::NONE
        .fill(theme.bg_card)
        .corner_radius(CornerRadius::same(theme.card_radius))
        .inner_margin(margin);
    if theme.border_width > 0.0 {
        frame = frame.stroke(Stroke::new(theme.border_width, theme.divider));
    }
    frame
}

fn accent_button(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    min_size: Option<Vec2>,
    enabled: bool,
    theme: &ThemePalette,
) -> egui::Response {
    let padding = Vec2::new(12.0, 6.0);
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), bold_font(font_size), theme.accent_text);
    let desired = match min_size {
        Some(ms) => Vec2::new(
            ms.x.max(galley.size().x + padding.x * 2.0),
            ms.y.max(galley.size().y + padding.y * 2.0),
        ),
        None => galley.size() + padding * 2.0,
    };

    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let fill = if !enabled {
        darken_color(theme.accent, 0.72)
    } else if resp.is_pointer_button_down_on() {
        theme.accent_active
    } else if resp.hovered() {
        theme.accent_hover
    } else {
        theme.accent
    };
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme.button_radius), fill);
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        theme.accent_text,
    );
    resp
}

fn secondary_button(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    bold: bool,
    min_size: Option<Vec2>,
    theme: &ThemePalette,
) -> egui::Response {
    let padding = Vec2::new(12.0, 6.0);
    let font = if bold {
        bold_font(font_size)
    } else {
        FontId::proportional(font_size)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, theme.text_primary);
    let desired = match min_size {
        Some(ms) => Vec2::new(
            ms.x.max(galley.size().x + padding.x * 2.0),
            ms.y.max(galley.size().y + padding.y * 2.0),
        ),
        None => galley.size() + padding * 2.0,
    };

    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        theme.bg_secondary_active
    } else if resp.hovered() {
        theme.bg_secondary_hover
    } else {
        theme.bg_secondary
    };
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme.button_radius), fill);
    if theme.border_width > 0.0 {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(theme.button_radius),
            Stroke::new(theme.border_width, theme.border),
            StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        theme.text_primary,
    );
    resp
}

fn ghost_icon_button(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    text_color: Color32,
    hover_fill: Color32,
    size: Vec2,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), hover_fill);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(font_size),
        text_color,
    );
    resp
}

fn edit_notebook_icon_button(ui: &mut egui::Ui, theme: &ThemePalette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, 20.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), theme.bg_secondary_hover);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let color = if resp.hovered() {
        theme.text_secondary
    } else {
        theme.text_muted
    };
    let c = rect.center();
    let painter = ui.painter();
    let box_stroke = Stroke::new(1.25_f32, color);

    // Spiral notebook body
    let body = Rect::from_min_max(
        Pos2::new(c.x - 4.8, c.y - 5.8),
        Pos2::new(c.x + 4.2, c.y + 6.0),
    );
    painter.rect_stroke(body, CornerRadius::same(1), box_stroke, StrokeKind::Middle);

    // Spiral binding rings on left edge
    for dy in [-3.2_f32, 0.0, 3.2] {
        painter.line_segment(
            [
                Pos2::new(c.x - 6.3, c.y + dy),
                Pos2::new(c.x - 3.6, c.y + dy),
            ],
            Stroke::new(1.2_f32, color),
        );
    }

    // Ruled lines inside notebook
    let line_stroke = Stroke::new(1.0_f32, color);
    painter.line_segment(
        [
            Pos2::new(c.x - 2.3, c.y - 2.0),
            Pos2::new(c.x + 0.8, c.y - 2.0),
        ],
        line_stroke,
    );
    painter.line_segment(
        [
            Pos2::new(c.x - 2.3, c.y + 0.8),
            Pos2::new(c.x + 2.2, c.y + 0.8),
        ],
        line_stroke,
    );
    painter.line_segment(
        [
            Pos2::new(c.x - 2.3, c.y + 3.5),
            Pos2::new(c.x + 2.2, c.y + 3.5),
        ],
        line_stroke,
    );

    // Pen angled from top-right toward page + ink drop
    painter.line_segment(
        [
            Pos2::new(c.x + 6.6, c.y - 6.6),
            Pos2::new(c.x + 2.2, c.y - 2.2),
        ],
        Stroke::new(2.1_f32, color),
    );
    painter.line_segment(
        [
            Pos2::new(c.x + 2.2, c.y - 2.2),
            Pos2::new(c.x + 0.4, c.y - 0.4),
        ],
        Stroke::new(1.2_f32, color),
    );
    painter.circle_filled(Pos2::new(c.x - 0.8, c.y + 1.4), 0.85, color);

    resp
}

fn list_item_button(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    text_color: Color32,
    width: f32,
    theme: &ThemePalette,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), egui::Sense::click());
    if resp.is_pointer_button_down_on() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), theme.bg_secondary_active);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), theme.bg_secondary_hover);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let galley = ui.painter().layout(
        label.to_string(),
        FontId::proportional(font_size),
        text_color,
        (width - 16.0).max(40.0),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    resp
}

fn draw_divider(ui: &mut egui::Ui, width: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(10.0), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, color);
}

fn color_picker_row(
    ui: &mut egui::Ui,
    label: &str,
    color: &mut RgbColor,
    theme: &ThemePalette,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut c32 = color.to_color32();
        if egui::color_picker::color_edit_button_srgba(
            ui,
            &mut c32,
            egui::color_picker::Alpha::Opaque,
        )
        .changed()
        {
            *color = RgbColor::from_color32(c32);
            changed = true;
        }
        ui.label(RichText::new(label).size(12.5).color(theme.text_primary));
    });
    changed
}

fn draw_chevron_down(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    let left = Pos2::new(center.x - size, center.y - size * 0.35);
    let mid = Pos2::new(center.x, center.y + size * 0.45);
    let right = Pos2::new(center.x + size, center.y - size * 0.35);
    painter.line_segment([left, mid], stroke);
    painter.line_segment([mid, right], stroke);
}

fn draw_triangle(painter: &egui::Painter, center: Pos2, radius: f32, down: bool, color: Color32) {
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
            let box_rect = Rect::from_center_size(Pos2::new(c.x, c.y + 1.0), Vec2::new(14.0, 13.0));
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

fn grade_color(avg: Option<f64>, theme: &ThemePalette) -> Color32 {
    match avg {
        Some(a) if a >= 90.0 => theme.grade_a,
        Some(a) if a >= 80.0 => theme.grade_b,
        Some(a) if a >= 70.0 => theme.grade_d,
        Some(_) => theme.grade_f,
        None => theme.grade_none_bg,
    }
}

fn percent_color(pct: Option<f64>, theme: &ThemePalette) -> Color32 {
    match pct {
        Some(p) if p >= 90.0 => theme.pct_a,
        Some(p) if p >= 80.0 => theme.pct_b,
        Some(p) if p >= 70.0 => theme.pct_d,
        Some(_) => theme.pct_f,
        None => theme.text_primary,
    }
}

fn draw_grade_badge(
    ui: &mut egui::Ui,
    average: Option<f64>,
    full_width: bool,
    theme: &ThemePalette,
) {
    let bg = grade_color(average, theme);
    let text_color = if average.is_some() {
        contrast_text_for(bg)
    } else {
        theme.grade_none_text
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
        crate::hide_window_now(h);
    } else {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        crate::trim_working_set();
    }
}

#[cfg(not(windows))]
fn hide_window(_hwnd: Option<isize>, ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
}

fn configure_fonts(ctx: &egui::Context) {
    #[cfg(windows)]
    let (regular_candidates, bold_candidates): (&[&str], &[&str]) = (
        &[r"C:\Windows\Fonts\segoeui.ttf", r"C:\Windows\Fonts\arial.ttf"],
        &[
            r"C:\Windows\Fonts\segoeuib.ttf",
            r"C:\Windows\Fonts\arialbd.ttf",
        ],
    );

    #[cfg(target_os = "macos")]
    let (regular_candidates, bold_candidates): (&[&str], &[&str]) = (
        &[
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/Library/Fonts/Arial.ttf",
        ],
        &[
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/Library/Fonts/Arial Bold.ttf",
            "/System/Library/Fonts/SFNS.ttf",
        ],
    );

    #[cfg(target_os = "linux")]
    let (regular_candidates, bold_candidates): (&[&str], &[&str]) = (
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        ],
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        ],
    );

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let (regular_candidates, bold_candidates): (&[&str], &[&str]) = (&[], &[]);

    let bold_family = FontFamily::Name("bold".into());

    if let Some(regular_bytes) = regular_candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        let mut fonts = FontDefinitions::empty();
        fonts
            .font_data
            .insert("ui_regular".to_owned(), FontData::from_owned(regular_bytes).into());
        fonts
            .families
            .insert(FontFamily::Proportional, vec!["ui_regular".to_owned()]);
        fonts
            .families
            .insert(FontFamily::Monospace, vec!["ui_regular".to_owned()]);

        if let Some(bold_bytes) = bold_candidates.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts
                .font_data
                .insert("ui_bold".to_owned(), FontData::from_owned(bold_bytes).into());
            fonts.families.insert(
                bold_family,
                vec!["ui_bold".to_owned(), "ui_regular".to_owned()],
            );
        } else {
            fonts
                .families
                .insert(bold_family, vec!["ui_regular".to_owned()]);
        }

        ctx.set_fonts(fonts);
        return;
    }

    let mut fonts = FontDefinitions::default();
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

fn configure_theme(ctx: &egui::Context, theme: &ThemePalette) {
    let mut style = (*ctx.style()).clone();
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);

    let mut visuals = if theme.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = theme.bg_window;
    visuals.window_fill = theme.bg_window;
    visuals.extreme_bg_color = theme.bg_card;
    visuals.override_text_color = Some(theme.text_primary);

    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(8);
        w.expansion = 0.0;
    }

    visuals.widgets.inactive.bg_fill = theme.bg_card;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, theme.border);
    visuals.widgets.hovered.bg_fill = theme.bg_card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, theme.border_hover);
    visuals.widgets.active.bg_fill = theme.accent;
    visuals.selection.bg_fill = theme.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, theme.accent_text);

    style.visuals = visuals;
    ctx.set_style(style);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luma(c: Color32) -> u32 {
        c.r() as u32 + c.g() as u32 + c.b() as u32
    }

    #[test]
    fn test_default_window_size_is_400_by_550() {
        assert_eq!(DEFAULT_WINDOW_SIZE, [400.0, 550.0]);
    }

    #[test]
    fn test_hover_shades_dark_lighter_light_darker() {
        let dark = ThemePalette::for_mode(ThemeMode::Dark, DEFAULT_ACCENT_BLUE);
        assert!(luma(dark.bg_secondary_hover) > luma(dark.bg_secondary));
        assert!(luma(dark.bg_card_hover) > luma(dark.bg_card));
        assert!(luma(dark.bg_row_hover) > luma(dark.bg_window));

        let light = ThemePalette::for_mode(ThemeMode::Light, DEFAULT_ACCENT_BLUE);
        assert!(luma(light.bg_secondary_hover) < luma(light.bg_secondary));
        assert!(luma(light.bg_card_hover) < luma(light.bg_card));
        assert!(luma(light.bg_row_hover) < luma(light.bg_window));
    }

    #[test]
    fn test_blue_accent_identical_and_darker_on_hover() {
        let dark = ThemePalette::for_mode(ThemeMode::Dark, DEFAULT_ACCENT_BLUE);
        let light = ThemePalette::for_mode(ThemeMode::Light, DEFAULT_ACCENT_BLUE);
        assert_eq!(dark.accent, light.accent);
        assert_eq!(dark.accent_hover, light.accent_hover);
        assert_eq!(dark.accent_active, light.accent_active);
        assert!(luma(dark.accent_hover) < luma(dark.accent));
        assert!(luma(dark.accent_active) < luma(dark.accent_hover));
    }
}
