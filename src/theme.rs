use eframe::egui::Color32;
use serde::{Deserialize, Serialize};

pub const DEFAULT_ACCENT_BLUE: Color32 = Color32::from_rgb(0x00, 0x7a, 0xcc);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbColor(pub [u8; 3]);

impl RgbColor {
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b])
    }

    pub fn from_color32(c: Color32) -> Self {
        Self([c.r(), c.g(), c.b()])
    }

    pub fn to_color32(self) -> Color32 {
        Color32::from_rgb(self.0[0], self.0[1], self.0[2])
    }
}

pub fn darken_color(c: Color32, factor: f32) -> Color32 {
    let f = factor.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        ((c.r() as f32) * f).round() as u8,
        ((c.g() as f32) * f).round() as u8,
        ((c.b() as f32) * f).round() as u8,
        c.a(),
    )
}

pub fn lighten_color(c: Color32, amount: f32) -> Color32 {
    let t = amount.clamp(0.0, 1.0);
    let r = c.r() as f32 + (255.0 - c.r() as f32) * t;
    let g = c.g() as f32 + (255.0 - c.g() as f32) * t;
    let b = c.b() as f32 + (255.0 - c.b() as f32) * t;
    Color32::from_rgba_unmultiplied(r.round() as u8, g.round() as u8, b.round() as u8, c.a())
}

pub fn blend_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let r = a.r() as f32 * (1.0 - t) + b.r() as f32 * t;
    let g = a.g() as f32 * (1.0 - t) + b.g() as f32 * t;
    let bl = a.b() as f32 * (1.0 - t) + b.b() as f32 * t;
    Color32::from_rgb(r.round() as u8, g.round() as u8, bl.round() as u8)
}

pub fn perceived_luma(c: Color32) -> f32 {
    0.299 * (c.r() as f32) + 0.587 * (c.g() as f32) + 0.114 * (c.b() as f32)
}

pub fn contrast_text_for(bg: Color32) -> Color32 {
    if perceived_luma(bg) > 130.0 {
        Color32::from_rgb(0x11, 0x11, 0x11)
    } else {
        Color32::WHITE
    }
}

pub fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> RgbColor {
    let h = h_deg.rem_euclid(360.0) / 60.0;
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    RgbColor::from_rgb(
        ((r1 + m) * 255.0).round() as u8,
        ((g1 + m) * 255.0).round() as u8,
        ((b1 + m) * 255.0).round() as u8,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CustomColorMode {
    #[default]
    Hue,
    CustomColors,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GradeColorsConfig {
    pub apply_to_all_themes: bool,
    pub grade_a: RgbColor,
    pub grade_b: RgbColor,
    pub grade_c: RgbColor,
    pub grade_f: RgbColor,
}

impl Default for GradeColorsConfig {
    fn default() -> Self {
        Self {
            apply_to_all_themes: true,
            grade_a: RgbColor::from_rgb(0x5f, 0xd9, 0x7a),
            grade_b: RgbColor::from_rgb(0x6c, 0xb8, 0xff),
            grade_c: RgbColor::from_rgb(0xf0, 0x8a, 0x5a),
            grade_f: RgbColor::from_rgb(0xe5, 0x64, 0x6a),
        }
    }
}

impl GradeColorsConfig {
    pub fn reset_defaults(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreset {
    Midnight,
    Sakura,
    Forest,
    Amethyst,
    Sunset,
    Ocean,
    Dracula,
    LightSky,
    WarmCream,
}

impl ThemePreset {
    pub const ALL: &'static [ThemePreset] = &[
        ThemePreset::Midnight,
        ThemePreset::Sakura,
        ThemePreset::Forest,
        ThemePreset::Amethyst,
        ThemePreset::Sunset,
        ThemePreset::Ocean,
        ThemePreset::Dracula,
        ThemePreset::LightSky,
        ThemePreset::WarmCream,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Midnight => "Midnight",
            Self::Sakura => "Sakura",
            Self::Forest => "Forest",
            Self::Amethyst => "Amethyst",
            Self::Sunset => "Sunset",
            Self::Ocean => "Ocean",
            Self::Dracula => "Dracula",
            Self::LightSky => "Light Sky",
            Self::WarmCream => "Warm Cream",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomThemeConfig {
    pub color_mode: CustomColorMode,
    pub hue: f32,
    pub dark_base: bool,
    pub bg_window: RgbColor,
    pub bg_title: RgbColor,
    pub bg_nav: RgbColor,
    pub bg_card: RgbColor,
    pub accent: RgbColor,
    pub border: RgbColor,
    pub text_primary: RgbColor,
    pub text_muted: RgbColor,
    pub calendar_hac: RgbColor,
    pub calendar_planner: RgbColor,
    pub calendar_today: RgbColor,
    pub border_radius: u8,
    pub border_size: f32,
    pub element_padding: i8,
}

impl Default for CustomThemeConfig {
    fn default() -> Self {
        let mut cfg = Self {
            color_mode: CustomColorMode::Hue,
            hue: 204.0,
            dark_base: true,
            bg_window: RgbColor::from_rgb(0x16, 0x1c, 0x24),
            bg_title: RgbColor::from_rgb(0x1e, 0x26, 0x31),
            bg_nav: RgbColor::from_rgb(0x1a, 0x21, 0x2b),
            bg_card: RgbColor::from_rgb(0x21, 0x2a, 0x36),
            accent: RgbColor::from_rgb(0x20, 0x8f, 0xd8),
            border: RgbColor::from_rgb(0x34, 0x42, 0x52),
            text_primary: RgbColor::from_rgb(0xf4, 0xf7, 0xfa),
            text_muted: RgbColor::from_rgb(0x9a, 0xa8, 0xb8),
            calendar_hac: RgbColor::from_rgb(0x2d, 0xa4, 0x6e),
            calendar_planner: RgbColor::from_rgb(0x9b, 0x6d, 0xff),
            calendar_today: RgbColor::from_rgb(0x20, 0x8f, 0xd8),
            border_radius: 10,
            border_size: 1.0,
            element_padding: 12,
        };
        cfg.apply_hue();
        cfg
    }
}

impl CustomThemeConfig {
    pub fn apply_hue(&mut self) {
        let h = self.hue.rem_euclid(360.0);
        if self.dark_base {
            self.bg_window = hsv_to_rgb(h, 0.28, 0.13);
            self.bg_title = hsv_to_rgb(h, 0.30, 0.19);
            self.bg_nav = hsv_to_rgb(h, 0.28, 0.16);
            self.bg_card = hsv_to_rgb(h, 0.26, 0.20);
            self.accent = hsv_to_rgb(h, 0.78, 0.84);
            self.border = hsv_to_rgb(h, 0.24, 0.30);
            self.text_primary = RgbColor::from_rgb(0xf5, 0xf7, 0xfa);
            self.text_muted = hsv_to_rgb(h, 0.16, 0.70);
        } else {
            self.bg_window = hsv_to_rgb(h, 0.10, 0.96);
            self.bg_title = hsv_to_rgb(h, 0.16, 0.91);
            self.bg_nav = hsv_to_rgb(h, 0.14, 0.93);
            self.bg_card = RgbColor::from_rgb(0xff, 0xff, 0xff);
            self.accent = hsv_to_rgb(h, 0.76, 0.78);
            self.border = hsv_to_rgb(h, 0.18, 0.82);
            self.text_primary = RgbColor::from_rgb(0x18, 0x1a, 0x1f);
            self.text_muted = hsv_to_rgb(h, 0.18, 0.44);
        }
        self.calendar_today = self.accent;
    }

    pub fn apply_preset(&mut self, preset: ThemePreset) {
        self.color_mode = CustomColorMode::CustomColors;
        match preset {
            ThemePreset::Midnight => {
                self.dark_base = true;
                self.bg_window = RgbColor::from_rgb(0x0f, 0x14, 0x20);
                self.bg_title = RgbColor::from_rgb(0x16, 0x1d, 0x2e);
                self.bg_nav = RgbColor::from_rgb(0x13, 0x19, 0x28);
                self.bg_card = RgbColor::from_rgb(0x1a, 0x23, 0x37);
                self.accent = RgbColor::from_rgb(0x3b, 0x82, 0xf6);
                self.border = RgbColor::from_rgb(0x2c, 0x3a, 0x56);
                self.text_primary = RgbColor::from_rgb(0xf1, 0xf5, 0xf9);
                self.text_muted = RgbColor::from_rgb(0x94, 0xa3, 0xb8);
            }
            ThemePreset::Sakura => {
                self.dark_base = false;
                self.bg_window = RgbColor::from_rgb(0xfd, 0xf2, 0xf6);
                self.bg_title = RgbColor::from_rgb(0xf8, 0xdc, 0xe8);
                self.bg_nav = RgbColor::from_rgb(0xfa, 0xe5, 0xee);
                self.bg_card = RgbColor::from_rgb(0xff, 0xff, 0xff);
                self.accent = RgbColor::from_rgb(0xd9, 0x48, 0x82);
                self.border = RgbColor::from_rgb(0xeb, 0xc3, 0xd4);
                self.text_primary = RgbColor::from_rgb(0x2d, 0x18, 0x24);
                self.text_muted = RgbColor::from_rgb(0x7c, 0x52, 0x67);
            }
            ThemePreset::Forest => {
                self.dark_base = true;
                self.bg_window = RgbColor::from_rgb(0x11, 0x1c, 0x16);
                self.bg_title = RgbColor::from_rgb(0x18, 0x29, 0x20);
                self.bg_nav = RgbColor::from_rgb(0x15, 0x22, 0x1b);
                self.bg_card = RgbColor::from_rgb(0x1c, 0x2e, 0x24);
                self.accent = RgbColor::from_rgb(0x34, 0xc7, 0x7b);
                self.border = RgbColor::from_rgb(0x2d, 0x47, 0x38);
                self.text_primary = RgbColor::from_rgb(0xec, 0xf8, 0xf1);
                self.text_muted = RgbColor::from_rgb(0x8e, 0xb2, 0x9c);
            }
            ThemePreset::Amethyst => {
                self.dark_base = true;
                self.bg_window = RgbColor::from_rgb(0x19, 0x14, 0x24);
                self.bg_title = RgbColor::from_rgb(0x24, 0x1c, 0x34);
                self.bg_nav = RgbColor::from_rgb(0x1e, 0x18, 0x2c);
                self.bg_card = RgbColor::from_rgb(0x29, 0x20, 0x3b);
                self.accent = RgbColor::from_rgb(0xa8, 0x6f, 0xf9);
                self.border = RgbColor::from_rgb(0x41, 0x33, 0x5c);
                self.text_primary = RgbColor::from_rgb(0xf5, 0xf2, 0xff);
                self.text_muted = RgbColor::from_rgb(0xaa, 0x9b, 0xc7);
            }
            ThemePreset::Sunset => {
                self.dark_base = true;
                self.bg_window = RgbColor::from_rgb(0x21, 0x15, 0x16);
                self.bg_title = RgbColor::from_rgb(0x30, 0x1e, 0x20);
                self.bg_nav = RgbColor::from_rgb(0x28, 0x19, 0x1b);
                self.bg_card = RgbColor::from_rgb(0x35, 0x22, 0x24);
                self.accent = RgbColor::from_rgb(0xf2, 0x6d, 0x4b);
                self.border = RgbColor::from_rgb(0x52, 0x34, 0x37);
                self.text_primary = RgbColor::from_rgb(0xff, 0xf3, 0xf0);
                self.text_muted = RgbColor::from_rgb(0xc6, 0x9b, 0x95);
            }
            ThemePreset::Ocean => {
                self.dark_base = true;
                self.bg_window = RgbColor::from_rgb(0x0d, 0x1d, 0x24);
                self.bg_title = RgbColor::from_rgb(0x14, 0x2a, 0x34);
                self.bg_nav = RgbColor::from_rgb(0x10, 0x23, 0x2b);
                self.bg_card = RgbColor::from_rgb(0x18, 0x32, 0x3e);
                self.accent = RgbColor::from_rgb(0x14, 0xb8, 0xa6);
                self.border = RgbColor::from_rgb(0x26, 0x4c, 0x5c);
                self.text_primary = RgbColor::from_rgb(0xeb, 0xfa, 0xfc);
                self.text_muted = RgbColor::from_rgb(0x88, 0xb4, 0xc2);
            }
            ThemePreset::Dracula => {
                self.dark_base = true;
                self.bg_window = RgbColor::from_rgb(0x28, 0x2a, 0x36);
                self.bg_title = RgbColor::from_rgb(0x34, 0x37, 0x46);
                self.bg_nav = RgbColor::from_rgb(0x21, 0x22, 0x2c);
                self.bg_card = RgbColor::from_rgb(0x31, 0x34, 0x44);
                self.accent = RgbColor::from_rgb(0xbd, 0x93, 0xf9);
                self.border = RgbColor::from_rgb(0x44, 0x47, 0x5a);
                self.text_primary = RgbColor::from_rgb(0xf8, 0xf8, 0xf2);
                self.text_muted = RgbColor::from_rgb(0xa2, 0xab, 0xc8);
            }
            ThemePreset::LightSky => {
                self.dark_base = false;
                self.bg_window = RgbColor::from_rgb(0xee, 0xf5, 0xfc);
                self.bg_title = RgbColor::from_rgb(0xdc, 0xea, 0xf8);
                self.bg_nav = RgbColor::from_rgb(0xe4, 0xef, 0xfa);
                self.bg_card = RgbColor::from_rgb(0xff, 0xff, 0xff);
                self.accent = RgbColor::from_rgb(0x02, 0x84, 0xc7);
                self.border = RgbColor::from_rgb(0xbf, 0xd4, 0xe8);
                self.text_primary = RgbColor::from_rgb(0x0f, 0x1e, 0x2e);
                self.text_muted = RgbColor::from_rgb(0x4d, 0x67, 0x82);
            }
            ThemePreset::WarmCream => {
                self.dark_base = false;
                self.bg_window = RgbColor::from_rgb(0xf9, 0xf4, 0xea);
                self.bg_title = RgbColor::from_rgb(0xef, 0xe6, 0xd5);
                self.bg_nav = RgbColor::from_rgb(0xf4, 0xec, 0xde);
                self.bg_card = RgbColor::from_rgb(0xff, 0xfd, 0xf9);
                self.accent = RgbColor::from_rgb(0xc2, 0x6d, 0x2d);
                self.border = RgbColor::from_rgb(0xdd, 0xd0, 0xba);
                self.text_primary = RgbColor::from_rgb(0x2b, 0x22, 0x18);
                self.text_muted = RgbColor::from_rgb(0x70, 0x61, 0x50);
            }
        }
        self.calendar_today = self.accent;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeWidgetKind {
    GpaSummary,
    GradesSnapshot,
    UpcomingSchedule,
    CustomNote,
    QuickShortcuts,
}

impl HomeWidgetKind {
    pub const ALL: [HomeWidgetKind; 5] = [
        HomeWidgetKind::GpaSummary,
        HomeWidgetKind::QuickShortcuts,
        HomeWidgetKind::GradesSnapshot,
        HomeWidgetKind::UpcomingSchedule,
        HomeWidgetKind::CustomNote,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::GpaSummary => "GPA Summary Cards",
            Self::GradesSnapshot => "Grades Snapshot",
            Self::UpcomingSchedule => "Upcoming Schedule",
            Self::CustomNote => "Custom Note Banner",
            Self::QuickShortcuts => "Quick Shortcuts",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HomePageConfig {
    pub title: String,
    pub show_district_subtitle: bool,
    pub custom_subtitle: String,
    pub widget_order: Vec<HomeWidgetKind>,
    pub show_gpa_summary: bool,
    pub show_unweighted_gpa: bool,
    pub show_weighted_gpa: bool,
    pub show_grades_snapshot: bool,
    pub show_upcoming_schedule: bool,
    pub show_custom_note: bool,
    pub custom_note_text: String,
    pub show_quick_shortcuts: bool,
    pub shortcut_grades: bool,
    pub shortcut_gpa: bool,
    pub shortcut_planner: bool,
    pub shortcut_calendar: bool,
    pub shortcut_settings: bool,
    pub use_custom_colors: bool,
    pub title_color: RgbColor,
    pub card_bg_color: RgbColor,
    pub unweighted_gpa_color: RgbColor,
    pub weighted_gpa_color: RgbColor,
    pub note_bg_color: RgbColor,
    pub note_text_color: RgbColor,
}

impl Default for HomePageConfig {
    fn default() -> Self {
        Self {
            title: String::new(),
            show_district_subtitle: true,
            custom_subtitle: String::new(),
            widget_order: HomeWidgetKind::ALL.to_vec(),
            show_gpa_summary: true,
            show_unweighted_gpa: true,
            show_weighted_gpa: true,
            show_grades_snapshot: false,
            show_upcoming_schedule: false,
            show_custom_note: false,
            custom_note_text: String::new(),
            show_quick_shortcuts: true,
            shortcut_grades: true,
            shortcut_gpa: true,
            shortcut_planner: true,
            shortcut_calendar: true,
            shortcut_settings: true,
            use_custom_colors: false,
            title_color: RgbColor::from_rgb(0xff, 0xff, 0xff),
            card_bg_color: RgbColor::from_rgb(0x2b, 0x2b, 0x2b),
            unweighted_gpa_color: RgbColor::from_rgb(0x5f, 0xd9, 0x7a),
            weighted_gpa_color: RgbColor::from_rgb(0x6c, 0xb8, 0xff),
            note_bg_color: RgbColor::from_rgb(0x28, 0x35, 0x44),
            note_text_color: RgbColor::from_rgb(0xf4, 0xf7, 0xfa),
        }
    }
}

impl HomePageConfig {
    pub fn ensure_all_widgets_present(&mut self) {
        for kind in HomeWidgetKind::ALL {
            if !self.widget_order.contains(&kind) {
                self.widget_order.push(kind);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonalInfoConfig {
    pub show_in_settings: bool,
    pub show_name: bool,
    pub show_email: bool,
    pub show_grade: bool,
    pub show_name_on_home: bool,
}

impl Default for PersonalInfoConfig {
    fn default() -> Self {
        Self {
            show_in_settings: false,
            show_name: false,
            show_email: false,
            show_grade: false,
            show_name_on_home: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_active: Color32,
    pub accent_text: Color32,
    pub bg_window: Color32,
    pub bg_title: Color32,
    pub bg_nav: Color32,
    pub bg_card: Color32,
    pub bg_card_hover: Color32,
    pub bg_card_active: Color32,
    pub bg_input: Color32,
    pub bg_input_hover: Color32,
    pub bg_secondary: Color32,
    pub bg_secondary_hover: Color32,
    pub bg_secondary_active: Color32,
    pub bg_row_hover: Color32,
    pub bg_row_active: Color32,
    pub bg_ghost_hover: Color32,
    pub bg_nav_active: Color32,
    pub bg_nav_hover: Color32,
    pub bg_popup: Color32,
    pub border: Color32,
    pub border_hover: Color32,
    pub window_border: Color32,
    pub divider: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub text_hint: Color32,
    pub grade_a: Color32,
    pub grade_b: Color32,
    pub grade_d: Color32,
    pub grade_f: Color32,
    pub grade_none_bg: Color32,
    pub grade_none_text: Color32,
    #[allow(dead_code)]
    pub badge_text: Color32,
    pub pct_a: Color32,
    pub pct_b: Color32,
    pub pct_d: Color32,
    pub pct_f: Color32,
    pub changed_border: Color32,
    pub danger_hover: Color32,
    pub card_radius: u8,
    pub button_radius: u8,
    pub border_width: f32,
    pub card_padding: i8,
    pub calendar_hac: Color32,
    pub calendar_planner: Color32,
    pub calendar_today: Color32,
}

fn readable_pct_color(c: Color32, is_dark: bool) -> Color32 {
    if is_dark {
        c
    } else if perceived_luma(c) > 155.0 {
        darken_color(c, 0.62)
    } else {
        c
    }
}

impl ThemePalette {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn for_mode(mode: ThemeMode, accent: Color32) -> Self {
        let custom = CustomThemeConfig::default();
        let grades = GradeColorsConfig {
            apply_to_all_themes: false,
            ..Default::default()
        };
        Self::build(mode, accent, &custom, &grades)
    }

    pub fn build(
        mode: ThemeMode,
        accent: Color32,
        custom: &CustomThemeConfig,
        grades: &GradeColorsConfig,
    ) -> Self {
        let mut palette = match mode {
            ThemeMode::Dark => {
                let accent_hover = darken_color(accent, 0.78);
                let accent_active = darken_color(accent, 0.65);
                Self {
                    is_dark: true,
                    accent,
                    accent_hover,
                    accent_active,
                    accent_text: Color32::WHITE,
                    bg_window: Color32::from_rgb(0x1e, 0x1e, 0x1e),
                    bg_title: Color32::from_rgb(0x2d, 0x2d, 0x2d),
                    bg_nav: Color32::from_rgb(0x25, 0x25, 0x26),
                    bg_card: Color32::from_rgb(0x2b, 0x2b, 0x2b),
                    bg_card_hover: Color32::from_rgb(0x35, 0x35, 0x35),
                    bg_card_active: Color32::from_rgb(0x3e, 0x3e, 0x3e),
                    bg_input: Color32::from_rgb(0x2b, 0x2b, 0x2b),
                    bg_input_hover: Color32::from_rgb(0x33, 0x33, 0x33),
                    bg_secondary: Color32::from_rgb(0x3a, 0x3a, 0x3a),
                    bg_secondary_hover: Color32::from_rgb(0x4a, 0x4a, 0x4a),
                    bg_secondary_active: Color32::from_rgb(0x55, 0x55, 0x55),
                    bg_row_hover: Color32::from_rgb(0x2a, 0x2a, 0x2a),
                    bg_row_active: Color32::from_rgb(0x33, 0x33, 0x33),
                    bg_ghost_hover: Color32::from_rgb(0x3c, 0x3c, 0x3c),
                    bg_nav_active: Color32::from_rgb(0x28, 0x35, 0x44),
                    bg_nav_hover: Color32::from_rgb(0x31, 0x31, 0x34),
                    bg_popup: Color32::from_rgb(0x2b, 0x2b, 0x2b),
                    border: Color32::from_rgb(0x44, 0x44, 0x44),
                    border_hover: Color32::from_rgb(0x60, 0x60, 0x60),
                    window_border: Color32::from_rgb(0x3c, 0x3c, 0x3c),
                    divider: Color32::from_rgb(0x33, 0x33, 0x33),
                    text_primary: Color32::WHITE,
                    text_secondary: Color32::from_rgb(0xcc, 0xcc, 0xcc),
                    text_muted: Color32::from_rgb(0xaa, 0xaa, 0xaa),
                    text_hint: Color32::from_rgb(0x7c, 0x7c, 0x7c),
                    grade_a: Color32::from_rgb(0x5f, 0xd9, 0x7a),
                    grade_b: Color32::from_rgb(0x6c, 0xb8, 0xff),
                    grade_d: Color32::from_rgb(0xf0, 0x8a, 0x5a),
                    grade_f: Color32::from_rgb(0xe5, 0x64, 0x6a),
                    grade_none_bg: Color32::from_rgb(0x44, 0x44, 0x44),
                    grade_none_text: Color32::from_rgb(0xcc, 0xcc, 0xcc),
                    badge_text: Color32::from_rgb(0x11, 0x11, 0x11),
                    pct_a: Color32::from_rgb(0x5f, 0xd9, 0x7a),
                    pct_b: Color32::from_rgb(0x6c, 0xb8, 0xff),
                    pct_d: Color32::from_rgb(0xf0, 0x8a, 0x5a),
                    pct_f: Color32::from_rgb(0xe5, 0x64, 0x6a),
                    changed_border: Color32::from_rgb(0xf0, 0xc0, 0x5a),
                    danger_hover: Color32::from_rgba_unmultiplied(0xe5, 0x64, 0x6a, 40),
                    card_radius: 10,
                    button_radius: 8,
                    border_width: 0.0,
                    card_padding: 12,
                    calendar_hac: Color32::from_rgb(0x28, 0x98, 0x63),
                    calendar_planner: Color32::from_rgb(0x8b, 0x5c, 0xf6),
                    calendar_today: accent,
                }
            }
            ThemeMode::Light => {
                let accent_hover = darken_color(accent, 0.78);
                let accent_active = darken_color(accent, 0.65);
                Self {
                    is_dark: false,
                    accent,
                    accent_hover,
                    accent_active,
                    accent_text: Color32::WHITE,
                    bg_window: Color32::from_rgb(0xf4, 0xf5, 0xf7),
                    bg_title: Color32::from_rgb(0xe8, 0xea, 0xee),
                    bg_nav: Color32::from_rgb(0xec, 0xee, 0xf2),
                    bg_card: Color32::from_rgb(0xff, 0xff, 0xff),
                    bg_card_hover: Color32::from_rgb(0xec, 0xef, 0xf4),
                    bg_card_active: Color32::from_rgb(0xe0, 0xe5, 0xec),
                    bg_input: Color32::from_rgb(0xff, 0xff, 0xff),
                    bg_input_hover: Color32::from_rgb(0xf0, 0xf2, 0xf6),
                    bg_secondary: Color32::from_rgb(0xe2, 0xe5, 0xea),
                    bg_secondary_hover: Color32::from_rgb(0xcf, 0xd4, 0xdc),
                    bg_secondary_active: Color32::from_rgb(0xbf, 0xc6, 0xd0),
                    bg_row_hover: Color32::from_rgb(0xe5, 0xe8, 0xee),
                    bg_row_active: Color32::from_rgb(0xd9, 0xdd, 0xe6),
                    bg_ghost_hover: Color32::from_rgb(0xd7, 0xdb, 0xe2),
                    bg_nav_active: Color32::from_rgb(0xd6, 0xe9, 0xf8),
                    bg_nav_hover: Color32::from_rgb(0xdf, 0xe3, 0xea),
                    bg_popup: Color32::from_rgb(0xff, 0xff, 0xff),
                    border: Color32::from_rgb(0xcf, 0xd4, 0xdc),
                    border_hover: Color32::from_rgb(0xa2, 0xaa, 0xb8),
                    window_border: Color32::from_rgb(0xc5, 0xcb, 0xd5),
                    divider: Color32::from_rgb(0xdc, 0xdf, 0xe6),
                    text_primary: Color32::from_rgb(0x18, 0x1a, 0x1f),
                    text_secondary: Color32::from_rgb(0x3b, 0x40, 0x49),
                    text_muted: Color32::from_rgb(0x5f, 0x66, 0x72),
                    text_hint: Color32::from_rgb(0x8a, 0x91, 0x9e),
                    grade_a: Color32::from_rgb(0x5f, 0xd9, 0x7a),
                    grade_b: Color32::from_rgb(0x6c, 0xb8, 0xff),
                    grade_d: Color32::from_rgb(0xf0, 0x8a, 0x5a),
                    grade_f: Color32::from_rgb(0xe5, 0x64, 0x6a),
                    grade_none_bg: Color32::from_rgb(0xd4, 0xd8, 0xdf),
                    grade_none_text: Color32::from_rgb(0x4a, 0x50, 0x5c),
                    badge_text: Color32::from_rgb(0x11, 0x11, 0x11),
                    pct_a: Color32::from_rgb(0x1d, 0x8f, 0x3c),
                    pct_b: Color32::from_rgb(0x19, 0x67, 0xb8),
                    pct_d: Color32::from_rgb(0xc4, 0x5d, 0x1c),
                    pct_f: Color32::from_rgb(0xc9, 0x32, 0x3a),
                    changed_border: Color32::from_rgb(0xd4, 0x9b, 0x24),
                    danger_hover: Color32::from_rgba_unmultiplied(0xc9, 0x32, 0x3a, 35),
                    card_radius: 10,
                    button_radius: 8,
                    border_width: 1.0,
                    card_padding: 12,
                    calendar_hac: Color32::from_rgb(0x1d, 0x8f, 0x58),
                    calendar_planner: Color32::from_rgb(0x7c, 0x3a, 0xed),
                    calendar_today: accent,
                }
            }
            ThemeMode::Custom => {
                let bg_window = custom.bg_window.to_color32();
                let bg_title = custom.bg_title.to_color32();
                let bg_nav = custom.bg_nav.to_color32();
                let bg_card = custom.bg_card.to_color32();
                let custom_accent = custom.accent.to_color32();
                let border = custom.border.to_color32();
                let text_primary = custom.text_primary.to_color32();
                let text_muted = custom.text_muted.to_color32();

                let is_dark = perceived_luma(bg_window) < 128.0;
                let shift = |c: Color32, amt: f32| -> Color32 {
                    if is_dark {
                        lighten_color(c, amt)
                    } else {
                        darken_color(c, 1.0 - amt)
                    }
                };

                let bg_card_hover = shift(bg_card, 0.08);
                let bg_card_active = shift(bg_card, 0.14);
                let bg_secondary = shift(bg_card, 0.09);
                let bg_secondary_hover = shift(bg_secondary, 0.10);
                let bg_secondary_active = shift(bg_secondary, 0.17);
                let button_radius = if custom.border_radius == 0 {
                    0
                } else {
                    custom.border_radius.saturating_sub(2).max(2)
                };

                let ga = grades.grade_a.to_color32();
                let gb = grades.grade_b.to_color32();
                let gc = grades.grade_c.to_color32();
                let gf = grades.grade_f.to_color32();

                Self {
                    is_dark,
                    accent: custom_accent,
                    accent_hover: darken_color(custom_accent, 0.80),
                    accent_active: darken_color(custom_accent, 0.66),
                    accent_text: contrast_text_for(custom_accent),
                    bg_window,
                    bg_title,
                    bg_nav,
                    bg_card,
                    bg_card_hover,
                    bg_card_active,
                    bg_input: bg_card,
                    bg_input_hover: bg_card_hover,
                    bg_secondary,
                    bg_secondary_hover,
                    bg_secondary_active,
                    bg_row_hover: shift(bg_window, 0.06),
                    bg_row_active: shift(bg_window, 0.11),
                    bg_ghost_hover: shift(bg_title, 0.10),
                    bg_nav_active: blend_color(bg_nav, custom_accent, 0.22),
                    bg_nav_hover: shift(bg_nav, 0.07),
                    bg_popup: bg_card,
                    border,
                    border_hover: shift(border, 0.18),
                    window_border: border,
                    divider: blend_color(bg_window, border, 0.65),
                    text_primary,
                    text_secondary: blend_color(text_primary, text_muted, 0.35),
                    text_muted,
                    text_hint: blend_color(text_muted, bg_window, 0.35),
                    grade_a: ga,
                    grade_b: gb,
                    grade_d: gc,
                    grade_f: gf,
                    grade_none_bg: border,
                    grade_none_text: text_muted,
                    badge_text: contrast_text_for(ga),
                    pct_a: readable_pct_color(ga, is_dark),
                    pct_b: readable_pct_color(gb, is_dark),
                    pct_d: readable_pct_color(gc, is_dark),
                    pct_f: readable_pct_color(gf, is_dark),
                    changed_border: Color32::from_rgb(0xf0, 0xc0, 0x5a),
                    danger_hover: Color32::from_rgba_unmultiplied(gf.r(), gf.g(), gf.b(), 40),
                    card_radius: custom.border_radius,
                    button_radius,
                    border_width: custom.border_size.clamp(0.0, 3.0),
                    card_padding: custom.element_padding.clamp(6, 18),
                    calendar_hac: custom.calendar_hac.to_color32(),
                    calendar_planner: custom.calendar_planner.to_color32(),
                    calendar_today: custom.calendar_today.to_color32(),
                }
            }
        };

        if mode != ThemeMode::Custom && grades.apply_to_all_themes {
            let ga = grades.grade_a.to_color32();
            let gb = grades.grade_b.to_color32();
            let gc = grades.grade_c.to_color32();
            let gf = grades.grade_f.to_color32();
            palette.grade_a = ga;
            palette.grade_b = gb;
            palette.grade_d = gc;
            palette.grade_f = gf;
            palette.pct_a = readable_pct_color(ga, palette.is_dark);
            palette.pct_b = readable_pct_color(gb, palette.is_dark);
            palette.pct_d = readable_pct_color(gc, palette.is_dark);
            palette.pct_f = readable_pct_color(gf, palette.is_dark);
        }

        palette
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hsv_to_rgb_primaries() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), RgbColor::from_rgb(255, 0, 0));
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), RgbColor::from_rgb(0, 255, 0));
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), RgbColor::from_rgb(0, 0, 255));
    }

    #[test]
    fn test_contrast_text_for_light_and_dark() {
        assert_eq!(
            contrast_text_for(Color32::from_rgb(20, 20, 20)),
            Color32::WHITE
        );
        assert_eq!(
            contrast_text_for(Color32::from_rgb(240, 240, 240)),
            Color32::from_rgb(0x11, 0x11, 0x11)
        );
    }

    #[test]
    fn test_custom_theme_hue_and_grade_colors() {
        let mut custom = CustomThemeConfig {
            hue: 320.0,
            dark_base: true,
            ..Default::default()
        };
        custom.apply_hue();
        let grades = GradeColorsConfig {
            apply_to_all_themes: true,
            grade_a: RgbColor::from_rgb(0x10, 0xd0, 0x90),
            ..Default::default()
        };

        let custom_palette = ThemePalette::build(
            ThemeMode::Custom,
            DEFAULT_ACCENT_BLUE,
            &custom,
            &grades,
        );
        assert!(custom_palette.is_dark);
        assert_eq!(custom_palette.grade_a, Color32::from_rgb(0x10, 0xd0, 0x90));

        let dark_palette = ThemePalette::build(
            ThemeMode::Dark,
            DEFAULT_ACCENT_BLUE,
            &custom,
            &grades,
        );
        assert_eq!(dark_palette.grade_a, Color32::from_rgb(0x10, 0xd0, 0x90));
    }
}
