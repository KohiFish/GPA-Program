use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HomeworkItem {
    pub id: u64,
    pub title: String,
    pub course: String,
    pub due_date: String,
    pub done: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct StudentProfile {
    pub name: String,
    pub email: String,
    pub grade: String,
}

impl StudentProfile {
    pub fn is_empty(&self) -> bool {
        self.name.trim().is_empty()
            && self.email.trim().is_empty()
            && self.grade.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
pub enum CourseTier {
    #[default]
    Regular,
    Honors,
    Ap,
}

impl CourseTier {
    pub fn boost(self) -> f64 {
        match self {
            Self::Regular => 0.0,
            Self::Honors => 0.5,
            Self::Ap => 1.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Regular => "Regular (+0.0)",
            Self::Honors => "AAC/Honors (+0.5)",
            Self::Ap => "AP/IB (+1.0)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Regular => Self::Honors,
            Self::Honors => Self::Ap,
            Self::Ap => Self::Regular,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptCourse {
    pub year: String,
    pub grade_level: String,
    pub building: String,
    pub code: String,
    pub title: String,
    pub grades: Vec<f64>,
    pub grade_labels: Vec<String>,
    pub credits: f64,
}

impl TranscriptCourse {
    pub fn tier_key(&self) -> String {
        format!("transcript:{}:{}:{}", self.year, self.code, self.title)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptGpaEntry {
    pub label: String,
    pub value: String,
    pub numeric: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptData {
    pub courses: Vec<TranscriptCourse>,
    pub total_credits: f64,
    pub official_unweighted_gpa: Option<f64>,
    pub official_weighted_gpa: Option<f64>,
    #[serde(default)]
    pub gpa_entries: Vec<TranscriptGpaEntry>,
}

impl TranscriptData {
    pub fn credited_course_count(&self) -> usize {
        self.courses
            .iter()
            .filter(|c| c.credits.is_finite() && c.credits > 0.0)
            .count()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GpaSummary {
    pub unweighted: Option<f64>,
    pub weighted: Option<f64>,
    pub counted: usize,
    pub current_counted: usize,
    pub past_counted: usize,
}

pub fn grade_to_gpa_4(avg: f64) -> f64 {
    if avg >= 90.0 {
        4.0
    } else if avg >= 80.0 {
        3.0
    } else if avg >= 70.0 {
        2.0
    } else {
        0.0
    }
}

const CURRENT_COURSE_CREDIT: f64 = 0.5;

pub fn calc_gpa(
    courses: &[Course],
    transcript_courses: &[TranscriptCourse],
    tiers: &HashMap<String, CourseTier>,
) -> GpaSummary {
    let mut uw_sum = 0.0;
    let mut w_sum = 0.0;
    let mut credit_sum = 0.0;
    let mut current_counted = 0usize;
    let mut past_counted = 0usize;

    for tc in transcript_courses {
        if !tc.credits.is_finite() || tc.credits <= 0.0 || tc.grades.is_empty() {
            continue;
        }
        let valid_grades: Vec<f64> = tc
            .grades
            .iter()
            .copied()
            .filter(|g| g.is_finite())
            .collect();
        if valid_grades.is_empty() {
            continue;
        }
        let tier = tiers
            .get(&tc.tier_key())
            .copied()
            .unwrap_or(CourseTier::Regular);
        let per_term_credit = tc.credits / valid_grades.len() as f64;
        for g in valid_grades {
            let base = grade_to_gpa_4(g);
            let boosted = if base > 0.0 { base + tier.boost() } else { 0.0 };
            uw_sum += base * per_term_credit;
            w_sum += boosted * per_term_credit;
            credit_sum += per_term_credit;
        }
        past_counted += 1;
    }

    for c in courses {
        let Some(avg) = c.average else { continue };
        if !avg.is_finite() {
            continue;
        }
        let base = grade_to_gpa_4(avg);
        let key = if !c.full_name.is_empty() {
            &c.full_name
        } else {
            &c.title
        };
        let tier = tiers
            .get(key)
            .copied()
            .unwrap_or(CourseTier::Regular);
        let boosted = if base > 0.0 { base + tier.boost() } else { 0.0 };
        uw_sum += base * CURRENT_COURSE_CREDIT;
        w_sum += boosted * CURRENT_COURSE_CREDIT;
        credit_sum += CURRENT_COURSE_CREDIT;
        current_counted += 1;
    }

    let counted = current_counted + past_counted;
    if credit_sum <= 0.0 {
        GpaSummary::default()
    } else {
        GpaSummary {
            unweighted: Some(uw_sum / credit_sum),
            weighted: Some(w_sum / credit_sum),
            counted,
            current_counted,
            past_counted,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MarkingPeriod {
    pub value: String,
    pub label: String,
}

impl MarkingPeriod {
    pub fn defaults() -> Vec<Self> {
        (1..=4)
            .map(|n| Self {
                value: n.to_string(),
                label: format!("MP{n}"),
            })
            .collect()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct District {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    pub full_name: String,
    pub code: String,
    pub title: String,
    pub average: Option<f64>,
    pub categories: Vec<Category>,
    pub assignments: Vec<Assignment>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub name: String,
    pub earned: Option<f64>,
    pub possible: Option<f64>,
    pub weight: Option<f64>,
    pub percent: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    pub name: String,
    pub category: String,
    pub due_date: String,
    pub earned: Option<f64>,
    pub score_text: String,
    pub possible: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct WhatIfItem {
    pub id: u64,
    pub name: String,
    pub category: String,
    pub due_date: String,
    pub score_text: String,
    pub earned: Option<f64>,
    pub possible: Option<f64>,
    pub original: Option<f64>,
    pub added: bool,
}

impl WhatIfItem {
    pub fn from_assignment(id: u64, a: &Assignment) -> Self {
        let (earned, possible) = parse_score(&a.score_text, a.earned, a.possible);
        Self {
            id,
            name: if a.name.is_empty() {
                "Assignment".to_string()
            } else {
                a.name.clone()
            },
            category: a.category.clone(),
            due_date: a.due_date.clone(),
            score_text: a.score_text.clone(),
            earned,
            possible,
            original: earned,
            added: false,
        }
    }

    pub fn is_changed(&self) -> bool {
        self.added || self.earned != self.original
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CategoryPoints {
    pub earned: f64,
    pub possible: f64,
}

#[derive(Debug, Clone, Default)]
pub struct GradeCalculation {
    pub total: Option<f64>,
    pub cat_results: HashMap<String, Option<f64>>,
    pub by_cat: HashMap<String, CategoryPoints>,
}

pub fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

pub fn fmt_num(n: f64) -> String {
    let rounded = (n * 100.0).round() / 100.0;
    if (rounded.fract()).abs() < 1e-9 {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

/// Parses `earned / possible` from `score_text` when formatted as `x / y`,
/// falling back to the numeric `earned` and `possible` fields.
pub fn parse_score(
    score_text: &str,
    fallback_earned: Option<f64>,
    fallback_possible: Option<f64>,
) -> (Option<f64>, Option<f64>) {
    if let Some((left, right)) = score_text.split_once('/') {
        let left_num = left.trim().parse::<f64>().ok();
        let right_prefix: String = right
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let right_num = right_prefix.parse::<f64>().ok();
        if let (Some(e), Some(p)) = (left_num, right_num) {
            return (Some(e), Some(p));
        }
    }
    (fallback_earned, fallback_possible)
}

/// Computes weighted or unweighted category and overall course grades.
pub fn calc_grade(categories: &[Category], items: &[WhatIfItem]) -> GradeCalculation {
    let mut by_cat: HashMap<String, CategoryPoints> = HashMap::new();
    for item in items {
        let (Some(earned), Some(possible)) = (item.earned, item.possible) else {
            continue;
        };
        if !earned.is_finite() || !possible.is_finite() {
            continue;
        }
        let key = norm(&item.category);
        let entry = by_cat.entry(key).or_default();
        entry.earned += earned;
        entry.possible += possible;
    }

    let mut cat_results: HashMap<String, Option<f64>> = HashMap::new();
    for (key, pts) in &by_cat {
        let pct = if pts.possible > 0.0 {
            Some((pts.earned / pts.possible) * 100.0)
        } else {
            None
        };
        cat_results.insert(key.clone(), pct);
    }

    let weights: HashMap<String, Option<f64>> = categories
        .iter()
        .map(|c| (norm(&c.name), c.weight))
        .collect();
    let has_weights = categories
        .iter()
        .any(|c| c.weight.is_some_and(|w| w.is_finite() && w > 0.0));

    let total = if has_weights {
        let mut weight_sum = 0.0;
        let mut score_sum = 0.0;
        for (key, pct_opt) in &cat_results {
            let Some(pct) = pct_opt else { continue };
            let Some(Some(wt)) = weights.get(key) else {
                continue;
            };
            if !wt.is_finite() {
                continue;
            }
            weight_sum += wt;
            score_sum += pct * wt;
        }
        if weight_sum > 0.0 {
            Some(score_sum / weight_sum)
        } else {
            None
        }
    } else {
        let mut total_earned = 0.0;
        let mut total_possible = 0.0;
        for pts in by_cat.values() {
            total_earned += pts.earned;
            total_possible += pts.possible;
        }
        if total_possible > 0.0 {
            Some((total_earned / total_possible) * 100.0)
        } else {
            None
        }
    };

    GradeCalculation {
        total,
        cat_results,
        by_cat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_score_ratio_and_fallback() {
        assert_eq!(parse_score("18 / 20", None, None), (Some(18.0), Some(20.0)));
        assert_eq!(
            parse_score("95", Some(95.0), Some(100.0)),
            (Some(95.0), Some(100.0))
        );
    }

    #[test]
    fn test_calc_grade_weighted() {
        let categories = vec![
            Category {
                name: "Major".into(),
                weight: Some(60.0),
                ..Default::default()
            },
            Category {
                name: "Daily".into(),
                weight: Some(40.0),
                ..Default::default()
            },
        ];
        let items = vec![
            WhatIfItem {
                id: 1,
                name: "Test 1".into(),
                category: "Major".into(),
                due_date: String::new(),
                score_text: String::new(),
                earned: Some(90.0),
                possible: Some(100.0),
                original: Some(90.0),
                added: false,
            },
            WhatIfItem {
                id: 2,
                name: "HW 1".into(),
                category: "Daily".into(),
                due_date: String::new(),
                score_text: String::new(),
                earned: Some(80.0),
                possible: Some(100.0),
                original: Some(80.0),
                added: false,
            },
        ];
        let res = calc_grade(&categories, &items);
        let total = res.total.unwrap();
        assert!((total - 86.0).abs() < 1e-6);
    }

    #[test]
    fn test_calc_grade_unweighted() {
        let categories = vec![Category {
            name: "All".into(),
            weight: None,
            ..Default::default()
        }];
        let items = vec![
            WhatIfItem {
                id: 1,
                name: "Quiz".into(),
                category: "All".into(),
                due_date: String::new(),
                score_text: String::new(),
                earned: Some(15.0),
                possible: Some(20.0),
                original: Some(15.0),
                added: false,
            },
            WhatIfItem {
                id: 2,
                name: "Lab".into(),
                category: "All".into(),
                due_date: String::new(),
                score_text: String::new(),
                earned: Some(25.0),
                possible: Some(30.0),
                original: Some(25.0),
                added: false,
            },
        ];
        let res = calc_grade(&categories, &items);
        let total = res.total.unwrap();
        assert!((total - 80.0).abs() < 1e-6);
    }

    #[test]
    fn test_calc_gpa_defaults_to_regular_without_guessing() {
        let current = vec![Course {
            full_name: "MATH 101 - 1 AP Biology".into(),
            code: "MATH 101 - 1".into(),
            title: "AP Biology".into(),
            average: Some(95.0),
            ..Default::default()
        }];
        let past = vec![TranscriptCourse {
            year: "2024-2025".into(),
            grade_level: "07".into(),
            building: "Middle School".into(),
            code: "0206AA - 1".into(),
            title: "Alief AAC Algebra I".into(),
            grades: vec![100.0, 99.0],
            grade_labels: vec!["S1: 100".into(), "S2: 99".into()],
            credits: 1.0,
        }];

        let empty_tiers = HashMap::new();
        let summary_default = calc_gpa(&current, &past, &empty_tiers);
        assert!((summary_default.unweighted.unwrap() - 4.0).abs() < 1e-6);
        assert!((summary_default.weighted.unwrap() - 4.0).abs() < 1e-6);

        let mut tiers = HashMap::new();
        tiers.insert(past[0].tier_key(), CourseTier::Honors);
        let summary_override = calc_gpa(&current, &past, &tiers);
        let expected_w = (4.5 * 0.5 + 4.5 * 0.5 + 4.0 * 0.5) / 1.5;
        assert!((summary_override.weighted.unwrap() - expected_w).abs() < 1e-6);
    }

    #[test]
    fn test_calc_gpa_with_transcript_and_current() {
        let current = vec![Course {
            full_name: "MATH 101 - 1 AP Calculus".into(),
            code: "MATH 101 - 1".into(),
            title: "AP Calculus".into(),
            average: Some(94.0),
            ..Default::default()
        }];
        let past = vec![
            TranscriptCourse {
                year: "2024-2025".into(),
                grade_level: "10".into(),
                building: "High School".into(),
                code: "ENG2".into(),
                title: "English II".into(),
                grades: vec![92.0, 88.0],
                grade_labels: vec!["S1: 92".into(), "S2: 88".into()],
                credits: 1.0,
            },
            TranscriptCourse {
                year: "2024-2025".into(),
                grade_level: "10".into(),
                building: "High School".into(),
                code: "PE".into(),
                title: "PE Pass".into(),
                grades: vec![],
                grade_labels: vec!["P".into()],
                credits: 0.5,
            },
            TranscriptCourse {
                year: "2024-2025".into(),
                grade_level: "10".into(),
                building: "High School".into(),
                code: "ZERO".into(),
                title: "Zero Credit".into(),
                grades: vec![70.0],
                grade_labels: vec!["70".into()],
                credits: 0.0,
            },
        ];

        let mut tiers = HashMap::new();
        tiers.insert(past[0].tier_key(), CourseTier::Honors);

        let summary = calc_gpa(&current, &past, &tiers);
        assert_eq!(summary.current_counted, 1);
        assert_eq!(summary.past_counted, 1);
        assert_eq!(summary.counted, 2);
        // 1.0 credit (0.5 at 4.0 + 0.5 at 3.0) + 0.5 credit (at 4.0) = 5.5 / 1.5
        let expected_uw = (4.0 * 0.5 + 3.0 * 0.5 + 4.0 * 0.5) / 1.5;
        // Weighted: past English II (Honors +0.5): 4.5*0.5 + 3.5*0.5; current AP Calculus defaults to Regular (+0.0): 4.0*0.5
        let expected_w = (4.5 * 0.5 + 3.5 * 0.5 + 4.0 * 0.5) / 1.5;
        assert!((summary.unweighted.unwrap() - expected_uw).abs() < 1e-6);
        assert!((summary.weighted.unwrap() - expected_w).abs() < 1e-6);
    }

    #[test]
    fn test_marking_period_defaults() {
        let mps = MarkingPeriod::defaults();
        assert_eq!(mps.len(), 4);
        assert_eq!(mps[0].value, "1");
        assert_eq!(mps[0].label, "MP1");
        assert_eq!(mps[3].value, "4");
        assert_eq!(mps[3].label, "MP4");
    }
}
