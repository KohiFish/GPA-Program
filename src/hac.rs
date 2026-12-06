use crate::models::{Assignment, Category, Course};
use directories::ProjectDirs;
use regex::Regex;
use reqwest::Client;
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};
use scraper::{ElementRef, Html, Selector};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use thiserror::Error;
use url::Url;

const LOGIN_PATH: &str = "/HomeAccess/Account/LogOn";
const ASSIGNMENT_PATH: &str = "/HomeAccess/Content/Student/Assignments.aspx";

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
    ) -> Result<Vec<Course>, HacError> {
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

        if std::env::var_os("DEV").is_some() {
            let _ = fs::write("debug-assignments.html", &html);
        }

        self.save_cookies();
        Ok(parse_assignments_html(&html))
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
}
