use crate::calendar::{
    color_seed_for, parse_hac_date, today_local, CalendarEvent, CalendarSource, SimpleDate,
};
use crate::models::{
    Assignment, Category, Course, MarkingPeriod, StudentProfile, TranscriptCourse, TranscriptData,
    TranscriptGpaEntry,
};
use directories::ProjectDirs;
use regex::Regex;
use reqwest::Client;
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};
use scraper::{ElementRef, Html, Node, Selector};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use thiserror::Error;
use url::Url;

const LOGIN_PATH: &str = "/HomeAccess/Account/LogOn";
const ASSIGNMENT_PATH: &str = "/HomeAccess/Content/Student/Assignments.aspx";
const TRANSCRIPT_PATH: &str = "/HomeAccess/Content/Student/Transcript.aspx";
const TRANSCRIPT_WRAPPER_PATH: &str = "/HomeAccess/Grades/Transcript";
const REGISTRATION_PATH: &str = "/HomeAccess/Content/Student/Registration.aspx";
const DEMOGRAPHIC_WRAPPER_PATH: &str = "/HomeAccess/Registration/Demographic";
const CALENDAR_PATH: &str = "/HomeAccess/Home/Calendar";
const CALENDAR_CONTENT_PATH: &str = "/HomeAccess/Content/Student/Calendar.aspx";
const CALENDAR_EVENTS_FALLBACK_PATHS: &[&str] = &[
    "/HomeAccess/Home/GetCalendarEvents",
    "/HomeAccess/Home/CalendarEvents",
    "/HomeAccess/Calendar/GetEvents",
];
const WEEKVIEW_PATH: &str = "/HomeAccess/Home/WeekView";

pub struct HacData {
    pub courses: Vec<Course>,
    pub marking_periods: Vec<MarkingPeriod>,
    pub current_marking_period: Option<String>,
    pub selected_marking_period: Option<String>,
    pub selected_courses: Option<Vec<Course>>,
    pub transcript: TranscriptData,
    pub calendar_events: Vec<CalendarEvent>,
    pub profile: StudentProfile,
}

pub struct MarkingPeriodGrades {
    pub requested_value: String,
    pub active_value: Option<String>,
    pub marking_periods: Vec<MarkingPeriod>,
    pub courses: Vec<Course>,
}

#[derive(Debug, Error)]
pub enum HacError {
    #[error("Invalid URL: {0}")]
    InvalidUrl(#[from] url::ParseError),
    #[error("Network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Could not find the login form. Is the URL right?")]
    MissingLoginForm,
    #[error("Session expired. Please enter your username and password.")]
    SessionExpired,
    #[error("Login failed: {0}")]
    LoginFailed(String),
    #[error("Could not switch marking period: {0}")]
    MarkingPeriodUnavailable(String),
}

pub struct HacClient {
    client: Client,
    cookie_store: Arc<CookieStoreMutex>,
    cookie_path: Option<PathBuf>,
}

impl HacClient {
    pub fn new() -> Self {
        let cookie_path = ProjectDirs::from("com", "kohifish", "GradeMenu")
            .map(|dirs| dirs.data_local_dir().join("cookies.json"));

        let store = cookie_path
            .as_ref()
            .and_then(|path| File::open(path).ok())
            .and_then(|file| {
                let reader = BufReader::new(file);
                cookie_store::serde::json::load(reader).ok()
            })
            .unwrap_or_else(CookieStore::default);

        let cookie_store = Arc::new(CookieStoreMutex::new(store));
        let client = Client::builder()
            .cookie_provider(Arc::clone(&cookie_store))
            .pool_max_idle_per_host(1)
            .pool_idle_timeout(std::time::Duration::from_secs(15))
            .tcp_nodelay(true)
            .build()
            .expect("failed to build reqwest client");

        Self {
            client,
            cookie_store,
            cookie_path,
        }
    }

    pub fn save_cookies(&self) {
        let Some(path) = &self.cookie_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(file) = File::create(path) {
            let mut writer = BufWriter::new(file);
            if let Ok(store) = self.cookie_store.lock() {
                let _ = cookie_store::serde::json::save(&store, &mut writer);
            }
        }
    }

    pub async fn fetch_grades(
        &self,
        base_url: &str,
        user: &str,
        pass: &str,
        requested_mp: Option<&str>,
    ) -> Result<HacData, HacError> {
        let base = base_url.trim_end_matches('/');
        let assignments_url = format!("{base}{ASSIGNMENT_PATH}");

        let (
            mut courses,
            marking_periods,
            current_marking_period,
            selected_marking_period,
            selected_courses,
        ) = {
            let mut html = self.client.get(&assignments_url).send().await?.text().await?;
            if has_password_input(&html) {
                if user.trim().is_empty() || pass.is_empty() {
                    return Err(HacError::SessionExpired);
                }
                self.login(base, user, pass).await?;
                html = self.client.get(&assignments_url).send().await?.text().await?;
            }

            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-assignments.html", &html);
            }

            let courses = parse_assignments_html(&html);
            let (marking_periods, current_marking_period) = parse_marking_periods(&html);

            let mut selected_marking_period = current_marking_period.clone();
            let mut selected_courses = None;

            if let Some(req) = requested_mp {
                let target = resolve_marking_period_value(&marking_periods, req);
                if current_marking_period.as_deref() != Some(target.as_str())
                    && !target.is_empty()
                    && let Ok((action, fields)) =
                        extract_assignments_postback_form(&html, &assignments_url, &target)
                {
                    let post_html = self.client.post(&action).form(&fields).send().await?.text().await?;
                    if has_password_input(&post_html) {
                        return Err(HacError::SessionExpired);
                    }
                    let (_, post_selected) = parse_marking_periods(&post_html);
                    let mut parsed = parse_assignments_html(&post_html);
                    parsed.shrink_to_fit();
                    selected_courses = Some(parsed);
                    selected_marking_period = post_selected.or(Some(target));
                }
            }

            (
                courses,
                marking_periods,
                current_marking_period,
                selected_marking_period,
                selected_courses,
            )
        };

        let mut transcript = self.fetch_transcript(base).await;
        let mut calendar_events = self.fetch_calendar(base).await;
        let profile = self.fetch_demographic(base).await;

        courses.shrink_to_fit();
        transcript.courses.shrink_to_fit();
        calendar_events.shrink_to_fit();

        self.save_cookies();
        Ok(HacData {
            courses,
            marking_periods,
            current_marking_period,
            selected_marking_period,
            selected_courses,
            transcript,
            calendar_events,
            profile,
        })
    }

    pub async fn fetch_marking_period(
        &self,
        base_url: &str,
        user: &str,
        pass: &str,
        run_value: &str,
    ) -> Result<MarkingPeriodGrades, HacError> {
        let base = base_url.trim_end_matches('/');
        let assignments_url = format!("{base}{ASSIGNMENT_PATH}");

        let mut html = self.client.get(&assignments_url).send().await?.text().await?;
        if has_password_input(&html) {
            if user.trim().is_empty() || pass.is_empty() {
                return Err(HacError::SessionExpired);
            }
            self.login(base, user, pass).await?;
            html = self.client.get(&assignments_url).send().await?.text().await?;
        }

        let (initial_periods, initial_selected) = parse_marking_periods(&html);
        let target = resolve_marking_period_value(&initial_periods, run_value);

        if initial_selected.as_deref() == Some(target.as_str()) {
            self.save_cookies();
            return Ok(MarkingPeriodGrades {
                requested_value: run_value.to_string(),
                active_value: initial_selected,
                marking_periods: initial_periods,
                courses: parse_assignments_html(&html),
            });
        }

        let (action, fields) =
            extract_assignments_postback_form(&html, &assignments_url, &target)?;
        let post_html = self.client.post(&action).form(&fields).send().await?.text().await?;
        if has_password_input(&post_html) {
            return Err(HacError::SessionExpired);
        }

        if std::env::var_os("DEV").is_some() {
            let _ = fs::write("debug-assignments-mp.html", &post_html);
        }

        let (post_periods, post_selected) = parse_marking_periods(&post_html);
        let courses = parse_assignments_html(&post_html);
        let marking_periods = if post_periods.is_empty() {
            initial_periods
        } else {
            post_periods
        };

        self.save_cookies();
        Ok(MarkingPeriodGrades {
            requested_value: run_value.to_string(),
            active_value: post_selected.or(Some(target)),
            marking_periods,
            courses,
        })
    }

    async fn fetch_transcript(&self, base_url: &str) -> TranscriptData {
        let direct_url = format!("{base_url}{TRANSCRIPT_PATH}");
        if let Ok(resp) = self.client.get(&direct_url).send().await
            && resp.status().is_success()
            && let Ok(html) = resp.text().await
            && !has_password_input(&html)
        {
            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-transcript.html", &html);
            }
            let data = parse_transcript_html(&html);
            if !data.courses.is_empty() || data.total_credits > 0.0 || !data.gpa_entries.is_empty()
            {
                return data;
            }
        }

        let wrapper_url = format!("{base_url}{TRANSCRIPT_WRAPPER_PATH}");
        let Ok(wrapper_resp) = self.client.get(&wrapper_url).send().await else {
            return TranscriptData::default();
        };
        if !wrapper_resp.status().is_success() {
            return TranscriptData::default();
        }
        let Ok(wrapper_html) = wrapper_resp.text().await else {
            return TranscriptData::default();
        };
        if has_password_input(&wrapper_html) {
            return TranscriptData::default();
        }

        if let Some(iframe_src) = extract_transcript_iframe_src(&wrapper_html)
            && let Ok(base_parsed) = Url::parse(&wrapper_url)
            && let Ok(resolved) = base_parsed.join(&iframe_src)
            && let Ok(frame_resp) = self.client.get(resolved).send().await
            && frame_resp.status().is_success()
            && let Ok(frame_html) = frame_resp.text().await
            && !has_password_input(&frame_html)
        {
            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-transcript.html", &frame_html);
            }
            return parse_transcript_html(&frame_html);
        }

        parse_transcript_html(&wrapper_html)
    }

    async fn fetch_demographic(&self, base_url: &str) -> StudentProfile {
        let direct_url = format!("{base_url}{REGISTRATION_PATH}");
        if let Ok(resp) = self.client.get(&direct_url).send().await
            && resp.status().is_success()
            && let Ok(html) = resp.text().await
            && !has_password_input(&html)
        {
            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-demographic.html", &html);
            }
            let profile = parse_demographic_html(&html);
            if !profile.is_empty() {
                return profile;
            }
        }

        let wrapper_url = format!("{base_url}{DEMOGRAPHIC_WRAPPER_PATH}");
        let Ok(wrapper_resp) = self.client.get(&wrapper_url).send().await else {
            return StudentProfile::default();
        };
        if !wrapper_resp.status().is_success() {
            return StudentProfile::default();
        }
        let Ok(wrapper_html) = wrapper_resp.text().await else {
            return StudentProfile::default();
        };
        if has_password_input(&wrapper_html) {
            return StudentProfile::default();
        }
        if std::env::var_os("DEV").is_some() {
            let _ = fs::write("debug-demographic.html", &wrapper_html);
        }

        if let Some(iframe_src) = extract_demographic_iframe_src(&wrapper_html)
            && let Ok(base_parsed) = Url::parse(&wrapper_url)
            && let Ok(resolved) = base_parsed.join(&iframe_src)
            && let Ok(frame_resp) = self.client.get(resolved).send().await
            && frame_resp.status().is_success()
            && let Ok(frame_html) = frame_resp.text().await
            && !has_password_input(&frame_html)
        {
            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-demographic.html", &frame_html);
            }
            let mut profile = parse_demographic_html(&frame_html);
            if profile.name.is_empty()
                && let Some(banner_name) = extract_banner_student_name(&wrapper_html)
            {
                profile.name = banner_name;
            }
            return profile;
        }

        let mut profile = parse_demographic_html(&wrapper_html);
        if profile.name.is_empty()
            && let Some(banner_name) = extract_banner_student_name(&wrapper_html)
        {
            profile.name = banner_name;
        }
        profile
    }

    async fn fetch_calendar(&self, base_url: &str) -> Vec<CalendarEvent> {
        let today = today_local();
        let start = today.add_days(-60);
        let end = today.add_days(120);

        let mut calendar_html = String::new();
        let mut page_url = format!("{base_url}{CALENDAR_PATH}");
        for path in [CALENDAR_PATH, CALENDAR_CONTENT_PATH] {
            let candidate = format!("{base_url}{path}");
            if let Ok(resp) = self.client.get(&candidate).send().await
                && resp.status().is_success()
                && let Ok(html) = resp.text().await
                && !has_password_input(&html)
            {
                calendar_html = html;
                page_url = candidate;
                break;
            }
        }

        if !calendar_html.is_empty() {
            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-calendar.html", &calendar_html);
            }

            if let Some(iframe_src) = extract_calendar_iframe_src(&calendar_html)
                && let Ok(base_parsed) = Url::parse(&page_url)
                && let Ok(resolved) = base_parsed.join(&iframe_src)
                && let Ok(frame_resp) = self.client.get(resolved.clone()).send().await
                && frame_resp.status().is_success()
                && let Ok(frame_html) = frame_resp.text().await
                && !has_password_input(&frame_html)
            {
                calendar_html = frame_html;
                page_url = resolved.to_string();
            }

            let mut candidate_urls = Vec::new();
            if let Ok(base_parsed) = Url::parse(&page_url) {
                for rel in extract_calendar_events_urls(&calendar_html) {
                    if let Ok(resolved) = base_parsed.join(&rel) {
                        candidate_urls.push(resolved.to_string());
                    }
                }
            }
            for fallback in CALENDAR_EVENTS_FALLBACK_PATHS {
                let full = format!("{base_url}{fallback}");
                if !candidate_urls.contains(&full) {
                    candidate_urls.push(full);
                }
            }

            for endpoint in candidate_urls {
                let events = self
                    .fetch_calendar_json_events(&endpoint, start, end, today)
                    .await;
                if !events.is_empty() {
                    return events;
                }
            }

            let html_events = parse_calendar_html(&calendar_html, today);
            if !html_events.is_empty() {
                return html_events;
            }
        }

        let weekview_url = format!("{base_url}{WEEKVIEW_PATH}");
        if let Ok(resp) = self.client.get(&weekview_url).send().await
            && resp.status().is_success()
            && let Ok(week_html) = resp.text().await
            && !has_password_input(&week_html)
        {
            if std::env::var_os("DEV").is_some() {
                let _ = fs::write("debug-weekview.html", &week_html);
            }
            return parse_weekview_html(&week_html, today);
        }

        Vec::new()
    }

    async fn fetch_calendar_json_events(
        &self,
        endpoint: &str,
        start: SimpleDate,
        end: SimpleDate,
        reference: SimpleDate,
    ) -> Vec<CalendarEvent> {
        let Ok(mut url) = Url::parse(endpoint) else {
            return Vec::new();
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("start", &start.format_iso());
            pairs.append_pair("end", &end.format_iso());
        }

        let Ok(resp) = self
            .client
            .get(url)
            .header("X-Requested-With", "XMLHttpRequest")
            .send()
            .await
        else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(body) = resp.text().await else {
            return Vec::new();
        };
        if std::env::var_os("DEV").is_some() && body.trim_start().starts_with(['[', '{']) {
            let _ = fs::write("debug-calendar-events.json", &body);
        }
        parse_calendar_json(&body, reference)
    }

    async fn login(&self, base_url: &str, user: &str, pass: &str) -> Result<(), HacError> {
        let login_url = format!("{base_url}{LOGIN_PATH}");
        let login_html = self.client.get(&login_url).send().await?.text().await?;

        let (action, fields) = extract_login_form(&login_html, &login_url, user, pass)?;

        let resp = self.client.post(&action).form(&fields).send().await?;
        let html = resp.text().await?;

        if std::env::var_os("DEV").is_some() {
            let _ = fs::write("debug-login.html", &html);
        }

        if has_password_input(&html) {
            let msg = extract_validation_error(&html);
            let reason = if msg.is_empty() {
                "HAC gave no message".to_string()
            } else {
                msg
            };
            return Err(HacError::LoginFailed(reason));
        }

        self.save_cookies();
        Ok(())
    }
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn to_number(text: &str) -> Option<f64> {
    let filtered: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    if filtered.is_empty() {
        None
    } else {
        filtered.parse::<f64>().ok()
    }
}

fn has_password_input(html: &str) -> bool {
    let doc = Html::parse_document(html);
    let sel = Selector::parse(r#"input[type="password"]"#).unwrap();
    doc.select(&sel).next().is_some()
}

fn extract_validation_error(html: &str) -> String {
    let doc = Html::parse_document(html);
    let sel = Selector::parse(".validation-summary-errors, .field-validation-error").unwrap();
    let combined = doc
        .select(&sel)
        .map(|el| el.text().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ");
    clean(&combined)
}

fn extract_login_form(
    html: &str,
    login_url: &str,
    user: &str,
    pass: &str,
) -> Result<(String, Vec<(String, String)>), HacError> {
    let doc = Html::parse_document(html);
    let form_sel = Selector::parse("form").unwrap();
    let pass_sel = Selector::parse(r#"input[type="password"]"#).unwrap();
    let input_sel = Selector::parse("input[name]").unwrap();
    let select_sel = Selector::parse("select[name]").unwrap();
    let option_sel = Selector::parse("option").unwrap();

    let form = doc
        .select(&form_sel)
        .find(|f| f.select(&pass_sel).next().is_some())
        .ok_or(HacError::MissingLoginForm)?;

    let mut map: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut set_field = |name: String, val: String| {
        if !map.contains_key(&name) {
            order.push(name.clone());
        }
        map.insert(name, val);
    };

    let mut detected_user_field: Option<String> = None;
    let mut fallback_text_field: Option<String> = None;

    for el in form.select(&input_sel) {
        let Some(name) = el.value().attr("name") else {
            continue;
        };
        let input_type = el.value().attr("type").unwrap_or("text").to_lowercase();
        if matches!(input_type.as_str(), "submit" | "button" | "image") {
            continue;
        }
        if matches!(input_type.as_str(), "checkbox" | "radio")
            && el.value().attr("checked").is_none()
        {
            continue;
        }

        if detected_user_field.is_none() && name.to_lowercase().contains("user") {
            detected_user_field = Some(name.to_string());
        }
        if fallback_text_field.is_none() && input_type == "text" {
            fallback_text_field = Some(name.to_string());
        }

        let val = el.value().attr("value").unwrap_or("").to_string();
        set_field(name.to_string(), val);
    }

    for el in form.select(&select_sel) {
        let Some(name) = el.value().attr("name") else {
            continue;
        };
        let selected = el
            .select(&option_sel)
            .find(|opt| opt.value().attr("selected").is_some())
            .or_else(|| el.select(&option_sel).next());
        let val = selected
            .and_then(|opt| opt.value().attr("value"))
            .unwrap_or("")
            .to_string();
        set_field(name.to_string(), val);
    }

    if let Some(user_name) = detected_user_field.or(fallback_text_field) {
        set_field(user_name, user.to_string());
    }
    set_field("LogOnDetails.Password".to_string(), pass.to_string());
    set_field("tempUN".to_string(), user.to_string());
    set_field("tempPW".to_string(), pass.to_string());

    let action_attr = form.value().attr("action").unwrap_or(LOGIN_PATH);
    let base = Url::parse(login_url)?;
    let action_url = base.join(action_attr)?.to_string();

    let fields = order
        .into_iter()
        .filter_map(|k| map.remove(&k).map(|v| (k, v)))
        .collect();

    Ok((action_url, fields))
}

fn read_table(table: ElementRef<'_>) -> (Vec<String>, Vec<HashMap<String, String>>) {
    let header_row_sel = Selector::parse("tr.sg-asp-table-header-row").unwrap();
    let header_cell_sel = Selector::parse("th, td").unwrap();
    let data_row_sel = Selector::parse("tr.sg-asp-table-data-row").unwrap();
    let td_sel = Selector::parse("td").unwrap();

    let headers: Vec<String> = table
        .select(&header_row_sel)
        .next()
        .map(|row| {
            row.select(&header_cell_sel)
                .map(|c| clean(&c.text().collect::<String>()).to_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let mut rows = Vec::new();
    for tr in table.select(&data_row_sel) {
        let mut row = HashMap::new();
        for (i, td) in tr.select(&td_sel).enumerate() {
            let key = headers
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("col{i}"));
            row.insert(key, clean(&td.text().collect::<String>()));
        }
        rows.push(row);
    }

    (headers, rows)
}

fn find_col<'a>(row: &'a HashMap<String, String>, needle: &str) -> &'a str {
    row.iter()
        .find(|(k, _)| k.contains(needle))
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

pub fn parse_assignments_html(html: &str) -> Vec<Course> {
    static NAME_RE: OnceLock<Regex> = OnceLock::new();
    static TRAILING_STAR_RE: OnceLock<Regex> = OnceLock::new();

    let name_re = NAME_RE.get_or_init(|| Regex::new(r"^(.+?\s-\s\d+)\s+(.+)$").unwrap());
    let star_re = TRAILING_STAR_RE.get_or_init(|| Regex::new(r"\s+\*$").unwrap());

    let doc = Html::parse_document(html);
    let class_sel = Selector::parse(".AssignmentClass").unwrap();
    let heading_sel = Selector::parse(".sg-header-heading").unwrap();
    let avg_sel = Selector::parse(r#"span[id*="lblOverallAverage"]"#).unwrap();
    let table_sel = Selector::parse("table.sg-asp-table").unwrap();

    let mut classes = Vec::new();

    for block in doc.select(&class_sel) {
        let full_name = block
            .select(&heading_sel)
            .next()
            .map(|el| clean(&el.text().collect::<String>()))
            .unwrap_or_default();

        let (code, title) = if let Some(caps) = name_re.captures(&full_name) {
            (caps[1].to_string(), caps[2].to_string())
        } else {
            (String::new(), full_name.clone())
        };

        let average = block
            .select(&avg_sel)
            .next()
            .and_then(|el| to_number(&el.text().collect::<String>()));

        let mut assignments = Vec::new();
        let mut categories = Vec::new();

        for table in block.select(&table_sel) {
            let (headers, rows) = read_table(table);
            if headers.iter().any(|h| h == "assignment") {
                for r in rows {
                    let raw_name = r.get("assignment").map(String::as_str).unwrap_or("");
                    let name = star_re.replace(raw_name, "").to_string();
                    let score_text = r.get("score").cloned().unwrap_or_default();
                    let earned = to_number(&score_text);
                    let possible = r
                        .get("total points")
                        .and_then(|s| to_number(s));
                    assignments.push(Assignment {
                        name,
                        category: r.get("category").cloned().unwrap_or_default(),
                        due_date: r.get("date due").cloned().unwrap_or_default(),
                        earned,
                        score_text,
                        possible,
                    });
                }
            } else if headers.iter().any(|h| h == "category") {
                for r in rows {
                    categories.push(Category {
                        name: r.get("category").cloned().unwrap_or_default(),
                        earned: to_number(find_col(&r, "student")),
                        possible: to_number(find_col(&r, "maximum")),
                        weight: to_number(find_col(&r, "weight")),
                        percent: to_number(find_col(&r, "percent")),
                    });
                }
            }
        }

        classes.push(Course {
            full_name,
            code,
            title,
            average,
            categories,
            assignments,
        });
    }

    classes
}

fn format_marking_period_label(raw_text: &str, raw_value: &str) -> String {
    static MP_NAMED_RE: OnceLock<Regex> = OnceLock::new();
    static MP_ORDINAL_RE: OnceLock<Regex> = OnceLock::new();

    let text = clean(raw_text);
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()) {
        return format!("MP{text}");
    }

    let named_re = MP_NAMED_RE
        .get_or_init(|| Regex::new(r"(?i)^(?:mp|marking\s*period|run|rc|q|quarter)\s*(\d+)$").unwrap());
    if let Some(caps) = named_re.captures(&text) {
        return format!("MP{}", &caps[1]);
    }

    let ordinal_re = MP_ORDINAL_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(\d+)(?:st|nd|rd|th)?\s*(?:nine\s*weeks|9\s*weeks|marking\s*period|quarter|six\s*weeks|6\s*weeks)$",
        )
        .unwrap()
    });
    if let Some(caps) = ordinal_re.captures(&text) {
        return format!("MP{}", &caps[1]);
    }

    if !text.is_empty() {
        text
    } else {
        raw_value.trim().to_string()
    }
}

pub fn parse_marking_periods(html: &str) -> (Vec<MarkingPeriod>, Option<String>) {
    let doc = Html::parse_document(html);
    let select_sel = Selector::parse("select").unwrap();
    let option_sel = Selector::parse("option").unwrap();

    let Some(select_el) = doc.select(&select_sel).find(|el| {
        let id = el.value().attr("id").unwrap_or("").to_lowercase();
        let name = el.value().attr("name").unwrap_or("").to_lowercase();
        id.contains("reportcardrun") || name.contains("reportcardrun")
    }) else {
        return (Vec::new(), None);
    };

    let mut periods = Vec::new();
    let mut selected = None;

    for opt in select_el.select(&option_sel) {
        let raw_text = clean(&opt.text().collect::<String>());
        let raw_value = opt
            .value()
            .attr("value")
            .map(|v| v.trim().to_string())
            .unwrap_or_else(|| raw_text.clone());

        let lower_text = raw_text.to_lowercase();
        if raw_value.is_empty()
            || raw_value.eq_ignore_ascii_case("all")
            || lower_text.contains("all run")
            || lower_text == "(all)"
            || lower_text == "all"
        {
            continue;
        }

        if opt.value().attr("selected").is_some() {
            selected = Some(raw_value.clone());
        }

        periods.push(MarkingPeriod {
            label: format_marking_period_label(&raw_text, &raw_value),
            value: raw_value,
        });
    }

    (periods, selected)
}

fn resolve_marking_period_value(periods: &[MarkingPeriod], requested: &str) -> String {
    if let Some(p) = periods.iter().find(|p| p.value == requested) {
        return p.value.clone();
    }
    let mp_prefixed = format!("MP{}", requested.trim());
    if let Some(p) = periods
        .iter()
        .find(|p| p.label.eq_ignore_ascii_case(requested) || p.label.eq_ignore_ascii_case(&mp_prefixed))
    {
        return p.value.clone();
    }
    requested.to_string()
}

fn extract_do_postback(attr: &str) -> Option<(String, String)> {
    static POSTBACK_RE: OnceLock<Regex> = OnceLock::new();
    let re = POSTBACK_RE.get_or_init(|| {
        Regex::new(r#"(?i)__doPostBack\s*\(\s*['"]([^'"]*)['"]\s*,\s*['"]([^'"]*)['"]\s*\)"#)
            .unwrap()
    });
    re.captures(attr)
        .map(|caps| (caps[1].to_string(), caps[2].to_string()))
}

pub fn extract_assignments_postback_form(
    html: &str,
    assignments_url: &str,
    run_value: &str,
) -> Result<(String, Vec<(String, String)>), HacError> {
    let doc = Html::parse_document(html);
    let form_sel = Selector::parse("form").unwrap();
    let select_sel = Selector::parse("select[name]").unwrap();
    let input_sel = Selector::parse("input[name]").unwrap();
    let option_sel = Selector::parse("option").unwrap();
    let trigger_sel = Selector::parse("button, input, a").unwrap();

    let is_rc_select = |el: &ElementRef<'_>| {
        let id = el.value().attr("id").unwrap_or("").to_lowercase();
        let name = el.value().attr("name").unwrap_or("").to_lowercase();
        id.contains("reportcardrun") || name.contains("reportcardrun")
    };

    let form = doc
        .select(&form_sel)
        .find(|f| f.select(&select_sel).any(|s| is_rc_select(&s)))
        .or_else(|| doc.select(&form_sel).next())
        .ok_or_else(|| HacError::MarkingPeriodUnavailable("Assignments form not found".into()))?;

    let rc_select = form
        .select(&select_sel)
        .find(|s| is_rc_select(s))
        .ok_or_else(|| {
            HacError::MarkingPeriodUnavailable("Report card run selector not found".into())
        })?;

    let rc_name = rc_select
        .value()
        .attr("name")
        .unwrap_or_default()
        .to_string();
    let rc_onchange = rc_select.value().attr("onchange").unwrap_or_default().to_string();

    let mut rc_options = Vec::new();
    for opt in rc_select.select(&option_sel) {
        let text = clean(&opt.text().collect::<String>());
        let val = opt
            .value()
            .attr("value")
            .map(|v| v.trim().to_string())
            .unwrap_or_else(|| text.clone());
        let label = format_marking_period_label(&text, &val);
        rc_options.push((val, text, label));
    }

    let mp_prefixed = format!("MP{}", run_value.trim());
    let target_value = rc_options
        .iter()
        .find(|(val, _, _)| val == run_value)
        .or_else(|| {
            rc_options.iter().find(|(_, text, label)| {
                label.eq_ignore_ascii_case(run_value)
                    || label.eq_ignore_ascii_case(&mp_prefixed)
                    || text.eq_ignore_ascii_case(run_value)
            })
        })
        .map(|(val, _, _)| val.clone())
        .unwrap_or_else(|| run_value.to_string());

    let mut map: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut set_field = |name: String, val: String| {
        if !map.contains_key(&name) {
            order.push(name.clone());
        }
        map.insert(name, val);
    };

    for el in form.select(&input_sel) {
        let Some(name) = el.value().attr("name") else {
            continue;
        };
        let input_type = el.value().attr("type").unwrap_or("text").to_lowercase();
        if matches!(
            input_type.as_str(),
            "submit" | "button" | "image" | "reset" | "file"
        ) {
            continue;
        }
        if matches!(input_type.as_str(), "checkbox" | "radio")
            && el.value().attr("checked").is_none()
        {
            continue;
        }
        let val = el.value().attr("value").unwrap_or("").to_string();
        set_field(name.to_string(), val);
    }

    for el in form.select(&select_sel) {
        let Some(name) = el.value().attr("name") else {
            continue;
        };
        if name == rc_name {
            set_field(name.to_string(), target_value.clone());
        } else {
            let selected = el
                .select(&option_sel)
                .find(|opt| opt.value().attr("selected").is_some())
                .or_else(|| el.select(&option_sel).next());
            let val = selected
                .and_then(|opt| opt.value().attr("value"))
                .unwrap_or("")
                .to_string();
            set_field(name.to_string(), val);
        }
    }

    let refresh_trigger = form.select(&trigger_sel).find(|el| {
        let id = el.value().attr("id").unwrap_or("").to_lowercase();
        let name = el.value().attr("name").unwrap_or("").to_lowercase();
        id.contains("btnrefreshview")
            || name.contains("btnrefreshview")
            || id.contains("refreshview")
            || name.contains("refreshview")
    });

    if let Some(trigger) = refresh_trigger {
        let tag = trigger.value().name().to_lowercase();
        let input_type = trigger.value().attr("type").unwrap_or("").to_lowercase();
        let postback = trigger
            .value()
            .attr("onclick")
            .and_then(extract_do_postback)
            .or_else(|| trigger.value().attr("href").and_then(extract_do_postback));

        if let Some((target, arg)) = postback {
            set_field("__EVENTTARGET".to_string(), target);
            set_field("__EVENTARGUMENT".to_string(), arg);
        } else if (tag == "input" && input_type == "submit")
            || (tag == "button" && (input_type.is_empty() || input_type == "submit"))
        {
            if let Some(btn_name) = trigger.value().attr("name") {
                set_field("__EVENTTARGET".to_string(), String::new());
                set_field("__EVENTARGUMENT".to_string(), String::new());
                let btn_val = trigger
                    .value()
                    .attr("value")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| clean(&trigger.text().collect::<String>()));
                set_field(btn_name.to_string(), btn_val);
            }
        } else if let Some(btn_name) = trigger.value().attr("name") {
            set_field("__EVENTTARGET".to_string(), btn_name.to_string());
            set_field("__EVENTARGUMENT".to_string(), String::new());
        } else if let Some((target, arg)) = extract_do_postback(&rc_onchange) {
            set_field("__EVENTTARGET".to_string(), target);
            set_field("__EVENTARGUMENT".to_string(), arg);
        }
    } else if let Some((target, arg)) = extract_do_postback(&rc_onchange) {
        set_field("__EVENTTARGET".to_string(), target);
        set_field("__EVENTARGUMENT".to_string(), arg);
    } else {
        let derived = if rc_name.contains("ddlReportCardRuns") {
            rc_name.replace("ddlReportCardRuns", "btnRefreshView")
        } else {
            "ctl00$plnMain$btnRefreshView".to_string()
        };
        set_field("__EVENTTARGET".to_string(), derived);
        set_field("__EVENTARGUMENT".to_string(), String::new());
    }

    let action_attr = form.value().attr("action").unwrap_or("").trim();
    let base = Url::parse(assignments_url)?;
    let action_url = if action_attr.is_empty() {
        assignments_url.to_string()
    } else {
        base.join(action_attr)?.to_string()
    };

    let fields = order
        .into_iter()
        .filter_map(|k| map.remove(&k).map(|v| (k, v)))
        .collect();

    Ok((action_url, fields))
}

pub fn extract_transcript_iframe_src(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let legacy_sel = Selector::parse("iframe#sg-legacy-iframe[src]").unwrap();
    if let Some(src) = doc
        .select(&legacy_sel)
        .next()
        .and_then(|el| el.value().attr("src"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(src.to_string());
    }

    let iframe_sel = Selector::parse("iframe[src]").unwrap();
    doc.select(&iframe_sel).find_map(|el| {
        let src = el.value().attr("src")?.trim();
        if src.to_lowercase().contains("transcript") {
            Some(src.to_string())
        } else {
            None
        }
    })
}

pub fn extract_demographic_iframe_src(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let legacy_sel = Selector::parse("iframe#sg-legacy-iframe[src]").unwrap();
    if let Some(src) = doc
        .select(&legacy_sel)
        .next()
        .and_then(|el| el.value().attr("src"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(src.to_string());
    }

    let iframe_sel = Selector::parse("iframe[src]").unwrap();
    doc.select(&iframe_sel).find_map(|el| {
        let src = el.value().attr("src")?.trim();
        let lower = src.to_lowercase();
        if lower.contains("registration") || lower.contains("demographic") {
            Some(src.to_string())
        } else {
            None
        }
    })
}

pub fn format_student_name(raw: &str) -> String {
    let cleaned = clean(raw);
    if cleaned.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = cleaned.split(',').collect();
    if parts.len() == 2 {
        let last = parts[0].trim();
        let first = parts[1].trim();
        if !last.is_empty() && !first.is_empty() {
            return format!("{first} {last}");
        }
    }
    cleaned
}

fn is_excluded_context(s: &str) -> bool {
    let lower = s.to_lowercase();
    let is_email_addr = lower.contains("email address")
        || lower.contains("e-mail address")
        || lower.contains("emailaddress");
    [
        "counselor",
        "contact",
        "guardian",
        "parent",
        "emergency",
        "teacher",
        "advisor",
        "mother",
        "father",
        "bus",
        "transport",
        "building",
        "school",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
        || (!is_email_addr && lower.contains("address"))
}

fn is_in_excluded_ancestor(el: ElementRef<'_>) -> bool {
    el.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|anc| {
            let id = anc.value().attr("id").unwrap_or("");
            let cls = anc.value().attr("class").unwrap_or("");
            let combined = format!("{id} {cls}").to_lowercase();
            ["contact", "guardian", "emergency", "transport", "bus", "address"]
                .iter()
                .any(|kw| combined.contains(kw))
        })
}

fn extract_email_from_el(el: ElementRef<'_>) -> Option<String> {
    if let Some(href) = el.value().attr("href") {
        let trimmed = href.trim();
        if let Some(rest) = trimmed.strip_prefix("mailto:").or_else(|| trimmed.strip_prefix("MAILTO:")) {
            let addr = rest.split('?').next().unwrap_or("").trim();
            if addr.contains('@') {
                return Some(addr.to_string());
            }
        }
    }
    let text = clean(&el.text().collect::<String>());
    if text.contains('@') {
        for token in text.split_whitespace() {
            let trimmed = token.trim_matches(|c: char| matches!(c, '<' | '>' | ',' | ';' | '(' | ')'));
            if trimmed.contains('@') {
                return Some(trimmed.to_string());
            }
        }
        return Some(text);
    }
    let a_sel = Selector::parse(r#"a[href^="mailto:"]"#).unwrap();
    for a in el.select(&a_sel) {
        if let Some(href) = a.value().attr("href") {
            let addr = href
                .trim()
                .trim_start_matches("mailto:")
                .split('?')
                .next()
                .unwrap_or("")
                .trim();
            if addr.contains('@') {
                return Some(addr.to_string());
            }
        }
    }
    None
}

fn is_label_control_id(lower_id: &str) -> bool {
    const SUFFIXES: &[&str] = &["label", "title", "prompt", "caption", "header", "hdr"];
    const TOKENS: &[&str] = &["_label", "label_", "_prompt", "prompt_", "_title", "title_"];
    SUFFIXES.iter().any(|s| lower_id.ends_with(s))
        || TOKENS.iter().any(|t| lower_id.contains(t))
}

fn strip_label_prefix<'a>(text: &'a str, prefixes: &[&str]) -> &'a str {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    for prefix in prefixes {
        if let Some(after_prefix) = lower.strip_prefix(prefix) {
            let rest_start = prefix.len();
            if after_prefix.trim_start().starts_with(':') {
                let slice = &trimmed[rest_start..];
                if let Some(colon_idx) = slice.find(':') {
                    return slice[colon_idx + 1..].trim();
                }
            }
        }
    }
    trimmed
}

fn is_label_only_text(text: &str, labels: &[&str]) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.ends_with(':') {
        return true;
    }
    let norm = trimmed.trim_end_matches(':').trim().to_lowercase();
    labels.iter().any(|l| *l == norm)
}

fn extract_email_from_text(text: &str) -> Option<String> {
    static LABELED_RE: OnceLock<Regex> = OnceLock::new();
    static PLAIN_RE: OnceLock<Regex> = OnceLock::new();

    let labeled_re = LABELED_RE.get_or_init(|| {
        Regex::new(r"(?i)\be-?mail\s*:\s*([A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,})")
            .unwrap()
    });
    if let Some(caps) = labeled_re.captures(text)
        && let Some(m) = caps.get(1)
    {
        return Some(m.as_str().trim_end_matches(['.', ',', ';']).to_string());
    }

    let plain_re = PLAIN_RE.get_or_init(|| {
        Regex::new(r"([A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,})").unwrap()
    });
    plain_re
        .captures(text)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().trim_end_matches(['.', ',', ';']).to_string())
}

fn extract_following_label_value(label_el: ElementRef<'_>, doc: &Html) -> Option<String> {
    if let Some(for_id) = label_el.value().attr("for").map(str::trim).filter(|s| !s.is_empty()) {
        let id_sel = Selector::parse("[id]").unwrap();
        for target in doc.select(&id_sel) {
            if target.value().attr("id") == Some(for_id) {
                let text = clean(&target.text().collect::<String>());
                if !text.is_empty() && !text.ends_with(':') {
                    return Some(text);
                }
                break;
            }
        }
    }

    let mut buf = String::new();
    for sib in label_el.next_siblings() {
        match sib.value() {
            Node::Text(t) => {
                buf.push_str(t.as_ref());
            }
            Node::Element(elem) => {
                let tag = elem.name();
                if tag.eq_ignore_ascii_case("br")
                    || tag.eq_ignore_ascii_case("label")
                    || tag.eq_ignore_ascii_case("tr")
                    || tag.eq_ignore_ascii_case("td")
                    || tag.eq_ignore_ascii_case("th")
                    || tag.eq_ignore_ascii_case("div")
                {
                    break;
                }
                if let Some(sib_el) = ElementRef::wrap(sib) {
                    let sib_text = sib_el.text().collect::<String>();
                    if !sib_text.trim().is_empty() {
                        if !buf.is_empty() && !buf.ends_with(char::is_whitespace) {
                            buf.push(' ');
                        }
                        buf.push_str(&sib_text);
                    }
                }
            }
            _ => {}
        }
    }

    let cleaned = clean(&buf);
    if cleaned.is_empty() || cleaned.ends_with(':') {
        None
    } else {
        Some(cleaned)
    }
}

fn truncate_before_non_student_contact(text: &str) -> &str {
    static NON_STUDENT_RE: OnceLock<Regex> = OnceLock::new();
    let re = NON_STUDENT_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(guardian|mother|father|parent|emergency|other\s+contact|doctor|physician|counselor)\b",
        )
        .unwrap()
    });
    if let Some(m) = re.find(text) {
        &text[..m.start()]
    } else {
        text
    }
}

fn extract_student_contact_email(doc: &Html) -> Option<String> {
    static STUDENT_ADDR_RE: OnceLock<Regex> = OnceLock::new();
    static STUDENT_HDR_RE: OnceLock<Regex> = OnceLock::new();
    static NON_STUDENT_CHECK_RE: OnceLock<Regex> = OnceLock::new();

    let addr_re =
        STUDENT_ADDR_RE.get_or_init(|| Regex::new(r"(?i)\bstudent(?:\s+mailing)?\s+address\b").unwrap());
    let non_student_re = NON_STUDENT_CHECK_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(guardian|mother|father|parent|emergency|other\s+contact|doctor|physician|counselor)\b",
        )
        .unwrap()
    });

    let block_sel = Selector::parse("td, div, table, section").unwrap();
    let mailto_sel = Selector::parse(r#"a[href^="mailto:"]"#).unwrap();

    let mut addr_candidates: Vec<(ElementRef<'_>, String, usize)> = Vec::new();
    for el in doc.select(&block_sel) {
        let text = clean(&el.text().collect::<String>());
        if !text.contains('@') {
            continue;
        }
        if let Some(start) = addr_re.find(&text).map(|m| m.start()) {
            addr_candidates.push((el, text, start));
        }
    }

    if let Some((el, text, _)) = addr_candidates
        .iter()
        .filter(|(_, _, start)| *start == 0)
        .min_by_key(|(_, text, _)| text.len())
    {
        let scoped = truncate_before_non_student_contact(text);
        if let Some(email) = extract_email_from_text(scoped) {
            return Some(email);
        }
        if !non_student_re.is_match(text) {
            for a in el.select(&mailto_sel) {
                if let Some(email) = extract_email_from_el(a) {
                    return Some(email);
                }
            }
        }
    }

    if let Some((_, text, start)) = addr_candidates.iter().min_by_key(|(_, text, _)| text.len()) {
        let scoped = truncate_before_non_student_contact(&text[*start..]);
        if let Some(email) = extract_email_from_text(scoped) {
            return Some(email);
        }
    }

    let hdr_re = STUDENT_HDR_RE.get_or_init(|| Regex::new(r"(?i)\bstudent\b").unwrap());
    let container_sel = Selector::parse("div, table, tr, td, section").unwrap();
    let hdr_sel = Selector::parse("div, th, td, span, h1, h2, h3, h4, b, strong").unwrap();

    let mut student_containers: Vec<String> = Vec::new();
    for el in doc.select(&container_sel) {
        let text = clean(&el.text().collect::<String>());
        if !text.contains('@') {
            continue;
        }
        let has_student_hdr = el
            .select(&hdr_sel)
            .any(|h| clean(&h.text().collect::<String>()).eq_ignore_ascii_case("student"));
        if has_student_hdr {
            student_containers.push(text);
        }
    }

    if let Some(text) = student_containers.iter().min_by_key(|t| t.len())
        && let Some(m) = hdr_re.find(text)
    {
        let scoped = truncate_before_non_student_contact(&text[m.start()..]);
        if let Some(email) = extract_email_from_text(scoped) {
            return Some(email);
        }
    }

    None
}

pub fn parse_demographic_html(html: &str) -> StudentProfile {
    let doc = Html::parse_document(html);
    let id_sel = Selector::parse("[id]").unwrap();
    let tr_sel = Selector::parse("tr").unwrap();
    let cell_sel = Selector::parse("th, td").unwrap();
    let label_sel = Selector::parse("label").unwrap();

    let mut name = String::new();
    let mut grade = String::new();
    let mut email = String::new();

    for el in doc.select(&id_sel) {
        if is_in_excluded_ancestor(el) || el.value().name().eq_ignore_ascii_case("label") {
            continue;
        }
        let id = el.value().attr("id").unwrap_or("");
        let lower_id = id.to_lowercase();
        if is_excluded_context(&lower_id) || is_label_control_id(&lower_id) {
            continue;
        }

        if name.is_empty()
            && (lower_id.contains("lblregstudentname") || lower_id.contains("lblstudentname"))
        {
            let raw = clean(&el.text().collect::<String>());
            let val = strip_label_prefix(&raw, &["student name", "name"]);
            if !is_label_only_text(val, &["student name", "name", "student"]) {
                name = format_student_name(val);
            }
        }

        if grade.is_empty()
            && lower_id.contains("lblgrade")
            && !lower_id.contains("gradepoint")
            && !lower_id.contains("gradecategory")
            && !lower_id.contains("gradebook")
        {
            let raw = clean(&el.text().collect::<String>());
            let val = strip_label_prefix(&raw, &["grade level", "grade"]);
            if !is_label_only_text(val, &["grade", "grade level", "current grade"]) {
                grade = val.to_string();
            }
        }

        if email.is_empty()
            && (lower_id.contains("lblstudentemail")
                || lower_id.contains("hlstudentemail")
                || lower_id.contains("lblemail")
                || lower_id.contains("hlemail")
                || lower_id.contains("regemail"))
            && let Some(found) = extract_email_from_el(el)
        {
            email = found;
        }
    }

    if name.is_empty() || grade.is_empty() || email.is_empty() {
        for label_el in doc.select(&label_sel) {
            if is_in_excluded_ancestor(label_el) {
                continue;
            }
            let norm_label = clean(&label_el.text().collect::<String>())
                .trim_end_matches(':')
                .trim()
                .to_lowercase();
            if norm_label.is_empty() || is_excluded_context(&norm_label) {
                continue;
            }

            if name.is_empty() && (norm_label == "student name" || norm_label == "name") {
                if let Some(val) = extract_following_label_value(label_el, &doc)
                    && !is_label_only_text(&val, &["student name", "name", "student"])
                {
                    name = format_student_name(&val);
                }
            } else if grade.is_empty()
                && (norm_label == "grade" || norm_label == "grade level")
            {
                if let Some(val) = extract_following_label_value(label_el, &doc)
                    && !is_label_only_text(&val, &["grade", "grade level", "current grade"])
                {
                    grade = val;
                }
            } else if email.is_empty()
                && matches!(
                    norm_label.as_str(),
                    "email" | "email address" | "student email" | "e-mail"
                )
                && let Some(val) = extract_following_label_value(label_el, &doc)
                && let Some(found) = extract_email_from_text(&val)
            {
                email = found;
            }
        }
    }

    if name.is_empty() || grade.is_empty() || email.is_empty() {
        for tr in doc.select(&tr_sel) {
            if is_in_excluded_ancestor(tr) {
                continue;
            }
            let cells: Vec<ElementRef<'_>> = tr.select(&cell_sel).collect();

            for cell in &cells {
                if cell.select(&tr_sel).next().is_some() {
                    continue;
                }
                let cell_text = clean(&cell.text().collect::<String>());
                if let Some((raw_lbl, raw_val)) = cell_text.split_once(':') {
                    let norm_lbl = raw_lbl.trim().to_lowercase();
                    let val = raw_val.trim();
                    if norm_lbl.is_empty()
                        || val.is_empty()
                        || val.contains(':')
                        || is_excluded_context(&norm_lbl)
                    {
                        continue;
                    }
                    if name.is_empty() && (norm_lbl == "student name" || norm_lbl == "name") {
                        if !is_label_only_text(val, &["student name", "name", "student"]) {
                            name = format_student_name(val);
                        }
                    } else if grade.is_empty()
                        && (norm_lbl == "grade" || norm_lbl == "grade level")
                    {
                        if !is_label_only_text(val, &["grade", "grade level", "current grade"]) {
                            grade = val.to_string();
                        }
                    } else if email.is_empty()
                        && matches!(
                            norm_lbl.as_str(),
                            "email" | "email address" | "student email" | "e-mail"
                        )
                        && let Some(found) = extract_email_from_text(val)
                    {
                        email = found;
                    }
                }
            }

            for pair in cells.windows(2) {
                let raw_label = pair[0].text().collect::<String>();
                let norm_label = clean(&raw_label)
                    .trim_end_matches(':')
                    .trim()
                    .to_lowercase();
                if norm_label.is_empty() || is_excluded_context(&norm_label) {
                    continue;
                }

                if name.is_empty() && (norm_label == "student name" || norm_label == "name") {
                    let val = clean(&pair[1].text().collect::<String>());
                    if !is_label_only_text(&val, &["student name", "name", "student"]) {
                        name = format_student_name(&val);
                    }
                } else if grade.is_empty()
                    && (norm_label == "grade" || norm_label == "grade level")
                {
                    let val = clean(&pair[1].text().collect::<String>());
                    if !is_label_only_text(&val, &["grade", "grade level", "current grade"]) {
                        grade = val;
                    }
                } else if email.is_empty()
                    && matches!(
                        norm_label.as_str(),
                        "email" | "email address" | "student email" | "e-mail"
                    )
                    && let Some(found) = extract_email_from_el(pair[1])
                {
                    email = found;
                }
            }
        }
    }

    if email.is_empty()
        && let Some(found) = extract_student_contact_email(&doc)
    {
        email = found;
    }

    if email.is_empty() {
        let mailto_sel = Selector::parse(r#"a[href^="mailto:"]"#).unwrap();
        for el in doc.select(&id_sel) {
            let id = el.value().attr("id").unwrap_or("").to_lowercase();
            if !id.contains("demographic") || is_excluded_context(&id) {
                continue;
            }
            for a in el.select(&mailto_sel) {
                if is_in_excluded_ancestor(a) {
                    continue;
                }
                let a_id = a.value().attr("id").unwrap_or("");
                if is_excluded_context(a_id) {
                    continue;
                }
                if let Some(found) = extract_email_from_el(a) {
                    email = found;
                    break;
                }
            }
            if !email.is_empty() {
                break;
            }
        }
    }

    StudentProfile { name, email, grade }
}

fn extract_banner_student_name(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let sel =
        Selector::parse(".sg-banner-student-name, #sg-banner-student-name, .sg-banner-menu-element span")
            .unwrap();
    for el in doc.select(&sel) {
        let text = clean(&el.text().collect::<String>());
        let lower = text.to_lowercase();
        if text.is_empty()
            || matches!(
                lower.as_str(),
                "home access" | "home access center" | "logoff" | "log off" | "my account" | "help"
            )
        {
            continue;
        }
        return Some(format_student_name(&text));
    }
    None
}

fn parse_grade_value(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_uppercase();
    match upper.as_str() {
        "A+" | "A" | "A-" => return Some(95.0),
        "B+" | "B" | "B-" => return Some(85.0),
        "C+" | "C" | "C-" => return Some(75.0),
        "D+" | "D" | "D-" => return Some(70.0),
        "F" => return Some(50.0),
        "P" | "S" | "CR" | "NC" | "W" | "NG" | "I" => return None,
        _ => {}
    }

    if trimmed.chars().any(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let val = to_number(trimmed)?;
    if (0.0..=150.0).contains(&val) {
        Some(val)
    } else {
        None
    }
}

fn parse_gpa_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('/') {
        return None;
    }
    let val = trimmed.parse::<f64>().ok()?;
    if val.is_finite() && (0.0..=10.0).contains(&val) {
        Some(val)
    } else {
        None
    }
}

fn read_transcript_table(table: ElementRef<'_>) -> (Vec<String>, Vec<Vec<String>>) {
    let header_row_sel = Selector::parse("tr.sg-asp-table-header-row").unwrap();
    let thead_row_sel = Selector::parse("thead tr").unwrap();
    let tr_sel = Selector::parse("tr").unwrap();
    let th_sel = Selector::parse("th").unwrap();
    let cell_sel = Selector::parse("th, td").unwrap();
    let td_sel = Selector::parse("td").unwrap();
    let data_row_sel =
        Selector::parse("tr.sg-asp-table-data-row, tr.sg-asp-table-data-row-alt").unwrap();

    let header_tr = table
        .select(&header_row_sel)
        .next()
        .or_else(|| table.select(&thead_row_sel).next())
        .or_else(|| {
            table
                .select(&tr_sel)
                .find(|tr| tr.select(&th_sel).next().is_some())
        })
        .or_else(|| {
            table.select(&tr_sel).next().filter(|tr| {
                let cells: Vec<String> = tr
                    .select(&cell_sel)
                    .map(|c| clean(&c.text().collect::<String>()).to_lowercase())
                    .collect();
                cells.iter().any(|c| c == "gpa type")
                    || (cells.iter().any(|c| c.contains("course"))
                        && cells.iter().any(|c| c.contains("credit")))
            })
        });

    let header_tr_id = header_tr.map(|h| h.id());
    let headers: Vec<String> = header_tr
        .map(|row| {
            row.select(&cell_sel)
                .map(|c| clean(&c.text().collect::<String>()).to_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let mut rows = Vec::new();
    let styled_rows: Vec<_> = table.select(&data_row_sel).collect();
    if !styled_rows.is_empty() {
        for tr in styled_rows {
            let cells: Vec<String> = tr
                .select(&td_sel)
                .map(|td| clean(&td.text().collect::<String>()))
                .collect();
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
    } else {
        for tr in table.select(&tr_sel) {
            if header_tr_id == Some(tr.id()) {
                continue;
            }
            let cls = tr.value().attr("class").unwrap_or("");
            if cls.contains("header") || cls.contains("footer") {
                continue;
            }
            if tr.select(&th_sel).next().is_some() && tr.select(&td_sel).next().is_none() {
                continue;
            }
            let cells: Vec<String> = tr
                .select(&td_sel)
                .map(|td| clean(&td.text().collect::<String>()))
                .collect();
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
    }

    (headers, rows)
}

fn is_term_grade_header(h: &str) -> bool {
    let tokens: Vec<&str> = h
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    h.contains("sem")
        || h.contains("term")
        || h.contains("cycle")
        || tokens.iter().any(|t| {
            matches!(
                *t,
                "s1" | "s2" | "s3" | "s4" | "t1" | "t2" | "t3" | "t4" | "q1" | "q2" | "q3" | "q4" | "mp1" | "mp2" | "mp3" | "mp4"
            )
        })
}

fn is_final_grade_header(h: &str) -> bool {
    if h.contains("grade level") || h == "grade" && h.contains("level") {
        return false;
    }
    h.contains("final")
        || h.contains("avg")
        || h.contains("average")
        || h.contains("grade")
        || h.contains("mark")
        || h.contains("score")
}

fn short_term_label(header: &str) -> String {
    let h = header.trim();
    if h.contains("1") {
        "S1".to_string()
    } else if h.contains("2") {
        "S2".to_string()
    } else if h.contains("3") {
        "S3".to_string()
    } else if h.contains("4") {
        "S4".to_string()
    } else {
        h.to_uppercase()
    }
}

fn parse_course_table(
    headers: &[String],
    rows: &[Vec<String>],
    default_year: &str,
    default_grade_level: &str,
    default_building: &str,
) -> Vec<TranscriptCourse> {
    if headers.is_empty() {
        return Vec::new();
    }
    let has_title_or_course = headers
        .iter()
        .any(|h| h.contains("description") || h.contains("title") || h.contains("course"));
    let has_credit_or_grade = headers.iter().any(|h| {
        h.contains("credit")
            || h == "cr"
            || is_term_grade_header(h)
            || is_final_grade_header(h)
    });
    if !has_title_or_course || !has_credit_or_grade {
        return Vec::new();
    }

    let code_col = headers.iter().position(|h| {
        h == "course"
            || h.contains("course code")
            || h.contains("crs")
            || (h.contains("course") && !h.contains("title") && !h.contains("description") && !h.contains("name"))
    });
    let title_col = headers.iter().position(|h| {
        h.contains("description") || h.contains("title") || h.contains("course name")
    });
    let credit_col = headers
        .iter()
        .position(|h| h.contains("earned") && h.contains("credit"))
        .or_else(|| {
            headers
                .iter()
                .position(|h| h.contains("credit") && !h.contains("attempted"))
        })
        .or_else(|| headers.iter().position(|h| h == "cr"));
    let year_col = headers.iter().position(|h| h.contains("year"));
    let grade_level_col = headers.iter().position(|h| h.contains("grade level"));

    let term_grade_cols: Vec<usize> = headers
        .iter()
        .enumerate()
        .filter_map(|(i, h)| is_term_grade_header(h).then_some(i))
        .collect();
    let final_grade_cols: Vec<usize> = headers
        .iter()
        .enumerate()
        .filter_map(|(i, h)| {
            (!is_term_grade_header(h) && is_final_grade_header(h)).then_some(i)
        })
        .collect();

    let mut out = Vec::new();
    for row in rows {
        let code = code_col
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let raw_title = title_col
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let title = if raw_title.is_empty() {
            code.clone()
        } else {
            raw_title
        };
        if title.is_empty() && code.is_empty() {
            continue;
        }
        let title_lower = title.to_lowercase();
        let code_lower = code.to_lowercase();
        if title_lower.starts_with("total")
            || code_lower.starts_with("total")
            || title_lower.contains("cumulative")
        {
            continue;
        }

        let credits = credit_col
            .and_then(|i| row.get(i))
            .and_then(|s| to_number(s))
            .filter(|c| c.is_finite() && *c >= 0.0)
            .unwrap_or(0.0);

        let mut grades = Vec::new();
        let mut grade_labels = Vec::new();

        let cols_to_read = if !term_grade_cols.is_empty() {
            &term_grade_cols
        } else {
            &final_grade_cols
        };
        let multiple_cols = cols_to_read.len() > 1;

        for &idx in cols_to_read {
            let Some(cell) = row.get(idx).map(|s| s.trim()) else {
                continue;
            };
            if cell.is_empty() {
                continue;
            }
            if let Some(num) = parse_grade_value(cell) {
                grades.push(num);
            }
            let label = if multiple_cols && is_term_grade_header(&headers[idx]) {
                format!("{}: {}", short_term_label(&headers[idx]), cell)
            } else {
                cell.to_string()
            };
            grade_labels.push(label);
        }

        let year = year_col
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_year.to_string());
        let grade_level = grade_level_col
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_grade_level.to_string());

        out.push(TranscriptCourse {
            year,
            grade_level,
            building: default_building.to_string(),
            code,
            title,
            grades,
            grade_labels,
            credits,
        });
    }

    out
}

fn parse_gpa_table(headers: &[String], rows: &[Vec<String>]) -> Vec<TranscriptGpaEntry> {
    if headers.len() < 2 {
        return Vec::new();
    }
    if headers.iter().any(|h| {
        h.contains("course") || h.contains("credit") || is_term_grade_header(h)
    }) {
        return Vec::new();
    }
    if !headers.iter().any(|h| h.contains("gpa")) {
        return Vec::new();
    }

    let Some(type_col) = headers.iter().position(|h| {
        h.contains("gpa type")
            || h.contains("type")
            || h.contains("description")
            || h.contains("name")
            || h.contains("scale")
            || h.contains("category")
    }) else {
        return Vec::new();
    };

    let Some(value_col) = headers.iter().enumerate().find_map(|(i, h)| {
        if i != type_col
            && (h == "gpa"
                || h.contains("gpa")
                || h.contains("value")
                || h.contains("score")
                || h.contains("average")
                || h.contains("rank"))
        {
            Some(i)
        } else {
            None
        }
    }) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for row in rows {
        let Some(label) = row.get(type_col).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(value) = row.get(value_col).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        if label.eq_ignore_ascii_case("gpa type") {
            continue;
        }
        entries.push(TranscriptGpaEntry {
            label: label.to_string(),
            value: value.to_string(),
            numeric: parse_gpa_number(value),
        });
    }
    entries
}

pub fn parse_transcript_html(html: &str) -> TranscriptData {
    let doc = Html::parse_document(html);
    let group_sel = Selector::parse(".sg-transcript-group").unwrap();
    let table_sel = Selector::parse("table.sg-asp-table, table").unwrap();
    let inner_table_sel = Selector::parse("table").unwrap();
    let year_sel = Selector::parse(r#"span[id*="lblYearValue"], span[id*="YearValue"]"#).unwrap();
    let grade_sel = Selector::parse(r#"span[id*="lblGradeValue"], span[id*="GradeValue"]"#).unwrap();
    let bldg_sel =
        Selector::parse(r#"span[id*="lblBuildingValue"], span[id*="BuildingValue"]"#).unwrap();
    let total_cr_sel = Selector::parse(r#"span[id*="lblTotalCredits"], span[id*="TotalCredit"]"#).unwrap();
    let uw_gpa_sel = Selector::parse(r#"span[id*="lblUnweighted"], span[id*="UnweightedGPA"]"#).unwrap();
    let w_gpa_sel = Selector::parse(r#"span[id*="lblWeighted"], span[id*="WeightedGPA"]"#).unwrap();

    let is_nested_table = |table: ElementRef<'_>| {
        table
            .select(&inner_table_sel)
            .any(|sub| sub.id() != table.id())
    };

    let mut courses = Vec::new();
    let groups: Vec<_> = doc.select(&group_sel).collect();

    if !groups.is_empty() {
        for group in groups {
            let year = group
                .select(&year_sel)
                .next()
                .map(|el| clean(&el.text().collect::<String>()))
                .unwrap_or_default();
            let grade_level = group
                .select(&grade_sel)
                .next()
                .map(|el| clean(&el.text().collect::<String>()))
                .unwrap_or_default();
            let building = group
                .select(&bldg_sel)
                .next()
                .map(|el| clean(&el.text().collect::<String>()))
                .unwrap_or_default();

            for table in group.select(&table_sel) {
                if is_nested_table(table) {
                    continue;
                }
                let (headers, rows) = read_transcript_table(table);
                courses.extend(parse_course_table(
                    &headers,
                    &rows,
                    &year,
                    &grade_level,
                    &building,
                ));
            }
        }
    } else {
        for table in doc.select(&table_sel) {
            if is_nested_table(table) {
                continue;
            }
            let (headers, rows) = read_transcript_table(table);
            courses.extend(parse_course_table(&headers, &rows, "", "", ""));
        }
    }

    let mut gpa_entries: Vec<TranscriptGpaEntry> = Vec::new();
    for table in doc.select(&table_sel) {
        if is_nested_table(table) {
            continue;
        }
        let (headers, rows) = read_transcript_table(table);
        for entry in parse_gpa_table(&headers, &rows) {
            if !gpa_entries
                .iter()
                .any(|existing| existing.label == entry.label && existing.value == entry.value)
            {
                gpa_entries.push(entry);
            }
        }
    }

    let sum_credits: f64 = courses.iter().map(|c| c.credits).sum();
    let parsed_total_credits = doc
        .select(&total_cr_sel)
        .next()
        .and_then(|el| to_number(&el.text().collect::<String>()));

    let total_credits = if sum_credits > 0.0 {
        sum_credits
    } else {
        parsed_total_credits.unwrap_or(0.0)
    };

    let mut official_unweighted_gpa = None;
    let mut official_weighted_gpa = None;
    for entry in &gpa_entries {
        let Some(num) = entry.numeric else { continue };
        let lower = entry.label.to_lowercase();
        if lower.contains("rank") || lower.contains("quartile") || lower.contains("decile") {
            continue;
        }
        if lower.contains("unweighted") || (lower.contains("4.0") && !lower.contains("weighted")) {
            if official_unweighted_gpa.is_none() {
                official_unweighted_gpa = Some(num);
            }
        } else if lower.contains("weighted") && official_weighted_gpa.is_none() {
            official_weighted_gpa = Some(num);
        }
    }

    if official_unweighted_gpa.is_none() {
        official_unweighted_gpa = doc
            .select(&uw_gpa_sel)
            .next()
            .and_then(|el| parse_gpa_number(&el.text().collect::<String>()));
        if gpa_entries.is_empty()
            && let Some(uw) = official_unweighted_gpa
        {
            gpa_entries.push(TranscriptGpaEntry {
                label: "Unweighted GPA".to_string(),
                value: format!("{uw:.4}"),
                numeric: Some(uw),
            });
        }
    }
    if official_weighted_gpa.is_none() {
        official_weighted_gpa = doc
            .select(&w_gpa_sel)
            .next()
            .and_then(|el| parse_gpa_number(&el.text().collect::<String>()));
        if gpa_entries.is_empty()
            && let Some(w) = official_weighted_gpa
        {
            gpa_entries.push(TranscriptGpaEntry {
                label: "Weighted GPA".to_string(),
                value: format!("{w:.4}"),
                numeric: Some(w),
            });
        }
    }

    TranscriptData {
        courses,
        total_credits,
        official_unweighted_gpa,
        official_weighted_gpa,
        gpa_entries,
    }
}

pub fn extract_calendar_iframe_src(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let iframe_sel = Selector::parse("iframe[src]").unwrap();
    doc.select(&iframe_sel).find_map(|el| {
        let src = el.value().attr("src")?.trim();
        let lower = src.to_ascii_lowercase();
        if lower.contains("calendar") || lower.contains("weekview") {
            Some(src.to_string())
        } else {
            None
        }
    })
}

pub fn extract_calendar_events_urls(html: &str) -> Vec<String> {
    static EVENTS_PROP_RE: OnceLock<Regex> = OnceLock::new();
    static AJAX_URL_RE: OnceLock<Regex> = OnceLock::new();

    let events_re =
        EVENTS_PROP_RE.get_or_init(|| Regex::new(r#"events\s*:\s*["']([^"']+)["']"#).unwrap());
    let ajax_re = AJAX_URL_RE.get_or_init(|| {
        Regex::new(r#"url\s*:\s*["']([^"']*(?:Calendar|Event)[^"']*)["']"#).unwrap()
    });

    let mut urls = Vec::new();
    for re in [events_re, ajax_re] {
        for caps in re.captures_iter(html) {
            let u = caps[1].trim();
            if !u.is_empty() && !urls.iter().any(|x| x == u) {
                urls.push(u.to_string());
            }
        }
    }
    urls
}

fn json_str_ci(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    for target in keys {
        for (k, v) in obj {
            if k.eq_ignore_ascii_case(target) {
                if let Some(s) = v.as_str() {
                    let cleaned = clean(s);
                    if !cleaned.is_empty() {
                        return Some(cleaned);
                    }
                }
            }
        }
    }
    None
}

fn json_bool_ci(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<bool> {
    for target in keys {
        for (k, v) in obj {
            if k.eq_ignore_ascii_case(target) {
                if let Some(b) = v.as_bool() {
                    return Some(b);
                }
            }
        }
    }
    None
}

pub fn parse_calendar_json(json_str: &str, reference: SimpleDate) -> Vec<CalendarEvent> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str.trim()) else {
        return Vec::new();
    };

    let arr_opt = match &val {
        serde_json::Value::Array(arr) => Some(arr),
        serde_json::Value::Object(obj) => ["events", "data", "d", "items"]
            .iter()
            .find_map(|key| obj.get(*key).and_then(|v| v.as_array())),
        _ => None,
    };

    let Some(arr) = arr_opt else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(title) = json_str_ci(obj, &["title", "name", "subject", "eventName"]) else {
            continue;
        };
        let Some(start_raw) = json_str_ci(obj, &["start", "startDate", "date", "dueDate"]) else {
            continue;
        };
        let Some(date) = parse_hac_date(&start_raw, reference) else {
            continue;
        };

        let subtitle = json_str_ci(
            obj,
            &["course", "description", "eventType", "category", "className"],
        )
        .unwrap_or_else(|| "HAC Calendar".to_string());

        let all_day = json_bool_ci(obj, &["allDay"]).unwrap_or(true);
        let time_label = if all_day {
            String::new()
        } else {
            start_raw
                .split(['T', ' '])
                .nth(1)
                .map(|t| t.chars().take(5).collect())
                .unwrap_or_default()
        };

        let seed = color_seed_for(&subtitle);
        out.push(CalendarEvent {
            date,
            title,
            subtitle,
            time_label,
            source: CalendarSource::HacCalendar,
            done: false,
            homework_id: None,
            course_index: None,
            color_seed: seed,
        });
    }
    out
}

pub fn parse_calendar_html(html: &str, reference: SimpleDate) -> Vec<CalendarEvent> {
    let doc = Html::parse_document(html);
    let mut out = Vec::new();

    if let Ok(cell_sel) = Selector::parse("[data-date]")
        && let Ok(ev_sel) = Selector::parse(".fc-event, .fc-daygrid-event, .sg-calendar-event, a")
    {
        for cell in doc.select(&cell_sel) {
            let Some(date_attr) = cell.value().attr("data-date") else {
                continue;
            };
            let Some(date) = parse_hac_date(date_attr, reference) else {
                continue;
            };
            for ev in cell.select(&ev_sel) {
                let title = clean(&ev.text().collect::<String>());
                if title.is_empty() || title.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let subtitle = ev
                    .value()
                    .attr("title")
                    .map(clean)
                    .filter(|s| !s.is_empty() && s != &title)
                    .unwrap_or_else(|| "HAC Calendar".to_string());
                let seed = color_seed_for(&subtitle);
                out.push(CalendarEvent {
                    date,
                    title,
                    subtitle,
                    time_label: String::new(),
                    source: CalendarSource::HacCalendar,
                    done: false,
                    homework_id: None,
                    course_index: None,
                    color_seed: seed,
                });
            }
        }
    }

    out
}

pub fn parse_weekview_html(html: &str, reference: SimpleDate) -> Vec<CalendarEvent> {
    let doc = Html::parse_document(html);
    let table_sel = Selector::parse("table.sg-asp-table").unwrap();
    let mut out = Vec::new();

    for table in doc.select(&table_sel) {
        let (headers, rows) = read_table(table);
        if headers.is_empty() {
            continue;
        }
        for r in rows {
            let date_str = find_col(&r, "date");
            let Some(date) = parse_hac_date(date_str, reference) else {
                continue;
            };
            let title = {
                let a = find_col(&r, "assignment");
                if !a.is_empty() {
                    a
                } else {
                    find_col(&r, "event")
                }
            };
            if title.is_empty() {
                continue;
            }
            let course = find_col(&r, "course");
            let subtitle = if course.is_empty() {
                "HAC Week View".to_string()
            } else {
                course.to_string()
            };
            out.push(CalendarEvent {
                date,
                title: title.to_string(),
                subtitle: subtitle.clone(),
                time_label: String::new(),
                source: CalendarSource::HacCalendar,
                done: false,
                homework_id: None,
                course_index: None,
                color_seed: color_seed_for(&subtitle),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_login_form() {
        let html = r#"
        <html><body>
            <form action="/HomeAccess/Account/LogOn" method="post">
                <input type="hidden" name="__RequestVerificationToken" value="tok123" />
                <input type="text" name="LogOnDetails.UserName" value="" />
                <input type="password" name="LogOnDetails.Password" value="" />
                <select name="Database"><option value="10" selected>Main</option></select>
                <input type="submit" value="Sign In" />
            </form>
        </body></html>
        "#;
        let (action, fields) = extract_login_form(
            html,
            "https://hac.example.org/HomeAccess/Account/LogOn",
            "12345",
            "secret",
        )
        .unwrap();

        assert_eq!(action, "https://hac.example.org/HomeAccess/Account/LogOn");
        let map: HashMap<_, _> = fields.into_iter().collect();
        assert_eq!(map.get("__RequestVerificationToken").unwrap(), "tok123");
        assert_eq!(map.get("LogOnDetails.UserName").unwrap(), "12345");
        assert_eq!(map.get("LogOnDetails.Password").unwrap(), "secret");
        assert_eq!(map.get("Database").unwrap(), "10");
    }

    #[test]
    fn test_parse_assignments_html() {
        let html = r#"
        <div class="AssignmentClass">
            <a class="sg-header-heading">MATH 101 - 1 Algebra I</a>
            <span id="plnMain_rptAssigmnetsByCourse_lblOverallAverage_0">92.50%</span>
            <table class="sg-asp-table">
                <tr class="sg-asp-table-header-row">
                    <th>Date Due</th><th>Assignment</th><th>Category</th><th>Score</th><th>Total Points</th>
                </tr>
                <tr class="sg-asp-table-data-row">
                    <td>10/12/2026</td><td>Unit 1 Test *</td><td>Major</td><td>90</td><td>100</td>
                </tr>
            </table>
            <table class="sg-asp-table">
                <tr class="sg-asp-table-header-row">
                    <th>Category</th><th>Student Points</th><th>Maximum Points</th><th>Percent</th><th>Category Weight</th>
                </tr>
                <tr class="sg-asp-table-data-row">
                    <td>Major</td><td>90</td><td>100</td><td>90.00%</td><td>60%</td>
                </tr>
            </table>
        </div>
        "#;
        let courses = parse_assignments_html(html);
        assert_eq!(courses.len(), 1);
        assert_eq!(courses[0].code, "MATH 101 - 1");
        assert_eq!(courses[0].title, "Algebra I");
        assert_eq!(courses[0].average, Some(92.5));
        assert_eq!(courses[0].assignments.len(), 1);
        assert_eq!(courses[0].assignments[0].name, "Unit 1 Test");
        assert_eq!(courses[0].assignments[0].earned, Some(90.0));
        assert_eq!(courses[0].categories.len(), 1);
        assert_eq!(courses[0].categories[0].weight, Some(60.0));
    }

    #[test]
    fn test_parse_transcript_html_groups() {
        let html = r#"
        <div class="sg-transcript-group">
            <span id="plnMain_rpTranscriptGroup_lblYearValue_0">2024-2025</span>
            <span id="plnMain_rpTranscriptGroup_lblGradeValue_0">10</span>
            <span id="plnMain_rpTranscriptGroup_lblBuildingValue_0">Alief High School</span>
            <table class="sg-asp-table">
                <tr class="sg-asp-table-header-row">
                    <th>Course</th><th>Description</th><th>Sem 1</th><th>Sem 2</th><th>Credit</th>
                </tr>
                <tr class="sg-asp-table-data-row">
                    <td>1101</td><td>AP World History</td><td>94</td><td>91</td><td>1.000</td>
                </tr>
                <tr class="sg-asp-table-data-row-alt">
                    <td>2101</td><td>Geometry</td><td>85</td><td></td><td>0.500</td>
                </tr>
                <tr class="sg-asp-table-footer-row">
                    <td>Total Credit</td><td></td><td></td><td></td><td>1.500</td>
                </tr>
            </table>
        </div>
        "#;
        let data = parse_transcript_html(html);
        assert_eq!(data.courses.len(), 2);
        assert!((data.total_credits - 1.5).abs() < 1e-6);
        assert_eq!(data.courses[0].year, "2024-2025");
        assert_eq!(data.courses[0].grade_level, "10");
        assert_eq!(data.courses[0].title, "AP World History");
        assert_eq!(data.courses[0].grades, vec![94.0, 91.0]);
        assert_eq!(data.courses[0].grade_labels, vec!["S1: 94", "S2: 91"]);
        assert!((data.courses[1].credits - 0.5).abs() < 1e-6);
        assert_eq!(data.courses[1].grades, vec![85.0]);
    }

    #[test]
    fn test_parse_transcript_html_flat_letter_grades() {
        let html = r#"
        <table class="sg-transcript-grid">
            <thead>
                <tr>
                    <th>Course Code</th><th>Course Title</th><th>Earned Credits</th><th>Letter Grade</th>
                </tr>
            </thead>
            <tbody>
                <tr><td>ENG101</td><td>English I</td><td>1.000</td><td>A</td></tr>
                <tr><td>MTH201</td><td>Algebra II</td><td>1.000</td><td>B+</td></tr>
                <tr><td>PE101</td><td>Athletics</td><td>0.500</td><td>P</td></tr>
            </tbody>
        </table>
        "#;
        let data = parse_transcript_html(html);
        assert_eq!(data.courses.len(), 3);
        assert!((data.total_credits - 2.5).abs() < 1e-6);
        assert_eq!(data.courses[0].grades, vec![95.0]);
        assert_eq!(data.courses[1].grades, vec![85.0]);
        assert!(data.courses[2].grades.is_empty());
        assert_eq!(data.courses[2].grade_labels, vec!["P"]);
    }

    #[test]
    fn test_extract_transcript_iframe_src() {
        let html = r#"<html><body><iframe id="sg-legacy-iframe" src="/HomeAccess/Content/Student/Transcript.aspx"></iframe></body></html>"#;
        assert_eq!(
            extract_transcript_iframe_src(html).as_deref(),
            Some("/HomeAccess/Content/Student/Transcript.aspx")
        );
    }

    #[test]
    fn test_parse_transcript_html_with_gpa_table() {
        let html = r#"
        <div class="sg-transcript-group">
            <span id="plnMain_rpTranscriptGroup_lblYearValue_0">2024-2025 School Year</span>
            <span id="plnMain_rpTranscriptGroup_lblGradeValue_0">07</span>
            <span id="plnMain_rpTranscriptGroup_lblBuildingValue_0">ALBRIGHT MIDDLE SCHOOL</span>
            <table class="sg-asp-table">
                <tr class="sg-asp-table-header-row">
                    <th>Course</th><th>Description</th><th>SEM1</th><th>SEM2</th><th>Credit</th>
                </tr>
                <tr class="sg-asp-table-data-row">
                    <td>0206AA - 1</td><td>Alief AAC Algebra I</td><td>100</td><td>99</td><td>1.0000</td>
                </tr>
                <tr class="sg-asp-table-data-row-alt">
                    <td>7100AAC - 1</td><td>ELA/R 7 Alief AAC</td><td></td><td></td><td>0.0000</td>
                </tr>
            </table>
        </div>
        <div class="sg-transcript-group">
            <span id="plnMain_rpTranscriptGroup_lblYearValue_1">2025-2026 School Year</span>
            <span id="plnMain_rpTranscriptGroup_lblGradeValue_1">08</span>
            <span id="plnMain_rpTranscriptGroup_lblBuildingValue_1">ALBRIGHT MIDDLE SCHOOL</span>
            <table class="sg-asp-table">
                <tr class="sg-asp-table-header-row">
                    <th>Course</th><th>Description</th><th>SEM1</th><th>SEM2</th><th>Credit</th>
                </tr>
                <tr class="sg-asp-table-data-row">
                    <td>0600 - 6</td><td>Art I</td><td>96</td><td>100</td><td>1.0000</td>
                </tr>
                <tr class="sg-asp-table-data-row-alt">
                    <td>COALCONRMP - 1</td><td>College Algebra OnRamps</td><td>100</td><td>100</td><td>1.0000</td>
                </tr>
            </table>
        </div>
        <table class="sg-asp-table">
            <tr class="sg-asp-table-header-row">
                <th>GPA Type</th><th>GPA</th>
            </tr>
            <tr class="sg-asp-table-data-row">
                <td>Weighted GPA</td><td>4.5000</td>
            </tr>
            <tr class="sg-asp-table-data-row-alt">
                <td>Unweighted GPA</td><td>4.0000</td>
            </tr>
            <tr class="sg-asp-table-data-row">
                <td>Class Rank</td><td>12 / 450</td>
            </tr>
        </table>
        "#;
        let data = parse_transcript_html(html);
        assert_eq!(data.courses.len(), 4);
        assert_eq!(data.credited_course_count(), 3);
        assert!((data.total_credits - 3.0).abs() < 1e-6);
        assert_eq!(data.gpa_entries.len(), 3);
        assert_eq!(data.gpa_entries[0].label, "Weighted GPA");
        assert_eq!(data.gpa_entries[0].value, "4.5000");
        assert_eq!(data.gpa_entries[0].numeric, Some(4.5));
        assert_eq!(data.gpa_entries[1].label, "Unweighted GPA");
        assert_eq!(data.gpa_entries[1].numeric, Some(4.0));
        assert_eq!(data.gpa_entries[2].label, "Class Rank");
        assert_eq!(data.gpa_entries[2].value, "12 / 450");
        assert_eq!(data.gpa_entries[2].numeric, None);
        assert_eq!(data.official_weighted_gpa, Some(4.5));
        assert_eq!(data.official_unweighted_gpa, Some(4.0));
    }

    #[test]
    fn test_parse_transcript_html_nested_layout_table_no_duplicates() {
        let html = r#"
        <table>
            <tr><td>
                <div class="sg-transcript-group">
                    <span id="YearValue_0">2025-2026</span>
                    <span id="GradeValue_0">08</span>
                    <table class="sg-asp-table">
                        <tr class="sg-asp-table-header-row">
                            <th>Course</th><th>Description</th><th>SEM1</th><th>SEM2</th><th>Credit</th>
                        </tr>
                        <tr class="sg-asp-table-data-row">
                            <td>0600 - 6</td><td>Art I</td><td>96</td><td>100</td><td>1.0000</td>
                        </tr>
                    </table>
                </div>
            </td></tr>
            <tr><td>
                <table class="sg-asp-table">
                    <tr><td>GPA Type</td><td>GPA</td></tr>
                    <tr><td>Weighted GPA</td><td>4.2500</td></tr>
                </table>
            </td></tr>
        </table>
        "#;
        let data = parse_transcript_html(html);
        assert_eq!(data.courses.len(), 1);
        assert_eq!(data.gpa_entries.len(), 1);
        assert_eq!(data.official_weighted_gpa, Some(4.25));
    }

    #[test]
    fn test_extract_calendar_events_urls() {
        let html = r#"
        <script>
            $('#calendar').fullCalendar({
                events: '/HomeAccess/Home/GetCalendarEvents',
                editable: false
            });
        </script>
        "#;
        let urls = extract_calendar_events_urls(html);
        assert_eq!(urls, vec!["/HomeAccess/Home/GetCalendarEvents"]);
    }

    #[test]
    fn test_parse_calendar_json_array_and_wrapped() {
        let ref_date = SimpleDate::new(2026, 12, 6).unwrap();
        let raw_arr = r#"[
            {"title": "Spirit Day", "start": "2026-12-10", "allDay": true},
            {"Title": "Physics Exam", "Start": "/Date(1733529600000)/", "Course": "AP Physics", "AllDay": false}
        ]"#;
        let events = parse_calendar_json(raw_arr, ref_date);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].title, "Spirit Day");
        assert_eq!(events[0].date, SimpleDate::new(2026, 12, 10).unwrap());
        assert_eq!(events[1].subtitle, "AP Physics");

        let wrapped = r#"{"events": [{"name": "Early Release", "date": "12/18/2026"}]}"#;
        let wrapped_events = parse_calendar_json(wrapped, ref_date);
        assert_eq!(wrapped_events.len(), 1);
        assert_eq!(wrapped_events[0].title, "Early Release");
        assert_eq!(wrapped_events[0].date, SimpleDate::new(2026, 12, 18).unwrap());
    }

    #[test]
    fn test_parse_calendar_html_grid() {
        let ref_date = SimpleDate::new(2026, 12, 6).unwrap();
        let html = r#"
        <table>
            <tr>
                <td data-date="2026-12-14">
                    <div class="fc-event" title="Band Concert">Winter Concert</div>
                </td>
            </tr>
        </table>
        "#;
        let events = parse_calendar_html(html, ref_date);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Winter Concert");
        assert_eq!(events[0].subtitle, "Band Concert");
        assert_eq!(events[0].date, SimpleDate::new(2026, 12, 14).unwrap());
    }

    #[test]
    fn test_parse_demographic_html_aspnet_controls() {
        let html = r#"
        <div id="plnMain_divDemographic">
            <span id="plnMain_lblRegStudentName">Doe, Jane</span>
            <span id="plnMain_lblGrade">11</span>
            <a id="plnMain_lblEmail" href="mailto:jane.doe@aliefisd.net">jane.doe@aliefisd.net</a>
            <span id="plnMain_lblCounselor">Smith, John</span>
            <a id="plnMain_hlCounselorEmail" href="mailto:counselor@aliefisd.net">counselor@aliefisd.net</a>
            <span id="plnMain_lblAddress">1234 Main St, Houston, TX 77072</span>
            <span id="plnMain_lblBusRoute">Route 42</span>
        </div>
        <div id="plnMain_divContacts">
            <a id="plnMain_lblEmail_0" href="mailto:parent@example.com">parent@example.com</a>
        </div>
        "#;
        let profile = parse_demographic_html(html);
        assert_eq!(profile.name, "Jane Doe");
        assert_eq!(profile.grade, "11");
        assert_eq!(profile.email, "jane.doe@aliefisd.net");
    }

    #[test]
    fn test_parse_demographic_html_label_value_rows() {
        let html = r#"
        <table>
            <tr><td>Student Name:</td><td>Alex Rivera</td></tr>
            <tr><td>Grade Level:</td><td>10</td></tr>
            <tr><td>Email Address:</td><td>alex.rivera@aliefisd.net</td></tr>
            <tr><td>Address:</td><td>999 Oak Ave</td></tr>
            <tr><td>Bus Route:</td><td>108B</td></tr>
        </table>
        "#;
        let profile = parse_demographic_html(html);
        assert_eq!(profile.name, "Alex Rivera");
        assert_eq!(profile.grade, "10");
        assert_eq!(profile.email, "alex.rivera@aliefisd.net");
    }

    #[test]
    fn test_parse_demographic_html_alief_real_layout() {
        let html = r#"
        <div id="plnMain_divDemographic">
            <table>
                <tr>
                    <td>
                        <label id="plnMain_lblRegStudentNameLabel">Student Name:</label>
                        <span id="plnMain_lblRegStudentName">Huynh, Khoi Dang</span><br/>
                        <label id="plnMain_lblCounselorLabel">Counselor:</label>
                        <a href="mailto:counselor@aliefisd.net">Guidry, Terri</a>
                    </td>
                    <td>
                        <label id="plnMain_lblBuildingLabel">Building:</label>
                        <span id="plnMain_lblBuilding">Alief Early College High School</span>
                    </td>
                    <td>
                        <label id="plnMain_lblGradeLabel">Grade:</label>
                        <span id="plnMain_lblGrade">09</span><br/>
                        <label id="plnMain_lblHomeroomTeacherLabel">Homeroom Teacher:</label>
                        <a href="mailto:teacher@aliefisd.net">Collier, A.</a>
                    </td>
                </tr>
            </table>
        </div>
        <div id="plnMain_divContacts">
            <div class="sg-content-grid">
                <div>Student</div>
                <table>
                    <tr>
                        <td>
                            <b>Student Mailing Address</b><br/>
                            Khoi Dang Huynh<br/>
                            7230 Pavilion DR<br/>
                            HOUSTON, TX 77083<br/>
                            Email: Khoi.Huynh7956@aliefisd.net
                        </td>
                        <td>
                            <b>Student Address</b><br/>
                            Khoi Dang Huynh<br/>
                            7230 Pavilion DR<br/>
                            HOUSTON, TX 77083<br/>
                            Email: Khoi.Huynh7956@aliefisd.net
                        </td>
                    </tr>
                </table>
                <div>Guardian</div>
                <table>
                    <tr>
                        <td>
                            <b>Guardian</b><br/>
                            Email: parent@example.com
                        </td>
                    </tr>
                </table>
            </div>
        </div>
        "#;
        let profile = parse_demographic_html(html);
        assert_eq!(profile.name, "Khoi Dang Huynh");
        assert_eq!(profile.grade, "09");
        assert_eq!(profile.email, "Khoi.Huynh7956@aliefisd.net");
    }

    #[test]
    fn test_parse_demographic_html_ignores_parent_email_when_student_email_missing() {
        let html = r#"
        <div id="plnMain_divDemographic">
            <label id="plnMain_lblRegStudentNameLabel">Student Name:</label>
            <span id="plnMain_lblRegStudentName">Doe, Jane</span>
            <label id="plnMain_lblGradeLabel">Grade:</label>
            <span id="plnMain_lblGrade">10</span>
        </div>
        <div id="plnMain_divContacts">
            <div>Student</div>
            <table>
                <tr>
                    <td>
                        <b>Student Mailing Address</b><br/>
                        Jane Doe<br/>
                        123 Main St<br/>
                        HOUSTON, TX 77083
                    </td>
                </tr>
            </table>
            <div>Guardian</div>
            <table>
                <tr>
                    <td>
                        <b>Guardian</b><br/>
                        Email: parent@example.com
                    </td>
                </tr>
            </table>
        </div>
        "#;
        let profile = parse_demographic_html(html);
        assert_eq!(profile.name, "Jane Doe");
        assert_eq!(profile.grade, "10");
        assert!(profile.email.is_empty());
    }

    #[test]
    fn test_parse_demographic_html_inline_label_without_value_ids() {
        let html = r#"
        <table>
            <tr>
                <td><label id="plnMain_lblRegStudentNameLabel">Student Name:</label> Doe, Alex</td>
                <td><label>Building:</label> Test High</td>
                <td><label id="plnMain_lblGradeLabel">Grade:</label> 12</td>
            </tr>
        </table>
        "#;
        let profile = parse_demographic_html(html);
        assert_eq!(profile.name, "Alex Doe");
        assert_eq!(profile.grade, "12");
    }

    #[test]
    fn test_extract_demographic_iframe_src() {
        let html = r#"<html><body><iframe id="sg-legacy-iframe" src="/HomeAccess/Content/Student/Registration.aspx"></iframe></body></html>"#;
        assert_eq!(
            extract_demographic_iframe_src(html).as_deref(),
            Some("/HomeAccess/Content/Student/Registration.aspx")
        );
    }

    #[test]
    fn test_parse_marking_periods_numeric_and_all_runs() {
        let html = r#"
        <select name="ctl00$plnMain$ddlReportCardRuns" id="plnMain_ddlReportCardRuns">
            <option value="ALL">(All Runs)</option>
            <option value="1-2026">1</option>
            <option selected="selected" value="2-2026">2</option>
            <option value="3-2026">3</option>
            <option value="4-2026">4</option>
        </select>
        "#;
        let (periods, selected) = parse_marking_periods(html);
        assert_eq!(selected.as_deref(), Some("2-2026"));
        assert_eq!(
            periods,
            vec![
                MarkingPeriod {
                    value: "1-2026".into(),
                    label: "MP1".into()
                },
                MarkingPeriod {
                    value: "2-2026".into(),
                    label: "MP2".into()
                },
                MarkingPeriod {
                    value: "3-2026".into(),
                    label: "MP3".into()
                },
                MarkingPeriod {
                    value: "4-2026".into(),
                    label: "MP4".into()
                },
            ]
        );
    }

    #[test]
    fn test_parse_marking_periods_named_labels() {
        let html = r#"
        <select name="ctl00$plnMain$ddlReportCardRuns">
            <option value="1">1st Nine Weeks</option>
            <option value="2">MP2</option>
            <option value="3">Quarter 3</option>
        </select>
        "#;
        let (periods, selected) = parse_marking_periods(html);
        assert_eq!(selected, None);
        assert_eq!(periods[0].label, "MP1");
        assert_eq!(periods[1].label, "MP2");
        assert_eq!(periods[2].label, "MP3");
    }

    #[test]
    fn test_extract_assignments_postback_form_dopostback() {
        let html = r#"
        <form method="post" action="/HomeAccess/Content/Student/Assignments.aspx">
            <input type="hidden" name="__EVENTTARGET" value="" />
            <input type="hidden" name="__EVENTARGUMENT" value="" />
            <input type="hidden" name="__VIEWSTATE" value="vs123" />
            <input type="hidden" name="__VIEWSTATEGENERATOR" value="gen456" />
            <input type="hidden" name="__EVENTVALIDATION" value="ev789" />
            <select name="ctl00$plnMain$ddlReportCardRuns" id="plnMain_ddlReportCardRuns">
                <option value="1-2026">1</option>
                <option selected="selected" value="2-2026">2</option>
                <option value="3-2026">3</option>
                <option value="4-2026">4</option>
            </select>
            <select name="ctl00$plnMain$ddlClasses">
                <option selected="selected" value="ALL">(All Classes)</option>
            </select>
            <button id="plnMain_btnRefreshView" name="ctl00$plnMain$btnRefreshView"
                onclick="__doPostBack('ctl00$plnMain$btnRefreshView',''); return false;">Refresh View</button>
        </form>
        "#;
        let (action, fields) = extract_assignments_postback_form(
            html,
            "https://hac.example.org/HomeAccess/Content/Student/Assignments.aspx",
            "1-2026",
        )
        .unwrap();
        assert_eq!(
            action,
            "https://hac.example.org/HomeAccess/Content/Student/Assignments.aspx"
        );
        let map: HashMap<_, _> = fields.into_iter().collect();
        assert_eq!(map.get("__VIEWSTATE").unwrap(), "vs123");
        assert_eq!(map.get("__VIEWSTATEGENERATOR").unwrap(), "gen456");
        assert_eq!(map.get("__EVENTVALIDATION").unwrap(), "ev789");
        assert_eq!(
            map.get("__EVENTTARGET").unwrap(),
            "ctl00$plnMain$btnRefreshView"
        );
        assert_eq!(map.get("ctl00$plnMain$ddlReportCardRuns").unwrap(), "1-2026");
        assert_eq!(map.get("ctl00$plnMain$ddlClasses").unwrap(), "ALL");
    }

    #[test]
    fn test_extract_assignments_postback_form_submit_input() {
        let html = r#"
        <form method="post" action="Assignments.aspx">
            <input type="hidden" name="__VIEWSTATE" value="vs" />
            <select name="ctl00$plnMain$ddlReportCardRuns" id="plnMain_ddlReportCardRuns">
                <option value="1-2026">1</option>
                <option selected="selected" value="2-2026">2</option>
            </select>
            <input type="submit" id="plnMain_btnRefreshView" name="ctl00$plnMain$btnRefreshView" value="Refresh View" />
        </form>
        "#;
        let (_action, fields) = extract_assignments_postback_form(
            html,
            "https://hac.example.org/HomeAccess/Content/Student/Assignments.aspx",
            "MP1",
        )
        .unwrap();
        let map: HashMap<_, _> = fields.into_iter().collect();
        assert_eq!(map.get("ctl00$plnMain$ddlReportCardRuns").unwrap(), "1-2026");
        assert_eq!(
            map.get("ctl00$plnMain$btnRefreshView").unwrap(),
            "Refresh View"
        );
    }
}
