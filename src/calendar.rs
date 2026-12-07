use crate::models::{Course, HomeworkItem};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SimpleDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl SimpleDate {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=12).contains(&month) || day < 1 || day > Self::days_in_month(year, month) {
            return None;
        }
        Some(Self { year, month, day })
    }

    pub fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
    }

    pub fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if Self::is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
            _ => 30,
        }
    }

    pub fn month_name(month: u8) -> &'static str {
        match month {
            1 => "January",
            2 => "February",
            3 => "March",
            4 => "April",
            5 => "May",
            6 => "June",
            7 => "July",
            8 => "August",
            9 => "September",
            10 => "October",
            11 => "November",
            12 => "December",
            _ => "",
        }
    }

    pub fn prev_month(year: i32, month: u8) -> (i32, u8) {
        if month <= 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        }
    }

    pub fn next_month(year: i32, month: u8) -> (i32, u8) {
        if month >= 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        }
    }

    /// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
    pub fn days_from_civil(&self) -> i64 {
        let mut y = self.year as i64;
        let m = self.month as i64;
        let d = self.day as i64;
        if m <= 2 {
            y -= 1;
        }
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn from_days(z: i64) -> Self {
        let z = z + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = mp + if mp < 10 { 3 } else { -9 };
        let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
        Self {
            year,
            month: m as u8,
            day: d as u8,
        }
    }

    pub fn add_days(&self, delta: i64) -> Self {
        Self::from_days(self.days_from_civil() + delta)
    }

    /// 0 = Sunday, 1 = Monday, ..., 6 = Saturday.
    pub fn weekday(&self) -> u8 {
        // 1970-01-01 was a Thursday (4).
        (self.days_from_civil() + 4).rem_euclid(7) as u8
    }

    pub fn weekday_short(&self) -> &'static str {
        match self.weekday() {
            0 => "Sun",
            1 => "Mon",
            2 => "Tue",
            3 => "Wed",
            4 => "Thu",
            5 => "Fri",
            6 => "Sat",
            _ => "",
        }
    }

    pub fn format_iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[cfg(windows)]
pub fn today_local() -> SimpleDate {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
    }

    let mut st = SystemTimeWin {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    SimpleDate::new(st.year as i32, st.month as u8, st.day as u8)
        .unwrap_or(SimpleDate {
            year: 2026,
            month: 1,
            day: 1,
        })
}

#[cfg(unix)]
pub fn today_local() -> SimpleDate {
    let mut now: libc::time_t = 0;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let local_ok = unsafe {
        libc::time(&mut now);
        !libc::localtime_r(&now, &mut tm).is_null()
    };
    if local_ok {
        if let Some(d) = SimpleDate::new(
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u8,
            tm.tm_mday as u8,
        ) {
            return d;
        }
    }

    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    SimpleDate::from_days(secs.div_euclid(86_400))
}

#[cfg(not(any(windows, unix)))]
pub fn today_local() -> SimpleDate {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    SimpleDate::from_days(secs.div_euclid(86_400))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalendarSource {
    HacCalendar,
    HacAssignment,
    Planner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub date: SimpleDate,
    pub title: String,
    pub subtitle: String,
    pub time_label: String,
    pub source: CalendarSource,
    pub done: bool,
    pub homework_id: Option<u64>,
    pub course_index: Option<usize>,
    pub color_seed: u8,
}

fn normalize_two_digit_year(y: i32, reference_year: i32) -> i32 {
    if y < 100 {
        let century = (reference_year / 100) * 100;
        century + y
    } else {
        y
    }
}

fn parse_month_name(token: &str) -> Option<u8> {
    let lower = token.trim_end_matches('.').to_ascii_lowercase();
    match lower.as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "sept" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        _ => None,
    }
}

pub fn parse_hac_date(raw: &str, reference: SimpleDate) -> Option<SimpleDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // ASP.NET JSON date: /Date(1733529600000)/ or /Date(1733529600000-0600)/
    if let Some(rest) = trimmed.strip_prefix("/Date(")
        && let Some(inner) = rest.strip_suffix(")/")
    {
        let millis_str: String = inner
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '-')
            .collect();
        if let Ok(ms) = millis_str.parse::<i64>() {
            return Some(SimpleDate::from_days(ms.div_euclid(86_400_000)));
        }
    }

    // ISO date prefix: YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS...
    let date_part = trimmed.split(['T', ' ']).next().unwrap_or(trimmed);
    if date_part.len() >= 8 && date_part.contains('-') {
        let parts: Vec<&str> = date_part.split('-').collect();
        if parts.len() == 3
            && parts[0].len() == 4
            && let (Ok(y), Ok(m), Ok(d)) = (
                parts[0].parse::<i32>(),
                parts[1].parse::<u8>(),
                parts[2].parse::<u8>(),
            )
            && let Some(date) = SimpleDate::new(y, m, d)
        {
            return Some(date);
        }
    }

    // US slash or dash date: MM/DD/YYYY, M/D/YY, MM/DD, MM-DD-YYYY
    let clean_sep = date_part.replace('-', "/");
    if clean_sep.contains('/') {
        let parts: Vec<&str> = clean_sep.split('/').collect();
        if parts.len() == 3
            && let (Ok(m), Ok(d), Ok(y)) = (
                parts[0].parse::<u8>(),
                parts[1].parse::<u8>(),
                parts[2].parse::<i32>(),
            )
        {
            let year = normalize_two_digit_year(y, reference.year);
            if let Some(date) = SimpleDate::new(year, m, d) {
                return Some(date);
            }
        } else if parts.len() == 2
            && let (Ok(m), Ok(d)) = (parts[0].parse::<u8>(), parts[1].parse::<u8>())
            && let Some(date) = SimpleDate::new(reference.year, m, d)
        {
            return Some(date);
        }
    }

    // Month name formats: "Dec 6, 2026", "December 6", "6 Dec 2026"
    let tokens: Vec<String> = trimmed
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();

    if tokens.len() >= 2 {
        if let Some(month) = parse_month_name(&tokens[0])
            && let Ok(day) = tokens[1]
                .trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse::<u8>()
        {
            let year = tokens
                .get(2)
                .and_then(|t| t.parse::<i32>().ok())
                .map(|y| normalize_two_digit_year(y, reference.year))
                .unwrap_or(reference.year);
            if let Some(date) = SimpleDate::new(year, month, day) {
                return Some(date);
            }
        }

        if let Some(month) = parse_month_name(&tokens[1])
            && let Ok(day) = tokens[0]
                .trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse::<u8>()
        {
            let year = tokens
                .get(2)
                .and_then(|t| t.parse::<i32>().ok())
                .map(|y| normalize_two_digit_year(y, reference.year))
                .unwrap_or(reference.year);
            if let Some(date) = SimpleDate::new(year, month, day) {
                return Some(date);
            }
        }
    }

    None
}

fn parse_weekday_name(token: &str) -> Option<u8> {
    match token.trim_end_matches('.').to_ascii_lowercase().as_str() {
        "sun" | "sunday" => Some(0),
        "mon" | "monday" => Some(1),
        "tue" | "tues" | "tuesday" => Some(2),
        "wed" | "weds" | "wednesday" => Some(3),
        "thu" | "thur" | "thurs" | "thursday" => Some(4),
        "fri" | "friday" => Some(5),
        "sat" | "saturday" => Some(6),
        _ => None,
    }
}

pub fn parse_planner_due_date(raw: &str, today: SimpleDate) -> Option<SimpleDate> {
    if let Some(d) = parse_hac_date(raw, today) {
        return Some(d);
    }

    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }

    match lower.as_str() {
        "today" | "tod" => return Some(today),
        "tomorrow" | "tmrw" | "tom" => return Some(today.add_days(1)),
        "yesterday" => return Some(today.add_days(-1)),
        _ => {}
    }

    if let Some(rest) = lower.strip_prefix("next ")
        && let Some(target_wd) = parse_weekday_name(rest.trim())
    {
        let diff = (target_wd as i64 - today.weekday() as i64).rem_euclid(7);
        let delta = if diff == 0 { 7 } else { diff + 7 };
        return Some(today.add_days(delta));
    }

    let first_word = lower.split_whitespace().next().unwrap_or("");
    if let Some(target_wd) = parse_weekday_name(first_word) {
        let diff = (target_wd as i64 - today.weekday() as i64).rem_euclid(7);
        return Some(today.add_days(diff));
    }

    None
}

pub fn color_seed_for(text: &str) -> u8 {
    let mut hash: u32 = 2166136261;
    for b in text.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    (hash % 255) as u8
}

fn source_sort_rank(source: CalendarSource) -> u8 {
    match source {
        CalendarSource::HacCalendar => 0,
        CalendarSource::HacAssignment => 1,
        CalendarSource::Planner => 2,
    }
}

pub fn build_merged_calendar_events(
    hac_calendar: &[CalendarEvent],
    courses: &[Course],
    homework: &[HomeworkItem],
    today: SimpleDate,
) -> (Vec<CalendarEvent>, Vec<u64>) {
    let mut events = Vec::new();
    let mut seen: HashSet<(SimpleDate, String)> = HashSet::new();

    for ev in hac_calendar {
        let key = (ev.date, ev.title.trim().to_ascii_lowercase());
        seen.insert(key);
        events.push(ev.clone());
    }

    for (course_idx, course) in courses.iter().enumerate() {
        let course_label = if !course.title.is_empty() {
            course.title.as_str()
        } else if !course.full_name.is_empty() {
            course.full_name.as_str()
        } else {
            "Course"
        };
        let seed = color_seed_for(course_label);

        for a in &course.assignments {
            let Some(due) = parse_hac_date(&a.due_date, today) else {
                continue;
            };
            let title = if a.name.trim().is_empty() {
                "Assignment".to_string()
            } else {
                a.name.trim().to_string()
            };
            let key = (due, title.to_ascii_lowercase());
            if !seen.insert(key) {
                continue;
            }

            let mut parts = vec![course_label.to_string()];
            if !a.category.trim().is_empty() {
                parts.push(a.category.trim().to_string());
            }
            if !a.score_text.trim().is_empty() {
                parts.push(a.score_text.trim().to_string());
            }

            events.push(CalendarEvent {
                date: due,
                title,
                subtitle: parts.join(" • "),
                time_label: String::new(),
                source: CalendarSource::HacAssignment,
                done: false,
                homework_id: None,
                course_index: Some(course_idx),
                color_seed: seed,
            });
        }
    }

    let mut unscheduled_planner_ids = Vec::new();
    for hw in homework {
        let Some(due) = parse_planner_due_date(&hw.due_date, today) else {
            unscheduled_planner_ids.push(hw.id);
            continue;
        };
        let subtitle = if hw.course.trim().is_empty() {
            "Planner".to_string()
        } else {
            format!("Planner • {}", hw.course.trim())
        };
        events.push(CalendarEvent {
            date: due,
            title: hw.title.clone(),
            subtitle,
            time_label: String::new(),
            source: CalendarSource::Planner,
            done: hw.done,
            homework_id: Some(hw.id),
            course_index: None,
            color_seed: 0,
        });
    }

    events.sort_by(|a, b| {
        a.date
            .cmp(&b.date)
            .then_with(|| source_sort_rank(a.source).cmp(&source_sort_rank(b.source)))
            .then_with(|| a.done.cmp(&b.done))
            .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
    });

    (events, unscheduled_planner_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Assignment;

    #[test]
    fn test_simple_date_civil_round_trip_and_weekday() {
        let d = SimpleDate::new(2026, 12, 6).unwrap();
        assert_eq!(d.weekday(), 0); // 2026-12-06 is Sunday
        assert_eq!(d.weekday_short(), "Sun");
        assert_eq!(SimpleDate::from_days(d.days_from_civil()), d);

        let leap = SimpleDate::new(2024, 2, 29).unwrap();
        assert_eq!(leap.add_days(1), SimpleDate::new(2024, 3, 1).unwrap());
        assert!(SimpleDate::new(1900, 2, 29).is_none());
        assert!(SimpleDate::new(2000, 2, 29).is_some());

        assert_eq!(SimpleDate::prev_month(2026, 1), (2025, 12));
        assert_eq!(SimpleDate::next_month(2026, 12), (2027, 1));
    }

    #[test]
    fn test_parse_hac_date_formats() {
        let ref_date = SimpleDate::new(2026, 12, 6).unwrap();
        assert_eq!(
            parse_hac_date("12/15/2026", ref_date),
            SimpleDate::new(2026, 12, 15)
        );
        assert_eq!(
            parse_hac_date("2026-12-18T14:30:00", ref_date),
            SimpleDate::new(2026, 12, 18)
        );
        // 2024-12-07 00:00:00 UTC = 1733529600000 ms
        assert_eq!(
            parse_hac_date("/Date(1733529600000)/", ref_date),
            SimpleDate::new(2024, 12, 7)
        );
        assert_eq!(
            parse_hac_date("Dec 15, 2026", ref_date),
            SimpleDate::new(2026, 12, 15)
        );
    }

    #[test]
    fn test_parse_planner_due_date_natural_and_explicit() {
        let sunday = SimpleDate::new(2026, 12, 6).unwrap();
        assert_eq!(parse_planner_due_date("Today", sunday), Some(sunday));
        assert_eq!(
            parse_planner_due_date("tomorrow", sunday),
            SimpleDate::new(2026, 12, 7)
        );
        assert_eq!(
            parse_planner_due_date("Fri", sunday),
            SimpleDate::new(2026, 12, 11)
        );
        assert_eq!(
            parse_planner_due_date("12/20", sunday),
            SimpleDate::new(2026, 12, 20)
        );
        assert_eq!(parse_planner_due_date("whenever", sunday), None);
    }

    #[test]
    fn test_build_merged_calendar_events_dedups_and_tracks_unscheduled() {
        let today = SimpleDate::new(2026, 12, 6).unwrap();
        let hac_calendar = vec![CalendarEvent {
            date: SimpleDate::new(2026, 12, 10).unwrap(),
            title: "Chapter 5 Quiz".into(),
            subtitle: "AP Biology".into(),
            time_label: "All day".into(),
            source: CalendarSource::HacCalendar,
            done: false,
            homework_id: None,
            course_index: None,
            color_seed: 1,
        }];
        let courses = vec![Course {
            full_name: "SCI 101 - 1 AP Biology".into(),
            code: "SCI 101 - 1".into(),
            title: "AP Biology".into(),
            average: Some(95.0),
            categories: vec![],
            assignments: vec![
                Assignment {
                    name: "Chapter 5 Quiz".into(),
                    category: "Quiz".into(),
                    due_date: "12/10/2026".into(),
                    earned: None,
                    score_text: String::new(),
                    possible: Some(100.0),
                },
                Assignment {
                    name: "Lab Report".into(),
                    category: "Major".into(),
                    due_date: "12/12/2026".into(),
                    earned: Some(98.0),
                    score_text: "98 / 100".into(),
                    possible: Some(100.0),
                },
            ],
        }];
        let homework = vec![
            HomeworkItem {
                id: 1,
                title: "Read Ch 6".into(),
                course: "Bio".into(),
                due_date: "Fri".into(),
                done: false,
            },
            HomeworkItem {
                id: 2,
                title: "Clean desk".into(),
                course: String::new(),
                due_date: "soon".into(),
                done: false,
            },
        ];

        let (merged, unscheduled) =
            build_merged_calendar_events(&hac_calendar, &courses, &homework, today);
        assert_eq!(merged.len(), 3);
        assert_eq!(unscheduled, vec![2]);
        assert_eq!(merged[0].source, CalendarSource::HacCalendar);
        assert_eq!(merged[1].source, CalendarSource::Planner);
        assert_eq!(merged[2].source, CalendarSource::HacAssignment);
    }
}
