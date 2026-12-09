use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::SqlitePool;

use crate::{
    db, rank,
    repo::{self, EvalInteractionRow},
};

const SEED: u64 = 42;

#[derive(Debug, Clone, Serialize)]
pub struct EvalReport {
    pub generated_at: String,
    pub database: String,
    pub seed: u64,
    pub labeled_items: usize,
    pub positives: usize,
    pub negatives: usize,
    pub train_items: usize,
    pub test_items: usize,
    pub note: Option<String>,
    pub strategies: Vec<StrategyReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StrategyReport {
    pub strategy: &'static str,
    pub precision_at_10: f64,
    pub recall_at_50: f64,
    pub ndcg_at_20: f64,
    pub auc: f64,
    pub diversity_at_20: f64,
    pub coverage_at_50: f64,
}

#[derive(Debug, Clone)]
struct EvalItem {
    id: String,
    source_id: String,
    features: Vec<String>,
    label: f64,
    timestamp: String,
    published_at: Option<String>,
    fetched_at: String,
    engagement: f64,
}

impl EvalItem {
    fn chronological_score(&self) -> f64 {
        self.published_at
            .as_deref()
            .or(Some(self.fetched_at.as_str()))
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map(|value| value.timestamp() as f64)
            .unwrap_or(0.0)
    }
}

pub async fn run_cli(args: &[String]) -> Result<()> {
    let json = args.iter().any(|arg| arg == "--json");
    let data_dir = std::env::var("FEED_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("data"));
    let db_path = data_dir.join("feed.db");
    if !db_path.exists() {
        anyhow::bail!(
            "database not found at {}; set FEED_DATA_DIR to the module data directory",
            db_path.display()
        );
    }
    let pool = db::connect(&db_path).await?;
    let report = run(&pool, &db_path).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_report(&report);
    }
    pool.close().await;
    Ok(())
}

pub async fn run(pool: &SqlitePool, db_path: &Path) -> Result<EvalReport> {
    let rows = repo::eval_interactions(pool).await?;
    let items = labeled_items(rows);
    let positives = items.iter().filter(|item| item.label >= 0.5).count();
    let negatives = items.len() - positives;
    let mut report = EvalReport {
        generated_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        database: db_path.display().to_string(),
        seed: SEED,
        labeled_items: items.len(),
        positives,
        negatives,
        train_items: 0,
        test_items: 0,
        note: None,
        strategies: Vec::new(),
    };

    if items.len() < 4 || positives == 0 || negatives == 0 {
        report.note = Some(
            "Not enough labeled items for a replay yet; save/unsave, more/less, open original, or dwell for at least a few items."
                .to_string(),
        );
        return Ok(report);
    }

    let mut ordered = items;
    ordered.sort_by(|left, right| {
        left.timestamp
            .cmp(&right.timestamp)
            .then_with(|| tie_break(&left.id).cmp(&tie_break(&right.id)))
    });
    let split = (ordered.len() * 7 / 10).clamp(1, ordered.len() - 1);
    let (train, test) = ordered.split_at(split);
    report.train_items = train.len();
    report.test_items = test.len();

    let training: Vec<(Vec<String>, f64)> = train
        .iter()
        .map(|item| (item.features.clone(), item.label))
        .collect();
    let model = rank::train_model(&training);

    let test_positives = test.iter().filter(|item| item.label >= 0.5).count();
    let test_negatives = test.len() - test_positives;
    if test_positives == 0 || test_negatives == 0 {
        report.note = Some(
            "The held-out split has only one label class; AUC/recall are not meaningful yet."
                .to_string(),
        );
    }

    let strategies = [
        (
            "chronological",
            test.iter()
                .map(|item| (item.chronological_score(), item))
                .collect::<Vec<_>>(),
        ),
        (
            "engagement",
            test.iter()
                .map(|item| (item.engagement, item))
                .collect::<Vec<_>>(),
        ),
        (
            "learned",
            test.iter()
                .map(|item| (model.probability(&item.features), item))
                .collect::<Vec<_>>(),
        ),
    ];
    for (name, scored) in strategies {
        report.strategies.push(StrategyReport {
            strategy: name,
            ..evaluate(scored, test.len())
        });
    }
    Ok(report)
}

fn labeled_items(rows: Vec<EvalInteractionRow>) -> Vec<EvalItem> {
    let mut latest: HashMap<String, (EvalInteractionRow, f64)> = HashMap::new();
    for row in rows {
        let Some(label) = interaction_label(&row) else {
            continue;
        };
        latest.insert(row.item_id.clone(), (row, label));
    }
    latest
        .into_values()
        .map(|(row, label)| EvalItem {
            id: row.item_id.clone(),
            source_id: row.source_id.clone(),
            features: rank::features_for_item(
                &row.source_id,
                &row.kind,
                row.author.as_deref(),
                row.canonical_url.as_deref(),
                &row.tags_json,
                row.language.as_deref(),
                &row.media_json,
            ),
            label,
            timestamp: row.created_at,
            published_at: row.published_at,
            fetched_at: row.fetched_at,
            engagement: (1.0 + row.score.unwrap_or(0.0).max(0.0)).ln()
                + (1.0 + row.comments_count.unwrap_or(0).max(0) as f64).ln(),
        })
        .collect()
}

fn interaction_label(row: &EvalInteractionRow) -> Option<f64> {
    match row.interaction_kind.as_str() {
        // Explicit agency signals are the labels that matter.
        "save" | "more_like" | "open_original" => Some(1.0),
        "unsave" | "less_like" => Some(0.0),
        // Long dwell is a weak positive used in training, not a binary label.
        "dwell" if row.value >= 20_000.0 => Some(0.65),
        _ => None,
    }
}

fn evaluate(mut scored: Vec<(f64, &EvalItem)>, total_items: usize) -> StrategyReport {
    scored.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| tie_break(&left.1.id).cmp(&tie_break(&right.1.id)))
    });
    let positives = scored.iter().filter(|(_, item)| item.label >= 0.5).count();
    let top = |limit: usize| -> Vec<&EvalItem> {
        scored.iter().take(limit).map(|(_, item)| *item).collect()
    };
    let precision_at_10 = if total_items == 0 {
        0.0
    } else {
        top(10).iter().filter(|item| item.label >= 0.5).count() as f64
            / (10.min(total_items) as f64)
    };
    let recall_at_50 = if positives == 0 {
        0.0
    } else {
        top(50).iter().filter(|item| item.label >= 0.5).count() as f64 / positives as f64
    };
    let dcg = top(20)
        .iter()
        .enumerate()
        .map(|(index, item)| {
            if item.label >= 0.5 {
                1.0 / ((index + 2) as f64).log2()
            } else {
                0.0
            }
        })
        .sum::<f64>();
    let ideal = (0..positives.min(20))
        .map(|index| 1.0 / ((index + 2) as f64).log2())
        .sum::<f64>();
    let ndcg_at_20 = if ideal == 0.0 { 0.0 } else { dcg / ideal };
    let auc = auc(&scored);
    let diversity_at_20 = if total_items == 0 {
        0.0
    } else {
        top(20)
            .iter()
            .map(|item| item.source_id.as_str())
            .collect::<HashSet<_>>()
            .len() as f64
            / 20.min(total_items) as f64
    };
    let test_sources: HashSet<&str> = scored
        .iter()
        .map(|(_, item)| item.source_id.as_str())
        .collect();
    let coverage_at_50 = if test_sources.is_empty() {
        0.0
    } else {
        top(50)
            .iter()
            .map(|item| item.source_id.as_str())
            .collect::<HashSet<_>>()
            .len() as f64
            / test_sources.len() as f64
    };

    StrategyReport {
        strategy: "",
        precision_at_10: round(precision_at_10),
        recall_at_50: round(recall_at_50),
        ndcg_at_20: round(ndcg_at_20),
        auc: round(auc),
        diversity_at_20: round(diversity_at_20),
        coverage_at_50: round(coverage_at_50),
    }
}

fn auc(scored: &[(f64, &EvalItem)]) -> f64 {
    let positives: Vec<f64> = scored
        .iter()
        .filter(|(_, item)| item.label >= 0.5)
        .map(|(score, _)| *score)
        .collect();
    let negatives: Vec<f64> = scored
        .iter()
        .filter(|(_, item)| item.label < 0.5)
        .map(|(score, _)| *score)
        .collect();
    if positives.is_empty() || negatives.is_empty() {
        return 0.0;
    }
    let mut correct = 0.0;
    for positive in &positives {
        for negative in &negatives {
            if positive > negative {
                correct += 1.0;
            } else if (positive - negative).abs() < 1e-12 {
                correct += 0.5;
            }
        }
    }
    correct / (positives.len() * negatives.len()) as f64
}

fn tie_break(value: &str) -> u64 {
    let mut hash = 14_695_981_039_346_656_037u64;
    for byte in value.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    hash ^ SEED
}

fn round(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn print_report(report: &EvalReport) {
    println!(
        "Feed replay · {} · seed {}",
        report.generated_at, report.seed
    );
    println!(
        "labeled {} · {} positive · {} negative · train {} · test {}",
        report.labeled_items,
        report.positives,
        report.negatives,
        report.train_items,
        report.test_items
    );
    if let Some(note) = report.note.as_deref() {
        println!("note: {note}");
    }
    if report.strategies.is_empty() {
        return;
    }
    println!();
    println!(
        "{:<14} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8}",
        "strategy", "P@10", "R@50", "NDCG@20", "AUC", "Div@20", "Cov@50"
    );
    for strategy in &report.strategies {
        println!(
            "{:<14} {:>8.3} {:>8.3} {:>8.3} {:>8.3} {:>8.3} {:>8.3}",
            strategy.strategy,
            strategy.precision_at_10,
            strategy.recall_at_50,
            strategy.ndcg_at_20,
            strategy.auc,
            strategy.diversity_at_20,
            strategy.coverage_at_50
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, source: &str, label: f64, score: f64) -> EvalItem {
        EvalItem {
            id: id.to_string(),
            source_id: source.to_string(),
            features: Vec::new(),
            label,
            timestamp: "2026-12-08T00:00:00.000Z".to_string(),
            published_at: None,
            fetched_at: "2026-12-08T00:00:00.000Z".to_string(),
            engagement: score,
        }
    }

    #[test]
    fn metrics_rank_a_known_list() {
        let positive = item("p", "one", 1.0, 2.0);
        let negative = item("n", "two", 0.0, 0.0);
        let report = evaluate(vec![(2.0, &positive), (1.0, &negative)], 2);
        assert_eq!(report.precision_at_10, 0.5);
        assert_eq!(report.recall_at_50, 1.0);
        assert_eq!(report.auc, 1.0);
        assert_eq!(report.diversity_at_20, 1.0);
    }

    #[test]
    fn interaction_labels_are_conservative() {
        let row = |kind: &str, value: f64| EvalInteractionRow {
            item_id: "item".to_string(),
            source_id: "source".to_string(),
            kind: "rss".to_string(),
            author: None,
            canonical_url: None,
            tags_json: "[]".to_string(),
            language: None,
            media_json: "[]".to_string(),
            published_at: None,
            fetched_at: "2026-12-08T00:00:00.000Z".to_string(),
            score: None,
            comments_count: None,
            interaction_kind: kind.to_string(),
            value,
            created_at: "2026-12-08T00:00:00.000Z".to_string(),
        };
        assert_eq!(interaction_label(&row("save", 1.0)), Some(1.0));
        assert_eq!(interaction_label(&row("more_like", 1.0)), Some(1.0));
        assert_eq!(interaction_label(&row("open_original", 1.0)), Some(1.0));
        assert_eq!(interaction_label(&row("unsave", 1.0)), Some(0.0));
        assert_eq!(interaction_label(&row("less_like", 1.0)), Some(0.0));
        assert_eq!(interaction_label(&row("hide", 1.0)), None);
        assert_eq!(interaction_label(&row("unhide", 1.0)), None);
        assert_eq!(interaction_label(&row("open", 1.0)), None);
        assert_eq!(interaction_label(&row("dwell", 3_000.0)), None);
        assert_eq!(interaction_label(&row("dwell", 30_000.0)), Some(0.65));
    }
}
