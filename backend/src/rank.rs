use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::repo::{AffinityEvent, CandidateRow};

/// The deterministic ranking is deliberately small and explainable. It runs
/// after the channel's hard filters and before the page is sliced.
pub const CANDIDATE_LIMIT: i64 = 5_000;
pub const DIVERSITY_PREFIX: usize = 100;

#[derive(Debug, Clone, Default)]
pub struct AffinitySnapshot {
    pub sources: HashMap<String, f64>,
    pub kinds: HashMap<String, f64>,
    pub tags: HashMap<String, f64>,
    pub authors: HashMap<String, f64>,
    pub domains: HashMap<String, f64>,
}

impl AffinitySnapshot {
    pub fn from_events(events: &[AffinityEvent]) -> Self {
        let mut snapshot = Self::default();
        for event in events {
            let weight = interaction_weight(event);
            if weight == 0.0 {
                continue;
            }
            add(&mut snapshot.sources, &event.source_id, weight);
            add(&mut snapshot.kinds, &event.kind, weight);
            if let Some(author) = event.author.as_deref() {
                add(&mut snapshot.authors, author, weight);
            }
            if let Some(domain) = event
                .canonical_url
                .as_deref()
                .and_then(|value| url::Url::parse(value).ok())
                .and_then(|url| url.host_str().map(|host| host.to_ascii_lowercase()))
            {
                add(&mut snapshot.domains, &domain, weight);
            }
            if let Ok(tags) = serde_json::from_str::<Vec<String>>(&event.tags_json) {
                for tag in tags {
                    add(&mut snapshot.tags, &tag.to_lowercase(), weight);
                }
            }
        }
        normalize(&mut snapshot.sources);
        normalize(&mut snapshot.kinds);
        normalize(&mut snapshot.tags);
        normalize(&mut snapshot.authors);
        normalize(&mut snapshot.domains);
        snapshot
    }

    fn source(&self, source_id: &str) -> f64 {
        self.sources.get(source_id).copied().unwrap_or(0.0)
    }

    fn kind(&self, kind: &str) -> f64 {
        self.kinds.get(kind).copied().unwrap_or(0.0)
    }

    fn tag(&self, tag: &str) -> f64 {
        self.tags.get(&tag.to_lowercase()).copied().unwrap_or(0.0)
    }

    fn author(&self, author: Option<&str>) -> f64 {
        author
            .map(|value| self.authors.get(value).copied().unwrap_or(0.0))
            .unwrap_or(0.0)
    }

    fn domain(&self, domain: Option<&str>) -> f64 {
        domain
            .map(|value| self.domains.get(value).copied().unwrap_or(0.0))
            .unwrap_or(0.0)
    }
}

fn interaction_weight(event: &AffinityEvent) -> f64 {
    match event.interaction_kind.as_str() {
        "save" => 3.0,
        "unsave" => -1.0,
        "hide" => -3.0,
        "unhide" => 1.0,
        "more_like" => 2.0,
        "less_like" => -2.0,
        "open" => 0.25,
        "dwell" => (event.value / 30_000.0).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

fn add(map: &mut HashMap<String, f64>, key: &str, value: f64) {
    *map.entry(key.to_string()).or_insert(0.0) += value;
}

fn normalize(map: &mut HashMap<String, f64>) {
    for value in map.values_mut() {
        *value = (*value / 5.0).tanh();
    }
}

#[derive(Debug, Clone)]
pub struct RankContext<'a> {
    pub affinity: &'a AffinitySnapshot,
    pub now: DateTime<Utc>,
    /// A channel with explicit sources/labels gets a small channel-match
    /// boost. For You has no explicit membership and uses a neutral prior.
    pub explicit_sources: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Contribution {
    pub name: &'static str,
    pub value: f64,
    pub weight: f64,
    pub contribution: f64,
}

#[derive(Debug, Clone)]
pub struct ScoredItem {
    pub candidate: CandidateRow,
    pub score: f64,
    pub contributions: Vec<Contribution>,
    pub exploration: bool,
}

impl ScoredItem {
    pub fn reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        for contribution in &self.contributions {
            let label = match contribution.name {
                "Freshness" if contribution.contribution > 0.14 => Some("Fresh"),
                "Engagement" if contribution.contribution > 0.04 => Some("Popular"),
                "Channel match" if contribution.contribution > 0.08 => Some("Matches this channel"),
                "Tag/author/domain affinity" if contribution.contribution > 0.01 => {
                    Some("Matches your reading")
                }
                "Source/kind affinity" if contribution.contribution > 0.01 => {
                    Some("From a source you engage with")
                }
                "Seen penalty" if contribution.contribution < -0.01 => Some("Seen before"),
                "Read penalty" if contribution.contribution < -0.01 => Some("Already read"),
                _ => None,
            };
            if let Some(label) = label {
                reasons.push(label.to_string());
            }
        }
        if self.exploration {
            reasons.push("Exploration".to_string());
        }
        if reasons.is_empty() {
            reasons.push("Newest in this channel".to_string());
        }
        reasons
    }

    pub fn summary_score(&self) -> f64 {
        (self.score * 1000.0).round() / 1000.0
    }
}

pub fn rank(candidates: Vec<CandidateRow>, context: &RankContext<'_>) -> Vec<ScoredItem> {
    let mut seen = HashSet::new();
    let mut scored: Vec<ScoredItem> = candidates
        .into_iter()
        .filter(|candidate| {
            seen.insert(
                candidate
                    .dedupe_key
                    .clone()
                    .unwrap_or_else(|| candidate.id.clone()),
            )
        })
        .map(|candidate| score(candidate, context))
        .collect();

    scored.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                right
                    .candidate
                    .published_at
                    .cmp(&left.candidate.published_at)
            })
            .then_with(|| right.candidate.fetched_at.cmp(&left.candidate.fetched_at))
            .then_with(|| right.candidate.id.cmp(&left.candidate.id))
    });
    scored
}

fn score(candidate: CandidateRow, context: &RankContext<'_>) -> ScoredItem {
    let timestamp = candidate
        .published_at
        .as_deref()
        .unwrap_or(candidate.fetched_at.as_str());
    let age_hours = DateTime::parse_from_rfc3339(timestamp)
        .map(|value| {
            context
                .now
                .signed_duration_since(value.with_timezone(&Utc))
                .num_seconds()
                .max(0) as f64
                / 3600.0
        })
        .unwrap_or(0.0);
    let freshness = 0.5_f64.powf(age_hours / half_life_hours(&candidate.source_kind));

    let engagement_raw = (1.0 + candidate.score.unwrap_or(0.0).max(0.0)).ln()
        + (1.0 + candidate.comments_count.unwrap_or(0).max(0) as f64).ln();
    let engagement = engagement_raw / (engagement_raw + 2.0);

    let channel_match = if context.explicit_sources { 1.0 } else { 0.35 };

    let tags = candidate.tags();
    let tag_affinity = if tags.is_empty() {
        0.0
    } else {
        tags.iter()
            .map(|tag| context.affinity.tag(tag))
            .sum::<f64>()
            / tags.len() as f64
    };
    let author_affinity = context.affinity.author(candidate.author.as_deref());
    let domain_affinity = context.affinity.domain(candidate.domain().as_deref());
    let tag_author_domain = (tag_affinity + author_affinity + domain_affinity) / 3.0;
    let source_kind = (context.affinity.source(&candidate.source_id)
        + context.affinity.kind(&candidate.source_kind))
        / 2.0;

    let seen_penalty = candidate.seen_count.clamp(0, 5) as f64 / 5.0;
    let read_penalty = if candidate.read_at.is_some() {
        1.0
    } else {
        0.0
    };

    let contributions = vec![
        contribution("Freshness", freshness, 0.45),
        contribution("Engagement", engagement, 0.20),
        contribution("Channel match", channel_match, 0.15),
        contribution(
            "Tag/author/domain affinity",
            tag_author_domain.clamp(-1.0, 1.0),
            0.10,
        ),
        contribution("Source/kind affinity", source_kind.clamp(-1.0, 1.0), 0.10),
        contribution("Seen penalty", seen_penalty, -0.15),
        contribution("Read penalty", read_penalty, -0.50),
    ];
    let score = contributions
        .iter()
        .map(|entry| entry.contribution)
        .sum::<f64>();

    ScoredItem {
        candidate,
        score,
        contributions,
        exploration: false,
    }
}

fn contribution(name: &'static str, value: f64, weight: f64) -> Contribution {
    Contribution {
        name,
        value,
        weight,
        contribution: value * weight,
    }
}

fn half_life_hours(kind: &str) -> f64 {
    match kind {
        "hackernews" | "lobsters" => 6.0,
        "bluesky" | "mastodon" | "lemmy" | "piefed" => 12.0,
        "arxiv" | "huggingface" => 72.0,
        "github" | "steam" | "civitai" | "youtube" => 168.0,
        _ => 48.0,
    }
}

/// Keep the first `DIVERSITY_PREFIX` positions varied, then append the rest
/// in score order. Caps are measured over the last 20 selected items. Every
/// twentieth slot is offered to a deferred item from a source not already in
/// the recent window.
pub fn diversify(mut scored: Vec<ScoredItem>) -> Vec<ScoredItem> {
    if scored.len() <= 1 {
        return scored;
    }
    let mut selected: Vec<ScoredItem> = Vec::new();
    let mut deferred: Vec<ScoredItem> = Vec::new();
    for item in scored.drain(..) {
        if selected.len() >= DIVERSITY_PREFIX {
            deferred.push(item);
            continue;
        }
        let start = selected.len().saturating_sub(19);
        let recent = &selected[start..];
        let source_count = recent
            .iter()
            .filter(|entry| entry.candidate.source_id == item.candidate.source_id)
            .count();
        let author_count = item
            .candidate
            .author
            .as_deref()
            .map(|author| {
                recent
                    .iter()
                    .filter(|entry| entry.candidate.author.as_deref() == Some(author))
                    .count()
            })
            .unwrap_or(0);
        let domain = item.candidate.domain();
        let domain_count = domain
            .as_deref()
            .map(|domain| {
                recent
                    .iter()
                    .filter(|entry| entry.candidate.domain().as_deref() == Some(domain))
                    .count()
            })
            .unwrap_or(0);
        if source_count < 2 && author_count < 2 && domain_count < 3 {
            selected.push(item);
        } else {
            deferred.push(item);
        }
    }

    let mut selected_ids: HashSet<String> = selected
        .iter()
        .map(|entry| entry.candidate.id.clone())
        .collect();
    for slot in (19usize..selected.len()).step_by(20) {
        let start = slot.saturating_sub(19);
        let recent_sources: HashSet<&str> = selected[start..slot]
            .iter()
            .map(|entry| entry.candidate.source_id.as_str())
            .collect();
        let Some(position) = deferred.iter().position(|entry| {
            !recent_sources.contains(entry.candidate.source_id.as_str())
                && !selected_ids.contains(&entry.candidate.id)
        }) else {
            continue;
        };
        let mut exploration = deferred.remove(position);
        exploration.exploration = true;
        selected_ids.insert(exploration.candidate.id.clone());
        let replaced = std::mem::replace(&mut selected[slot], exploration);
        selected_ids.remove(&replaced.candidate.id);
        deferred.push(replaced);
    }
    selected.extend(deferred);
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, source: &str, hours_old: i64, score: f64) -> CandidateRow {
        let timestamp = (Utc::now() - chrono::Duration::hours(hours_old))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        CandidateRow {
            id: id.to_string(),
            source_id: source.to_string(),
            source_kind: "hackernews".to_string(),
            source_name: source.to_string(),
            title: format!("Item {id}"),
            url: Some(format!("https://example.com/{id}")),
            canonical_url: Some(format!("https://example.com/{id}")),
            author: Some("alice".to_string()),
            published_at: Some(timestamp.clone()),
            fetched_at: timestamp,
            snippet: String::new(),
            tags_json: "[\"rust\"]".to_string(),
            media_json: "[]".to_string(),
            score: Some(score),
            comments_count: Some(1),
            read_at: None,
            saved_at: None,
            hidden_at: None,
            seen_count: 0,
            dwell_ms: 0,
            dedupe_key: Some(format!("key-{id}")),
        }
    }

    #[test]
    fn freshness_and_engagement_order_items() {
        let affinity = AffinitySnapshot::default();
        let now = Utc::now();
        let ranked = rank(
            vec![
                candidate("old", "one", 72, 100.0),
                candidate("new", "one", 1, 0.0),
            ],
            &RankContext {
                affinity: &affinity,
                now,
                explicit_sources: false,
            },
        );
        assert_eq!(ranked[0].candidate.id, "new");
    }

    #[test]
    fn read_and_seen_penalties_are_applied() {
        let affinity = AffinitySnapshot::default();
        let now = Utc::now();
        let mut read = candidate("read", "one", 0, 0.0);
        read.read_at = Some(now.to_rfc3339());
        read.seen_count = 5;
        let ranked = rank(
            vec![candidate("fresh", "one", 0, 0.0), read],
            &RankContext {
                affinity: &affinity,
                now,
                explicit_sources: false,
            },
        );
        assert_eq!(ranked[0].candidate.id, "fresh");
        assert!(ranked[1].reasons().contains(&"Already read".to_string()));
    }

    #[test]
    fn affinity_events_influence_source_scores() {
        let events = vec![
            AffinityEvent {
                source_id: "one".to_string(),
                kind: "hackernews".to_string(),
                author: Some("alice".to_string()),
                canonical_url: Some("https://example.com/a".to_string()),
                tags_json: "[]".to_string(),
                interaction_kind: "save".to_string(),
                value: 1.0,
            },
            AffinityEvent {
                source_id: "two".to_string(),
                kind: "hackernews".to_string(),
                author: Some("bob".to_string()),
                canonical_url: Some("https://example.com/b".to_string()),
                tags_json: "[]".to_string(),
                interaction_kind: "hide".to_string(),
                value: 1.0,
            },
        ];
        let affinity = AffinitySnapshot::from_events(&events);
        assert!(affinity.source("one") > 0.0);
        assert!(affinity.source("two") < 0.0);
    }

    #[test]
    fn diversity_caps_the_first_window() {
        let affinity = AffinitySnapshot::default();
        let now = Utc::now();
        let mut candidates = Vec::new();
        for index in 0..60 {
            let source = format!("source-{}", index % 20);
            let mut item = candidate(&format!("{index}"), &source, index as i64, 0.0);
            item.author = Some(format!("author-{index}"));
            item.canonical_url = Some(format!("https://{index}.example.com/item"));
            candidates.push(item);
        }
        let ranked = diversify(rank(
            candidates,
            &RankContext {
                affinity: &affinity,
                now,
                explicit_sources: false,
            },
        ));
        let first_twenty = &ranked[..20];
        let from_one = first_twenty
            .iter()
            .filter(|entry| entry.candidate.source_id == "source-0")
            .count();
        assert!(from_one <= 2);
    }

    #[test]
    fn exploration_slots_are_marked() {
        let affinity = AffinitySnapshot::default();
        let now = Utc::now();
        let mut candidates = Vec::new();
        for index in 0..120 {
            let source = format!("source-{}", index % 40);
            let mut item = candidate(&format!("{index}"), &source, index as i64, 0.0);
            item.author = Some(format!("author-{index}"));
            item.canonical_url = Some(format!("https://{index}.example.com/item"));
            candidates.push(item);
        }
        let ranked = diversify(rank(
            candidates,
            &RankContext {
                affinity: &affinity,
                now,
                explicit_sources: false,
            },
        ));
        assert!(ranked.iter().take(100).any(|entry| entry.exploration));
    }
}
