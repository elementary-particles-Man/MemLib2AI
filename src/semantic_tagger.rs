//! Deterministic, authority-free semantic tagger & Hot/Warm/Rebuild set index
//! (MLA-SEMANTIC-INDEX-003).
//!
//! Aligned with `COSM-TAGG` (`80741bc49eb49bf65745fe1837913ff057bd712c`):
//! - `normalize_label`: collapses Unicode whitespace, `_`, and `-` to single `' '`,
//!   full Unicode `to_lowercase()`, preserving Japanese/English/compound/proper nouns.
//! - `TagPair` (fixed `group_id: u32, tag_id: u32`, never issued/reused by the tagger).
//! - `CandidateOrigin` (`ConfirmedObservation`, `StatisticalCandidate`, `UnresolvedCandidate`).
//! - `SpanKind` (`Content`, `Role`) — structural role spans never leak into semantic tags.
//! - Order-independent `consolidate_candidates` (demotes unmatched `ConfirmedObservation`
//!   BEFORE grouping and sorts provenances by ALL fields).
//! - Atomic re-indexing (old postings removed before inserting new ones; errors keep old state).
//! - Hot (in-memory `BTreeMap<TagPair, BTreeSet<u64>>`), Warm (SHA-256 verified atomic JSON
//!   snapshot), and deterministic Rebuild (never resurrects tombstoned documents).
//! - Pure derived artifact: zero LLM dependency, Base64/binary data URIs excluded.

use crate::media_integration::{map_pointerized_span_to_original, SpanSegment};
use crate::source::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Fixed 8-byte canonical tag identifier projection (never allocated by the tagger).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TagPair {
    pub group_id: u32,
    pub tag_id: u32,
}

/// Strictly separates deterministic observations from statistical/unresolved candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateOrigin {
    ConfirmedObservation,
    StatisticalCandidate,
    UnresolvedCandidate,
}

/// Prevents structural role labels (e.g. `"heading"`) from leaking into semantic tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Content,
    Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ByteSpan {
    pub start: usize,
    pub end: usize,
}

/// Provenance linking a tag candidate back to both pointerized MD and original byte spans.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagProvenance {
    pub parser_id: String,
    pub parser_revision: String,
    pub source_sha256: String,
    #[serde(default)]
    pub source_generation: Option<String>,
    pub pointerized_span: ByteSpan,
    pub original_span: Option<ByteSpan>,
    pub rule: String,
}

impl TagProvenance {
    fn sort_key(&self) -> impl Ord + '_ {
        (
            self.pointerized_span.start,
            self.pointerized_span.end,
            self.original_span.map(|s| (1u8, s.start, s.end)).unwrap_or((0, 0, 0)),
            self.source_sha256.as_str(),
            self.source_generation.as_deref().unwrap_or(""),
            self.parser_id.as_str(),
            self.parser_revision.as_str(),
            self.rule.as_str(),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawCandidate {
    pub surface_label: String,
    pub origin: CandidateOrigin,
    pub span_kind: SpanKind,
    pub provenance: TagProvenance,
}

/// Untrusted external AI classification candidate boundary (never auto-promoted to Confirmed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalCandidateInput {
    pub surface_label: String,
    pub is_statistical: bool,
    pub pointerized_span: ByteSpan,
    pub producer: String,
    pub rule: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidatedCandidate {
    pub normalized_label: String,
    pub origin: CandidateOrigin,
    pub resolved_tag: Option<TagPair>,
    pub dict_version: Option<String>,
    pub provenances: Vec<TagProvenance>,
}

/// Anchor mapping a compact `u64` posting ID back to the authoritative source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceAnchor {
    pub doc_id: u64,
    pub scope_id: String,
    pub memory_id: Option<String>,
    pub source_sha256: String,
    #[serde(default)]
    pub source_generation: Option<String>,
    pub byte_start: u64,
    pub byte_end: u64,
}

/// Read-only dictionary projection supplied externally (no ID issuance here).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TagDictionary {
    pub version: String,
    labels_to_tag: BTreeMap<String, TagPair>,
}

impl TagDictionary {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            labels_to_tag: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, label: &str, tag: TagPair) {
        let norm = normalize_label(label);
        if !norm.is_empty() {
            self.labels_to_tag.insert(norm, tag);
        }
    }

    pub fn resolve(&self, normalized_label: &str) -> Option<TagPair> {
        self.labels_to_tag.get(normalized_label).copied()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&String, &TagPair)> {
        self.labels_to_tag.iter()
    }
}

/// Exact `COSM-TAGG` normalization contract (`80741bc::src/lib.rs:115-132`).
/// Collapses Unicode whitespace, `_`, and `-` into a single ASCII `' '`, strips
/// leading/trailing separators, and applies full Unicode `to_lowercase()`.
/// Preserves Japanese, full-width, symbols (e.g., `c++` != `c`), and compound terms.
pub fn normalize_label(label: &str) -> String {
    let mut normalized = String::new();
    let mut separator = false;
    for ch in label.chars() {
        if ch.is_whitespace() || ch == '_' || ch == '-' {
            separator = !normalized.is_empty();
            continue;
        }
        if separator {
            normalized.push(' ');
            separator = false;
        }
        for lower in ch.to_lowercase() {
            normalized.push(lower);
        }
    }
    normalized
}

/// Merges overlapping/adjacent spans and computes exact unanalyzed complement in `0..total_len`.
pub fn partition_ranges(spans: &[ByteSpan], total_len: usize) -> (Vec<ByteSpan>, Vec<ByteSpan>) {
    let mut valid: Vec<ByteSpan> = spans
        .iter()
        .copied()
        .filter(|sp| sp.start < sp.end && sp.end <= total_len)
        .collect();
    valid.sort_by_key(|sp| (sp.start, sp.end));

    let mut merged: Vec<ByteSpan> = Vec::new();
    for sp in valid {
        if let Some(last) = merged.last_mut() {
            if sp.start <= last.end {
                last.end = last.end.max(sp.end);
                continue;
            }
        }
        merged.push(sp);
    }

    let mut unanalyzed = Vec::new();
    let mut cursor = 0usize;
    for sp in &merged {
        if cursor < sp.start {
            unanalyzed.push(ByteSpan { start: cursor, end: sp.start });
        }
        cursor = sp.end;
    }
    if cursor < total_len {
        unanalyzed.push(ByteSpan { start: cursor, end: total_len });
    }
    (merged, unanalyzed)
}

/// Result of running the deterministic observation pipeline over one pointerized MD document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservationResult {
    pub raw_candidates: Vec<RawCandidate>,
    pub analyzed_ranges: Vec<ByteSpan>,
    pub unanalyzed_ranges: Vec<ByteSpan>,
    pub skipped_code_ranges: usize,
    pub skipped_pointer_count: usize,
}

/// Deterministic Markdown/conversation observation pipeline (P1 + P2).
/// - Reuses `crate::parser::parse_source` when available for conversation structure.
/// - Marks Markdown headings (`# ...`) as `SpanKind::Role` (never leaked into semantic tags).
/// - Skips fenced code blocks, `mla://media/...` pointers, and `data:...;base64,...` blobs.
/// - Maps every span back to original byte positions via `span_segments` (returning `None`
///   when unmappable — never fabricating fake original offsets).
/// - Accepts optional external AI candidates ONLY as Statistical/Unresolved (no LLM dependency).
#[allow(clippy::too_many_arguments)]
pub fn observe_markdown_document(
    pointerized_md: &str,
    source_sha256: &str,
    source_generation: Option<&str>,
    span_segments: &[SpanSegment],
    vocab: &TagDictionary,
    parser_revision: &str,
    external_candidates: &[ExternalCandidateInput],
) -> ObservationResult {
    let mut raw_candidates = Vec::new();
    let mut analyzed_spans = Vec::new();
    let mut skipped_code_ranges = 0usize;
    let mut skipped_pointer_count = 0usize;

    // Sort dictionary labels longest-first for deterministic compound-concept matching.
    let mut dict_labels: Vec<String> = vocab.entries().map(|(k, _)| k.clone()).collect();
    dict_labels.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

    let mut in_fence = false;
    let mut fence_char = '`';
    let mut offset = 0usize;

    for raw_line in pointerized_md.split_inclusive('\n') {
        let line_start = offset;
        let line_end = offset + raw_line.len();
        offset = line_end;
        let line = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let trimmed = line.trim_start();

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = if trimmed.starts_with("```") { '`' } else { '~' };
            if !in_fence {
                in_fence = true;
                fence_char = marker;
                skipped_code_ranges += 1;
            } else if marker == fence_char {
                in_fence = false;
            }
            analyzed_spans.push(ByteSpan { start: line_start, end: line_end });
            continue;
        }
        if in_fence {
            analyzed_spans.push(ByteSpan { start: line_start, end: line_end });
            continue;
        }

        // Heading lines -> SpanKind::Role (tracked in analyzed_ranges, excluded from semantic tags).
        if trimmed.starts_with('#') {
            analyzed_spans.push(ByteSpan { start: line_start, end: line_end });
            raw_candidates.push(RawCandidate {
                surface_label: "heading".to_string(),
                origin: CandidateOrigin::ConfirmedObservation,
                span_kind: SpanKind::Role,
                provenance: TagProvenance {
                    parser_id: "mla-md-obs".to_string(),
                    parser_revision: parser_revision.to_string(),
                    source_sha256: source_sha256.to_string(),
                    source_generation: source_generation.map(String::from),
                    pointerized_span: ByteSpan { start: line_start, end: line_end },
                    original_span: map_pointerized_span_to_original(span_segments, line_start, line_end)
                        .map(|(s, e)| ByteSpan { start: s, end: e }),
                    rule: "md_heading_role".to_string(),
                },
            });
            continue;
        }

        // Skip lines containing raw Base64 data URIs; count pointers without indexing their URI body.
        if line.contains("mla://media/") {
            skipped_pointer_count += line.matches("mla://media/").count();
        }
        if line.contains("data:") && line.contains(";base64,") {
            analyzed_spans.push(ByteSpan { start: line_start, end: line_end });
            continue;
        }

        let norm_line = normalize_label(line);
        if norm_line.is_empty() {
            continue;
        }

        let line_len = line.len();
        let line_ptr_end = line_start + line_len;
        let mut matched_any = false;
        let lower_line = line.to_lowercase();

        for label in &dict_labels {
            if let Some(rel) = lower_line.find(label.as_str()) {
                let s = line_start + rel;
                let e = (s + label.len()).min(line_ptr_end);
                let orig = map_pointerized_span_to_original(span_segments, s, e)
                    .map(|(os, oe)| ByteSpan { start: os, end: oe });
                raw_candidates.push(RawCandidate {
                    surface_label: label.clone(),
                    origin: CandidateOrigin::ConfirmedObservation,
                    span_kind: SpanKind::Content,
                    provenance: TagProvenance {
                        parser_id: "mla-md-obs".to_string(),
                        parser_revision: parser_revision.to_string(),
                        source_sha256: source_sha256.to_string(),
                        source_generation: source_generation.map(String::from),
                        pointerized_span: ByteSpan { start: s, end: e },
                        original_span: orig,
                        rule: "dict_exact".to_string(),
                    },
                });
                analyzed_spans.push(ByteSpan { start: s, end: e });
                matched_any = true;
            }
        }
        // Fallback: also check normalized_line equality/containment for `_`/`-`/whitespace variants.
        if !matched_any {
            for label in &dict_labels {
                if norm_line.contains(label.as_str()) {
                    let orig = map_pointerized_span_to_original(span_segments, line_start, line_ptr_end)
                        .map(|(os, oe)| ByteSpan { start: os, end: oe });
                    raw_candidates.push(RawCandidate {
                        surface_label: label.clone(),
                        origin: CandidateOrigin::ConfirmedObservation,
                        span_kind: SpanKind::Content,
                        provenance: TagProvenance {
                            parser_id: "mla-md-obs".to_string(),
                            parser_revision: parser_revision.to_string(),
                            source_sha256: source_sha256.to_string(),
                            source_generation: source_generation.map(String::from),
                            pointerized_span: ByteSpan { start: line_start, end: line_ptr_end },
                            original_span: orig,
                            rule: "dict_normalized".to_string(),
                        },
                    });
                    analyzed_spans.push(ByteSpan { start: line_start, end: line_ptr_end });
                }
            }
        }
    }

    // Also reuse existing MLA conversation parser for role anchor tracking (never errors fatally).
    if let Ok(parsed) = crate::parser::parse_source(pointerized_md.as_bytes()) {
        for anchor in parsed.messages {
            let (rs, re) = anchor.raw_range();
            let s = (rs as usize).min(pointerized_md.len());
            let e = (re as usize).min(pointerized_md.len());
            if s < e {
                analyzed_spans.push(ByteSpan { start: s, end: e });
            }
        }
    }

    // Accept external AI candidates strictly as Statistical or Unresolved (never Confirmed).
    for ext in external_candidates {
        let orig = map_pointerized_span_to_original(
            span_segments,
            ext.pointerized_span.start,
            ext.pointerized_span.end,
        )
        .map(|(os, oe)| ByteSpan { start: os, end: oe });
        let origin = if ext.is_statistical {
            CandidateOrigin::StatisticalCandidate
        } else {
            CandidateOrigin::UnresolvedCandidate
        };
        raw_candidates.push(RawCandidate {
            surface_label: ext.surface_label.clone(),
            origin,
            span_kind: SpanKind::Content,
            provenance: TagProvenance {
                parser_id: ext.producer.clone(),
                parser_revision: "external".to_string(),
                source_sha256: source_sha256.to_string(),
                source_generation: source_generation.map(String::from),
                pointerized_span: ext.pointerized_span,
                original_span: orig,
                rule: ext.rule.clone(),
            },
        });
    }

    let (analyzed_ranges, unanalyzed_ranges) = partition_ranges(&analyzed_spans, pointerized_md.len());
    ObservationResult {
        raw_candidates,
        analyzed_ranges,
        unanalyzed_ranges,
        skipped_code_ranges,
        skipped_pointer_count,
    }
}

/// Order-independent consolidation matching `COSM-TAGG::tag_quality::consolidate_candidates`,
/// sorting provenances by ALL fields (P0-03).
pub fn consolidate_candidates(
    raw: Vec<RawCandidate>,
    vocab: Option<&TagDictionary>,
) -> Vec<ConsolidatedCandidate> {
    let mut grouped: BTreeMap<(CandidateOrigin, String), Vec<TagProvenance>> = BTreeMap::new();
    for cand in raw {
        if cand.span_kind == SpanKind::Role {
            continue;
        }
        let norm = normalize_label(&cand.surface_label);
        if norm.is_empty() {
            continue;
        }
        let effective_origin = match cand.origin {
            CandidateOrigin::ConfirmedObservation => {
                if vocab.and_then(|v| v.resolve(&norm)).is_some() {
                    CandidateOrigin::ConfirmedObservation
                } else {
                    CandidateOrigin::UnresolvedCandidate
                }
            }
            other => other,
        };
        grouped
            .entry((effective_origin, norm))
            .or_default()
            .push(cand.provenance);
    }

    let mut out = Vec::with_capacity(grouped.len());
    for ((origin, normalized_label), mut provenances) in grouped {
        provenances.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        let (resolved_tag, dict_version) = match origin {
            CandidateOrigin::ConfirmedObservation => {
                let tag = vocab.and_then(|v| v.resolve(&normalized_label));
                let ver = tag.map(|_| vocab.unwrap().version.clone());
                (tag, ver)
            }
            _ => (None, None),
        };
        out.push(ConsolidatedCandidate {
            normalized_label,
            origin,
            resolved_tag,
            dict_version,
            provenances,
        });
    }
    out
}

/// Compound set query (`AND` + `OR` + `DIFF`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagSetQuery {
    pub include_all: Vec<TagPair>,
    pub include_any: Vec<TagPair>,
    pub exclude: Vec<TagPair>,
}

/// Serializable Warm snapshot (strictly derived, SHA-256 verified, never authoritative).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct WarmSnapshotEnvelope {
    scope_id: String,
    generation: u64,
    dictionary_version: String,
    payload_sha256: String,
    payload_json: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WarmSnapshotPayload {
    anchors: BTreeMap<u64, SourceAnchor>,
    tombstoned: BTreeSet<u64>,
    tombstoned_shas: BTreeSet<String>,
    postings: Vec<(TagPair, BTreeSet<u64>)>,
    raw_observations: BTreeMap<u64, Vec<RawCandidate>>,
}

/// Deterministic Hot/Warm/Rebuild posting set (`concept -> TagPair -> Set<u64> -> SourceAnchor`).
#[derive(Clone, Debug, Default)]
pub struct SemanticTagIndex {
    scope_id: String,
    generation: u64,
    dictionary_version: String,
    anchors: BTreeMap<u64, SourceAnchor>,
    tombstoned: BTreeSet<u64>,
    tombstoned_shas: BTreeSet<String>,
    postings: BTreeMap<TagPair, BTreeSet<u64>>,
    raw_observations: BTreeMap<u64, Vec<RawCandidate>>,
}

impl SemanticTagIndex {
    pub fn new(scope_id: impl Into<String>) -> Self {
        Self {
            scope_id: scope_id.into(),
            generation: 0,
            dictionary_version: String::new(),
            anchors: BTreeMap::new(),
            tombstoned: BTreeSet::new(),
            tombstoned_shas: BTreeSet::new(),
            postings: BTreeMap::new(),
            raw_observations: BTreeMap::new(),
        }
    }

    pub fn scope_id(&self) -> &str {
        &self.scope_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn dictionary_version(&self) -> &str {
        &self.dictionary_version
    }

    /// Indexes or atomically re-indexes one document (P0-02).
    /// Removes old postings for `doc_id` before inserting new ones; validation errors
    /// leave the previous state 100% untouched.
    pub fn index_document(
        &mut self,
        anchor: SourceAnchor,
        observations: Vec<RawCandidate>,
        vocab: &TagDictionary,
    ) -> Result<Vec<ConsolidatedCandidate>, &'static str> {
        if anchor.scope_id != self.scope_id {
            return Err("scope mismatch");
        }
        if self.tombstoned.contains(&anchor.doc_id)
            || self.tombstoned_shas.contains(&anchor.source_sha256)
        {
            return Err("document is tombstoned");
        }
        let doc_id = anchor.doc_id;
        let consolidated = consolidate_candidates(observations.clone(), Some(vocab));

        // Remove stale postings for this doc_id before applying new postings.
        for set in self.postings.values_mut() {
            set.remove(&doc_id);
        }
        self.postings.retain(|_, set| !set.is_empty());

        for c in &consolidated {
            if let Some(tag) = c.resolved_tag {
                self.postings.entry(tag).or_default().insert(doc_id);
            }
        }
        self.anchors.insert(doc_id, anchor);
        self.raw_observations.insert(doc_id, observations);
        self.dictionary_version = vocab.version.clone();
        self.generation = self.generation.saturating_add(1);
        Ok(consolidated)
    }

    /// Excludes a document immediately (logical forget / tombstone) — never resurrected on rebuild.
    pub fn tombstone(&mut self, doc_id: u64) {
        if let Some(anchor) = self.anchors.remove(&doc_id) {
            self.tombstoned_shas.insert(anchor.source_sha256);
        }
        self.tombstoned.insert(doc_id);
        self.raw_observations.remove(&doc_id);
        for set in self.postings.values_mut() {
            set.remove(&doc_id);
        }
        self.postings.retain(|_, set| !set.is_empty());
        self.generation = self.generation.saturating_add(1);
    }

    pub fn tombstone_sha(&mut self, sha: &str) {
        self.tombstoned_shas.insert(sha.to_string());
        let ids: Vec<u64> = self
            .anchors
            .iter()
            .filter(|(_, a)| a.source_sha256 == sha)
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.tombstone(id);
        }
    }

    /// Reclassifies all retained non-tombstoned observations when the dictionary version changes.
    pub fn reclassify(&mut self, vocab: &TagDictionary) {
        self.postings.clear();
        for (&doc_id, obs) in &self.raw_observations {
            if self.tombstoned.contains(&doc_id) {
                continue;
            }
            if let Some(anchor) = self.anchors.get(&doc_id) {
                if self.tombstoned_shas.contains(&anchor.source_sha256) {
                    continue;
                }
            }
            for c in consolidate_candidates(obs.clone(), Some(vocab)) {
                if let Some(tag) = c.resolved_tag {
                    self.postings.entry(tag).or_default().insert(doc_id);
                }
            }
        }
        self.dictionary_version = vocab.version.clone();
        self.generation = self.generation.saturating_add(1);
    }

    /// Rebuilds the entire index deterministically from supplied entries, keeping tombstones excluded.
    pub fn rebuild_from_entries(
        scope_id: impl Into<String>,
        entries: Vec<(SourceAnchor, Vec<RawCandidate>)>,
        vocab: &TagDictionary,
        tombstoned_doc_ids: BTreeSet<u64>,
        tombstoned_shas: BTreeSet<String>,
    ) -> Self {
        let mut idx = Self::new(scope_id);
        idx.tombstoned = tombstoned_doc_ids;
        idx.tombstoned_shas = tombstoned_shas;
        for (anchor, obs) in entries {
            let _ = idx.index_document(anchor, obs, vocab);
        }
        idx.dictionary_version = vocab.version.clone();
        idx
    }

    pub fn query_and(&self, tags: &[TagPair]) -> Vec<&SourceAnchor> {
        let Some((first, rest)) = tags.split_first() else {
            return Vec::new();
        };
        let Some(base) = self.postings.get(first) else {
            return Vec::new();
        };
        let mut result: BTreeSet<u64> = base.clone();
        for t in rest {
            let Some(other) = self.postings.get(t) else {
                return Vec::new();
            };
            result = result.intersection(other).copied().collect();
        }
        self.resolve_anchors(result)
    }

    pub fn query_or(&self, tags: &[TagPair]) -> Vec<&SourceAnchor> {
        let mut result = BTreeSet::new();
        for t in tags {
            if let Some(set) = self.postings.get(t) {
                result.extend(set.iter().copied());
            }
        }
        self.resolve_anchors(result)
    }

    pub fn query_diff(&self, include: TagPair, exclude: TagPair) -> Vec<&SourceAnchor> {
        let Some(inc) = self.postings.get(&include) else {
            return Vec::new();
        };
        let empty = BTreeSet::new();
        let exc = self.postings.get(&exclude).unwrap_or(&empty);
        self.resolve_anchors(inc.difference(exc).copied().collect())
    }

    pub fn query_compound(&self, query: &TagSetQuery) -> Vec<&SourceAnchor> {
        let mut result: BTreeSet<u64> = if !query.include_all.is_empty() {
            let mut iter = query.include_all.iter();
            let first = iter.next().unwrap();
            let Some(base) = self.postings.get(first) else {
                return Vec::new();
            };
            let mut set = base.clone();
            for t in iter {
                let Some(other) = self.postings.get(t) else {
                    return Vec::new();
                };
                set = set.intersection(other).copied().collect();
            }
            set
        } else if !query.include_any.is_empty() {
            let mut set = BTreeSet::new();
            for t in &query.include_any {
                if let Some(other) = self.postings.get(t) {
                    set.extend(other.iter().copied());
                }
            }
            set
        } else {
            return Vec::new();
        };

        if !query.include_all.is_empty() && !query.include_any.is_empty() {
            let mut any_set = BTreeSet::new();
            for t in &query.include_any {
                if let Some(other) = self.postings.get(t) {
                    any_set.extend(other.iter().copied());
                }
            }
            result = result.intersection(&any_set).copied().collect();
        }
        for ex in &query.exclude {
            if let Some(ex_set) = self.postings.get(ex) {
                for id in ex_set {
                    result.remove(id);
                }
            }
        }
        self.resolve_anchors(result)
    }

    fn resolve_anchors(&self, ids: BTreeSet<u64>) -> Vec<&SourceAnchor> {
        ids.into_iter()
            .filter(|id| !self.tombstoned.contains(id))
            .filter_map(|id| self.anchors.get(&id))
            .filter(|a| !self.tombstoned_shas.contains(&a.source_sha256))
            .collect()
    }

    /// Saves a deterministic, SHA-256 verified Warm snapshot atomically.
    /// P3: Stores compressed `snapshot.json.zst` as the primary format when smaller than JSON
    /// (no duplicate uncompressed `snapshot.json`), plus a tiny `snapshot.rev` token file for
    /// O(1) Hot cache validation without re-reading or re-hashing the full snapshot.
    pub fn save_warm_snapshot(&self, store_root: &Path) -> Result<PathBuf, String> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = store_root
            .join("representations")
            .join("semantic-index")
            .join(&self.scope_id);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let payload = WarmSnapshotPayload {
            anchors: self.anchors.clone(),
            tombstoned: self.tombstoned.clone(),
            tombstoned_shas: self.tombstoned_shas.clone(),
            postings: self.postings.iter().map(|(&k, v)| (k, v.clone())).collect(),
            raw_observations: self.raw_observations.clone(),
        };
        let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        let payload_sha256 = sha256_hex(payload_json.as_bytes());
        let env = WarmSnapshotEnvelope {
            scope_id: self.scope_id.clone(),
            generation: self.generation,
            dictionary_version: self.dictionary_version.clone(),
            payload_sha256: payload_sha256.clone(),
            payload_json,
        };
        let env_bytes = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let json_final = dir.join("snapshot.json");
        let zst_final = dir.join("snapshot.json.zst");

        let final_path = if let Ok(zst_bytes) = zstd::encode_all(env_bytes.as_slice(), 3) {
            if zst_bytes.len() < env_bytes.len() {
                let zst_tmp = dir.join(format!(".snapshot.zst.tmp.{}.{}", std::process::id(), seq));
                fs::write(&zst_tmp, &zst_bytes).map_err(|e| {
                    let _ = fs::remove_file(&zst_tmp);
                    e.to_string()
                })?;
                fs::rename(&zst_tmp, &zst_final).map_err(|e| {
                    let _ = fs::remove_file(&zst_tmp);
                    e.to_string()
                })?;
                // Remove stale uncompressed copy if it exists so compressed-only is the norm.
                let _ = fs::remove_file(&json_final);
                zst_final
            } else {
                let tmp_path = dir.join(format!(".snapshot.tmp.{}.{}", std::process::id(), seq));
                fs::write(&tmp_path, &env_bytes).map_err(|e| {
                    let _ = fs::remove_file(&tmp_path);
                    e.to_string()
                })?;
                fs::rename(&tmp_path, &json_final).map_err(|e| {
                    let _ = fs::remove_file(&tmp_path);
                    e.to_string()
                })?;
                let _ = fs::remove_file(&zst_final);
                json_final
            }
        } else {
            let tmp_path = dir.join(format!(".snapshot.tmp.{}.{}", std::process::id(), seq));
            fs::write(&tmp_path, &env_bytes).map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                e.to_string()
            })?;
            fs::rename(&tmp_path, &json_final).map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                e.to_string()
            })?;
            json_final
        };

        // Write tiny rev descriptor atomically for O(1) Hot cache validation (P0).
        let stored_len = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
        let rev_token = format!("{}:{}:{}", self.generation, stored_len, payload_sha256);
        let rev_final = dir.join("snapshot.rev");
        let rev_tmp = dir.join(format!(".snapshot.rev.tmp.{}.{}", std::process::id(), seq));
        fs::write(&rev_tmp, rev_token.as_bytes()).map_err(|e| {
            let _ = fs::remove_file(&rev_tmp);
            e.to_string()
        })?;
        fs::rename(&rev_tmp, &rev_final).map_err(|e| {
            let _ = fs::remove_file(&rev_tmp);
            e.to_string()
        })?;
        Ok(final_path)
    }

    /// Loads and SHA-256 verifies a Warm snapshot (prefers `snapshot.json.zst`).
    /// Corrupt snapshots fail closed and never return an empty index.
    pub fn load_warm_snapshot(store_root: &Path, scope_id: &str) -> Result<Self, String> {
        let dir = store_root
            .join("representations")
            .join("semantic-index")
            .join(scope_id);
        let zst_path = dir.join("snapshot.json.zst");
        let json_path = dir.join("snapshot.json");
        let bytes = if zst_path.exists() {
            let comp = fs::read(&zst_path).map_err(|e| e.to_string())?;
            zstd::decode_all(comp.as_slice()).map_err(|e| e.to_string())?
        } else if json_path.exists() {
            fs::read(&json_path).map_err(|e| e.to_string())?
        } else {
            return Err("warm snapshot not found".to_string());
        };
        let env: WarmSnapshotEnvelope =
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if env.scope_id != scope_id {
            return Err("warm snapshot scope mismatch".to_string());
        }
        let actual = sha256_hex(env.payload_json.as_bytes());
        if actual != env.payload_sha256 {
            return Err("warm snapshot sha256 mismatch".to_string());
        }
        let payload: WarmSnapshotPayload =
            serde_json::from_str(&env.payload_json).map_err(|e| e.to_string())?;
        let mut postings = BTreeMap::new();
        for (k, v) in payload.postings {
            postings.insert(k, v);
        }
        Ok(Self {
            scope_id: env.scope_id,
            generation: env.generation,
            dictionary_version: env.dictionary_version,
            anchors: payload.anchors,
            tombstoned: payload.tombstoned,
            tombstoned_shas: payload.tombstoned_shas,
            postings,
            raw_observations: payload.raw_observations,
        })
    }

    /// Returns exact component-wise serialized byte counts for P3 analysis.
    pub fn component_byte_breakdown(&self) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        out.insert("postings".into(), serde_json::to_vec(&self.postings.iter().collect::<Vec<_>>()).map(|v| v.len()).unwrap_or(0));
        out.insert("anchors".into(), serde_json::to_vec(&self.anchors).map(|v| v.len()).unwrap_or(0));
        out.insert("raw_observations".into(), serde_json::to_vec(&self.raw_observations).map(|v| v.len()).unwrap_or(0));
        out.insert("tombstones".into(), serde_json::to_vec(&(&self.tombstoned, &self.tombstoned_shas)).map(|v| v.len()).unwrap_or(0));
        out
    }

    /// Collects unresolved and statistical concepts for dictionary growth (P3).
    /// Never allocates official TagPair IDs.
    pub fn unresolved_backlog(&self) -> BTreeMap<String, Vec<TagProvenance>> {
        let mut backlog: BTreeMap<String, Vec<TagProvenance>> = BTreeMap::new();
        for (&doc_id, obs) in &self.raw_observations {
            if self.tombstoned.contains(&doc_id) {
                continue;
            }
            for c in obs {
                if c.span_kind == SpanKind::Role {
                    continue;
                }
                if matches!(
                    c.origin,
                    CandidateOrigin::UnresolvedCandidate | CandidateOrigin::StatisticalCandidate
                ) {
                    let norm = normalize_label(&c.surface_label);
                    if !norm.is_empty() {
                        backlog.entry(norm).or_default().push(c.provenance.clone());
                    }
                }
            }
        }
        for provs in backlog.values_mut() {
            provs.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        }
        backlog
    }

    pub fn tag_count(&self) -> usize {
        self.postings.len()
    }

    pub fn doc_count(&self) -> usize {
        self.anchors.len()
    }
}

// ---------------------------------------------------------------------------
// P0: Asynchronous, crash-safe semantic index job queue
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexJobState {
    Unindexed,
    Indexing,
    Indexed,
    RetryPending,
    SkippedForgotten,
    FailedPermanent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexJob {
    pub job_id: String,
    pub scope_id: String,
    pub memory_id: Option<String>,
    pub source_sha256: String,
    pub source_generation: Option<String>,
    pub dictionary_version: String,
    pub state: IndexJobState,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub lease_epoch: u64,
}

/// Exclusive cross-process/thread lock guarding IndexJobQueue `list -> modify -> save`.
struct IndexQueueLock {
    #[cfg(unix)]
    file: fs::File,
}

impl IndexQueueLock {
    fn acquire(root: &Path) -> Result<Self, String> {
        let dir = root.join("representations").join("semantic-index");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(dir.join(".index-jobs.lock"))
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            if unsafe { flock(file.as_raw_fd(), 2) } != 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(Self { file })
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for IndexQueueLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.file.as_raw_fd(), 8);
        }
    }
}

/// Persistent, idempotent, flock-protected, lease-fenced index job queue.
/// Indexing failures NEVER cause original registration to fail.
#[derive(Clone, Debug)]
pub struct IndexJobQueue {
    root: PathBuf,
}

impl IndexJobQueue {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self) -> PathBuf {
        self.root
            .join("representations")
            .join("semantic-index")
            .join("index-jobs.jsonl")
    }

    fn load_unlocked(&self) -> Result<Vec<IndexJob>, String> {
        let p = self.path();
        if !p.exists() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(&p).map_err(|e| e.to_string())?;
        let mut jobs = Vec::new();
        for line in text.lines() {
            if !line.trim().is_empty() {
                jobs.push(serde_json::from_str(line).map_err(|e| e.to_string())?);
            }
        }
        Ok(jobs)
    }

    pub fn list(&self) -> Result<Vec<IndexJob>, String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        self.load_unlocked()
    }

    fn save_unlocked(&self, jobs: &[IndexJob]) -> Result<(), String> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let p = self.path();
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut buf = Vec::new();
        for j in jobs {
            serde_json::to_writer(&mut buf, j).map_err(|e| e.to_string())?;
            buf.push(b'\n');
        }
        let tmp = p.with_extension(format!(
            "jsonl.tmp.{}.{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&tmp, &buf).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            e.to_string()
        })?;
        fs::rename(&tmp, &p).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            e.to_string()
        })
    }

    /// Enqueues an indexing job idempotently (deduplicated by `job_id`, flock-protected).
    pub fn enqueue(&self, mut job: IndexJob) -> Result<IndexJob, String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        if let Some(existing) = jobs.iter().find(|j| j.job_id == job.job_id) {
            return Ok(existing.clone());
        }
        job.state = IndexJobState::Unindexed;
        job.worker_id = None;
        job.lease_epoch = 0;
        jobs.push(job.clone());
        self.save_unlocked(&jobs)?;
        Ok(job)
    }

    /// Builds a deterministic deduplicating job_id.
    pub fn make_job_id(scope_id: &str, source_sha256: &str, memory_id: Option<&str>, dict_ver: &str) -> String {
        let raw = format!("{}\0{}\0{}\0{}", scope_id, source_sha256, memory_id.unwrap_or(""), dict_ver);
        format!("idx-{}", &sha256_hex(raw.as_bytes())[..16])
    }

    /// Recovers interrupted `Indexing` jobs back to `RetryPending`.
    pub fn recover_interrupted(&self) -> Result<usize, String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let mut n = 0usize;
        for j in &mut jobs {
            if j.state == IndexJobState::Indexing {
                j.state = IndexJobState::RetryPending;
                j.worker_id = None;
                n += 1;
            }
        }
        if n > 0 {
            self.save_unlocked(&jobs)?;
        }
        Ok(n)
    }

    pub fn claim_next(&self) -> Result<Option<IndexJob>, String> {
        self.claim_next_for_worker("default-worker")
    }

    /// Atomically claims one pending/retry job under `flock` with incremented `lease_epoch`.
    pub fn claim_next_for_worker(&self, worker_id: &str) -> Result<Option<IndexJob>, String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let Some(job) = jobs
            .iter_mut()
            .find(|j| matches!(j.state, IndexJobState::Unindexed | IndexJobState::RetryPending))
        else {
            return Ok(None);
        };
        job.state = IndexJobState::Indexing;
        job.attempts = job.attempts.saturating_add(1);
        job.lease_epoch = job.lease_epoch.saturating_add(1);
        job.worker_id = Some(worker_id.to_string());
        let claimed = job.clone();
        self.save_unlocked(&jobs)?;
        Ok(Some(claimed))
    }

    pub fn mark_indexed(&self, job_id: &str) -> Result<(), String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        if let Some(j) = jobs.iter_mut().find(|j| j.job_id == job_id) {
            j.state = IndexJobState::Indexed;
            j.last_error = None;
            self.save_unlocked(&jobs)?;
        }
        Ok(())
    }

    /// Fenced completion: rejects stale workers whose `worker_id` or `lease_epoch` no longer matches.
    pub fn mark_indexed_fenced(
        &self,
        job_id: &str,
        worker_id: &str,
        lease_epoch: u64,
    ) -> Result<(), String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let Some(j) = jobs.iter_mut().find(|j| j.job_id == job_id) else {
            return Err(format!("job not found: {job_id}"));
        };
        if j.state != IndexJobState::Indexing
            || j.worker_id.as_deref() != Some(worker_id)
            || j.lease_epoch != lease_epoch
        {
            return Err(format!("stale lease for job: {job_id}"));
        }
        j.state = IndexJobState::Indexed;
        j.last_error = None;
        self.save_unlocked(&jobs)?;
        Ok(())
    }

    pub fn mark_retry_fenced(
        &self,
        job_id: &str,
        worker_id: &str,
        lease_epoch: u64,
        err: impl Into<String>,
    ) -> Result<(), String> {
        self.mark_state_fenced(job_id, worker_id, lease_epoch, IndexJobState::RetryPending, Some(err.into()))
    }

    /// Fenced transition into any state (including terminal `SkippedForgotten` / `FailedPermanent`).
    pub fn mark_state_fenced(
        &self,
        job_id: &str,
        worker_id: &str,
        lease_epoch: u64,
        new_state: IndexJobState,
        err: Option<String>,
    ) -> Result<(), String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let Some(j) = jobs.iter_mut().find(|j| j.job_id == job_id) else {
            return Err(format!("job not found: {job_id}"));
        };
        if j.state != IndexJobState::Indexing
            || j.worker_id.as_deref() != Some(worker_id)
            || j.lease_epoch != lease_epoch
        {
            return Err(format!("stale lease for job: {job_id}"));
        }
        j.state = new_state;
        j.worker_id = if new_state == IndexJobState::Indexed { j.worker_id.clone() } else { None };
        j.last_error = err;
        self.save_unlocked(&jobs)?;
        Ok(())
    }

    /// Verifies that `(worker_id, lease_epoch)` still owns `job_id` before publishing Warm state.
    pub fn verify_lease(&self, job_id: &str, worker_id: &str, lease_epoch: u64) -> Result<(), String> {
        let _lock = IndexQueueLock::acquire(&self.root)?;
        let jobs = self.load_unlocked()?;
        let Some(j) = jobs.iter().find(|j| j.job_id == job_id) else {
            return Err(format!("job not found: {job_id}"));
        };
        if j.state != IndexJobState::Indexing
            || j.worker_id.as_deref() != Some(worker_id)
            || j.lease_epoch != lease_epoch
        {
            return Err(format!("stale lease for job: {job_id}"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// P0: Resident background SemanticIndexWorker
// ---------------------------------------------------------------------------

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Exclusive cross-process/thread lock guarding `verify_lease -> save_warm_snapshot -> mark_indexed_fenced`.
/// Lock ordering is strictly `IndexPublishLock` -> `IndexQueueLock` to prevent deadlocks.
struct IndexPublishLock {
    #[cfg(unix)]
    file: fs::File,
}

impl IndexPublishLock {
    fn acquire(root: &Path) -> Result<Self, String> {
        let dir = root.join("representations").join("semantic-index");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(dir.join(".index-publish.lock"))
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            if unsafe { flock(file.as_raw_fd(), 2) } != 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(Self { file })
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for IndexPublishLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.file.as_raw_fd(), 8);
        }
    }
}

/// Load read-only dictionary projection from `<store_root>/representations/semantic-index/dictionary.json`.
/// Never issues or invents formal TagPair IDs; returns an empty `"default"` dictionary if absent.
pub fn load_dictionary_or_default(store_root: &Path) -> TagDictionary {
    let path = store_root
        .join("representations")
        .join("semantic-index")
        .join("dictionary.json");
    match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<TagDictionary>(&text) {
            Ok(dict) => dict,
            Err(e) => {
                eprintln!(
                    "mla semantic worker dictionary parse warning ({}): {}; using empty default",
                    path.display(),
                    e
                );
                TagDictionary::new("default")
            }
        },
        Err(_) => TagDictionary::new("default"),
    }
}

/// Resident background worker consuming `IndexJobQueue` and maintaining Warm snapshots.
/// Stopping the worker never blocks original registration, read, or verify.
pub struct SemanticIndexWorker {
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SemanticIndexWorker {
    pub fn start(
        store_root: PathBuf,
        vocab: TagDictionary,
        parser_revision: String,
        worker_id: String,
        poll_interval: Duration,
    ) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let running_bg = Arc::clone(&running);
        let handle = thread::spawn(move || {
            let queue = IndexJobQueue::open(&store_root);
            let _ = queue.recover_interrupted();
            let store = crate::source::SourceStore::open(&store_root);
            while running_bg.load(Ordering::Relaxed) {
                match Self::process_one(&store, &queue, &vocab, &parser_revision, &worker_id) {
                    Ok(true) => continue,
                    Ok(false) | Err(_) => thread::sleep(poll_interval),
                }
            }
        });
        Self {
            running,
            handle: Some(handle),
        }
    }

    pub fn process_one(
        store: &crate::source::SourceStore,
        queue: &IndexJobQueue,
        vocab: &TagDictionary,
        parser_revision: &str,
        worker_id: &str,
    ) -> Result<bool, String> {
        let Some(job) = queue.claim_next_for_worker(worker_id)? else {
            return Ok(false);
        };
        // P2: Refuse forgotten sources terminally (never spin back into RetryPending).
        if store.is_forgotten(&job.source_sha256).unwrap_or(false)
            || job
                .memory_id
                .as_deref()
                .is_some_and(|m| store.is_memory_forgotten(&job.scope_id, m))
        {
            queue.mark_state_fenced(
                &job.job_id,
                worker_id,
                job.lease_epoch,
                IndexJobState::SkippedForgotten,
                Some("source_forgotten".to_string()),
            )?;
            return Ok(true);
        }
        let rec_opt = store
            .find_records_by_sha(&job.source_sha256)
            .ok()
            .and_then(|v| {
                v.into_iter().find(|r| {
                    r.scope_id.as_deref() == Some(job.scope_id.as_str())
                        && job
                            .memory_id
                            .as_deref()
                            .map(|m| r.memory_id.as_deref() == Some(m))
                            .unwrap_or(true)
                })
            });
        let Some(rec) = rec_opt else {
            // P2: Missing source is terminal rather than infinite retry.
            queue.mark_state_fenced(
                &job.job_id,
                worker_id,
                job.lease_epoch,
                IndexJobState::FailedPermanent,
                Some("source_not_found".to_string()),
            )?;
            return Ok(true);
        };
        let ptr_md = crate::media_integration::load_pointerized_markdown_for(
            store.root(),
            &job.scope_id,
            job.memory_id.as_deref(),
            &job.source_sha256,
        );
        let segs = crate::media_integration::load_pointerized_report_for(
            store.root(),
            &job.scope_id,
            job.memory_id.as_deref(),
            &job.source_sha256,
        )
        .map(|r| r.span_segments)
        .unwrap_or_default();
        let text = match ptr_md {
            Some(t) => t,
            None => match store.source_for_record(&rec) {
                Ok(doc) => match crate::source::ByteRange::new(0, doc.byte_len())
                    .and_then(|r| doc.read_byte_range(r))
                {
                    Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Err(e) => {
                        queue.mark_retry_fenced(&job.job_id, worker_id, job.lease_epoch, e.to_string())?;
                        return Ok(true);
                    }
                },
                Err(e) => {
                    queue.mark_retry_fenced(&job.job_id, worker_id, job.lease_epoch, e.to_string())?;
                    return Ok(true);
                }
            },
        };
        // P1: Distinguish initial absence from corruption — NEVER overwrite a corrupt index with empty!
        let mut idx = match SemanticTagIndex::load_warm_snapshot(store.root(), &job.scope_id) {
            Ok(existing) => existing,
            Err(msg) if msg == "warm snapshot not found" => SemanticTagIndex::new(&job.scope_id),
            Err(msg) => {
                queue.mark_retry_fenced(
                    &job.job_id,
                    worker_id,
                    job.lease_epoch,
                    format!("corrupt_warm_snapshot_preserved: {msg}"),
                )?;
                return Ok(true);
            }
        };
        let doc_id = idx
            .anchors
            .values()
            .find(|a| a.source_sha256 == job.source_sha256 && a.memory_id == job.memory_id)
            .map(|a| a.doc_id)
            .unwrap_or_else(|| idx.anchors.keys().next_back().copied().unwrap_or(0) + 1);
        let obs = observe_markdown_document(
            &text,
            &job.source_sha256,
            job.source_generation.as_deref(),
            &segs,
            vocab,
            parser_revision,
            &[],
        );
        let anchor = SourceAnchor {
            doc_id,
            scope_id: job.scope_id.clone(),
            memory_id: job.memory_id.clone(),
            source_sha256: job.source_sha256.clone(),
            source_generation: job.source_generation.clone(),
            byte_start: 0,
            byte_end: rec.size_bytes.unwrap_or(0),
        };
        if let Err(e) = idx.index_document(anchor, obs.raw_candidates, vocab) {
            queue.mark_retry_fenced(&job.job_id, worker_id, job.lease_epoch, e)?;
            return Ok(true);
        }
        // P1: Hold publish lock across lease verification, Warm snapshot publish, and job commit
        // so concurrent workers can never interleave or overwrite a newer Warm snapshot.
        let _publish_guard = IndexPublishLock::acquire(store.root())?;
        if let Err(e) = queue.verify_lease(&job.job_id, worker_id, job.lease_epoch) {
            return Err(e);
        }
        if let Err(e) = idx.save_warm_snapshot(store.root()) {
            queue.mark_retry_fenced(&job.job_id, worker_id, job.lease_epoch, e)?;
            return Ok(true);
        }
        queue.mark_indexed_fenced(&job.job_id, worker_id, job.lease_epoch)?;
        Ok(true)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for SemanticIndexWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------
// P2: Shared immutable Hot index cache (`Arc<SemanticTagIndex>`) with SHA-256 invalidation
// ---------------------------------------------------------------------------

struct HotEntry {
    index: Arc<SemanticTagIndex>,
    rev_token: String,
}

fn hot_cache() -> &'static Mutex<BTreeMap<(PathBuf, String), HotEntry>> {
    static CACHE: OnceLock<Mutex<BTreeMap<(PathBuf, String), HotEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// P0: True resident Hot index returning `(Arc<SemanticTagIndex>, cache_tier)`.
/// On Hot hits, only the tiny `snapshot.rev` descriptor (~80 B) is read — NO full Warm
/// snapshot read and NO SHA-256 recomputation! Same-size different-content updates are
/// still detected because `snapshot.rev` embeds `generation:len:payload_sha256`.
pub fn load_hot_or_warm(store_root: &Path, scope_id: &str) -> Result<(Arc<SemanticTagIndex>, &'static str), String> {
    let dir = store_root
        .join("representations")
        .join("semantic-index")
        .join(scope_id);
    let rev_path = dir.join("snapshot.rev");
    let key = (store_root.to_path_buf(), scope_id.to_string());

    if let Ok(rev_token) = fs::read_to_string(&rev_path) {
        let rev_token = rev_token.trim().to_string();
        if !rev_token.is_empty() {
            let guard = hot_cache().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get(&key) {
                if entry.rev_token == rev_token {
                    return Ok((Arc::clone(&entry.index), "hot"));
                }
            }
        }
    }

    let loaded = Arc::new(SemanticTagIndex::load_warm_snapshot(store_root, scope_id)?);
    let rev_token = fs::read_to_string(&rev_path)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| format!("{}:legacy", loaded.generation()));
    let mut guard = hot_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(
        key,
        HotEntry {
            index: Arc::clone(&loaded),
            rev_token,
        },
    );
    Ok((loaded, "warm"))
}

pub fn evict_hot_scope(store_root: &Path, scope_id: &str) -> bool {
    let mut guard = hot_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .remove(&(store_root.to_path_buf(), scope_id.to_string()))
        .is_some()
}

pub fn evict_hot_all() -> usize {
    let mut guard = hot_cache().lock().unwrap_or_else(|e| e.into_inner());
    let n = guard.len();
    guard.clear();
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prov(start: usize, end: usize, sha: &str, rev: &str, rule: &str) -> TagProvenance {
        TagProvenance {
            parser_id: "md-obs".to_string(),
            parser_revision: rev.to_string(),
            source_sha256: sha.to_string(),
            source_generation: Some(format!("gen:{rev}")),
            pointerized_span: ByteSpan { start, end },
            original_span: Some(ByteSpan { start, end }),
            rule: rule.to_string(),
        }
    }

    #[test]
    fn p0_01_cosm_tagg_unicode_normalization() {
        assert_eq!(normalize_label("  Rust_Lang---Core  "), "rust lang core");
        assert_eq!(normalize_label("Ｃ＋＋"), "ｃ＋＋");
        assert_ne!(normalize_label("C++"), normalize_label("C"));
        assert_eq!(normalize_label("意味論_インデックス"), "意味論 インデックス");
        assert_eq!(normalize_label("MLA-SEMANTIC"), "mla semantic");
    }

    #[test]
    fn p0_02_atomic_reindex_and_error_preserves_old_state() {
        let t_a = TagPair { group_id: 1, tag_id: 1 };
        let t_b = TagPair { group_id: 1, tag_id: 2 };
        let mut dict = TagDictionary::new("v1");
        dict.insert("alpha", t_a);
        dict.insert("beta", t_b);

        let mut idx = SemanticTagIndex::new("s1");
        let a1 = SourceAnchor {
            doc_id: 1, scope_id: "s1".into(), memory_id: Some("m1".into()),
            source_sha256: "aa".repeat(32), source_generation: None, byte_start: 0, byte_end: 10,
        };
        idx.index_document(
            a1.clone(),
            vec![RawCandidate { surface_label: "alpha".into(), origin: CandidateOrigin::ConfirmedObservation, span_kind: SpanKind::Content, provenance: prov(0, 5, &"aa".repeat(32), "r1", "exact") }],
            &dict,
        ).unwrap();
        assert_eq!(idx.query_and(&[t_a]).len(), 1);

        // Re-index same doc_id with only "beta" -> stale "alpha" posting must disappear!
        idx.index_document(
            a1,
            vec![RawCandidate { surface_label: "beta".into(), origin: CandidateOrigin::ConfirmedObservation, span_kind: SpanKind::Content, provenance: prov(0, 4, &"aa".repeat(32), "r2", "exact") }],
            &dict,
        ).unwrap();
        assert!(idx.query_and(&[t_a]).is_empty());
        assert_eq!(idx.query_and(&[t_b]).len(), 1);

        // Failed update (wrong scope) must leave old "beta" posting intact!
        let bad = SourceAnchor {
            doc_id: 1, scope_id: "other".into(), memory_id: Some("m1".into()),
            source_sha256: "aa".repeat(32), source_generation: None, byte_start: 0, byte_end: 10,
        };
        assert!(idx.index_document(bad, vec![], &dict).is_err());
        assert_eq!(idx.query_and(&[t_b]).len(), 1);
    }

    #[test]
    fn p0_03_full_provenance_order_independence() {
        let mut dict = TagDictionary::new("v1");
        let t = TagPair { group_id: 1, tag_id: 10 };
        dict.insert("rust", t);

        let c1 = RawCandidate {
            surface_label: "Rust".into(),
            origin: CandidateOrigin::ConfirmedObservation,
            span_kind: SpanKind::Content,
            provenance: prov(0, 4, &"11".repeat(32), "r1", "exact"),
        };
        let c2 = RawCandidate {
            surface_label: "rust".into(),
            origin: CandidateOrigin::ConfirmedObservation,
            span_kind: SpanKind::Content,
            provenance: prov(0, 4, &"22".repeat(32), "r2", "dict_norm"),
        };
        let o1 = consolidate_candidates(vec![c1.clone(), c2.clone()], Some(&dict));
        let o2 = consolidate_candidates(vec![c2, c1], Some(&dict));
        assert_eq!(o1, o2);
        assert_eq!(o1[0].provenances.len(), 2);
    }

    #[test]
    fn p1_p2_observation_pipeline_skips_base64_and_maps_multibyte_spans() {
        let mut dict = TagDictionary::new("v1");
        dict.insert("日本語", TagPair { group_id: 2, tag_id: 1 });
        dict.insert("意味論", TagPair { group_id: 2, tag_id: 2 });

        let md = "# 見出し\n\nこれは日本語の意味論テストです。\n\n```md\n日本語\n```\n";
        let segs = vec![SpanSegment {
            pointerized_start: 0,
            pointerized_end: md.len(),
            original_start: 100,
            original_end: 100 + md.len(),
        }];
        let res = observe_markdown_document(
            md,
            &"cc".repeat(32),
            Some("gen:1"),
            &segs,
            &dict,
            "p1",
            &[],
        );
        let consolidated = consolidate_candidates(res.raw_candidates, Some(&dict));
        assert_eq!(consolidated.len(), 2);
        assert!(consolidated.iter().all(|c| c.provenances[0].original_span.is_some()));
        assert_eq!(res.skipped_code_ranges, 1);
    }

    #[test]
    fn p3_warm_snapshot_roundtrip_corruption_and_rebuild() {
        let dir = std::env::temp_dir().join(format!("mla_sem003_warm_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let t = TagPair { group_id: 1, tag_id: 7 };
        let mut dict = TagDictionary::new("v1");
        dict.insert("cosm", t);

        let mut idx = SemanticTagIndex::new("ws");
        let a1 = SourceAnchor {
            doc_id: 1, scope_id: "ws".into(), memory_id: Some("m1".into()),
            source_sha256: "aa".repeat(32), source_generation: None, byte_start: 0, byte_end: 20,
        };
        let obs = vec![RawCandidate {
            surface_label: "cosm".into(),
            origin: CandidateOrigin::ConfirmedObservation,
            span_kind: SpanKind::Content,
            provenance: prov(0, 4, &"aa".repeat(32), "r1", "exact"),
        }];
        idx.index_document(a1.clone(), obs.clone(), &dict).unwrap();

        let snap = idx.save_warm_snapshot(&dir).unwrap();
        let loaded = SemanticTagIndex::load_warm_snapshot(&dir, "ws").unwrap();
        assert_eq!(loaded.query_and(&[t]).len(), 1);

        // Corrupt snapshot must fail closed!
        let mut raw = fs::read(&snap).unwrap();
        raw.push(b'x');
        fs::write(&snap, raw).unwrap();
        assert!(SemanticTagIndex::load_warm_snapshot(&dir, "ws").is_err());

        // Rebuild must never resurrect tombstoned SHA!
        let mut tomb_shas = BTreeSet::new();
        tomb_shas.insert("aa".repeat(32));
        let rebuilt = SemanticTagIndex::rebuild_from_entries("ws", vec![(a1, obs)], &dict, BTreeSet::new(), tomb_shas);
        assert!(rebuilt.query_and(&[t]).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
