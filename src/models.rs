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

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
pub enum CourseTier {
    #[default]
    Regular,
    Honors,
    Ap,
}

impl CourseTier {
    pub fn infer(title: &str) -> Self {
        let lower = title.to_lowercase();
        if lower.contains("ap ") || lower.ends_with(" ap") || lower.contains("ib ") {
            Self::Ap
        } else if lower.contains("aac")
            || lower.contains("honors")
            || lower.contains("pre-ap")
            || lower.contains("adv")
        {
            Self::Honors
        } else {
            Self::Regular
        }
    }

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

#[derive(Debug, Clone, Copy, Default)]
pub struct GpaSummary {
    pub unweighted: Option<f64>,
    pub weighted: Option<f64>,
    pub counted: usize,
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

pub fn calc_gpa(courses: &[Course], tiers: &HashMap<String, CourseTier>) -> GpaSummary {
    let mut uw_sum = 0.0;
    let mut w_sum = 0.0;
    let mut counted = 0usize;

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
            .unwrap_or_else(|| CourseTier::infer(&c.title));
        let boosted = if base > 0.0 { base + tier.boost() } else { 0.0 };
        uw_sum += base;
        w_sum += boosted;
        counted += 1;
    }

    if counted == 0 {
        GpaSummary::default()
    } else {
        GpaSummary {
            unweighted: Some(uw_sum / counted as f64),
            weighted: Some(w_sum / counted as f64),
            counted,
        }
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
}
