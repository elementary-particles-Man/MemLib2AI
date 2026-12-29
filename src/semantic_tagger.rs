//! Deterministic, authority-free semantic tagger & set-index prototype (MLA-SEMANTIC-INDEX-001).
//!
//! Aligned with `COSM-TAGG` (`80741bc49eb49bf65745fe1837913ff057bd712c`):
//! - `TagPair` (fixed `group_id: u32, tag_id: u32`, never issued/reused by the tagger)
//! - `CandidateOrigin` (`ConfirmedObservation`, `StatisticalCandidate`, `UnresolvedCandidate`)
//! - `SpanKind` (`Content`, `Role`) — structural role spans never leak into semantic tags
//! - `consolidate_candidates` demotes unmatched `ConfirmedObservation` to `UnresolvedCandidate`
//!   BEFORE grouping so output is strictly permutation-invariant.
//! - Basic index structure: `concept -> TagPair -> Set<u64> -> SourceAnchor`
//! - Pure derived artifact: discardable & rebuildable, zero LLM dependency, no Base64 input.

use std::collections::{BTreeMap, BTreeSet};

/// Fixed 8-byte canonical tag identifier projection (never allocated by the tagger).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TagPair {
    pub group_id: u32,
    pub tag_id: u32,
}

/// Strictly separates deterministic observations from statistical/unresolved candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CandidateOrigin {
    ConfirmedObservation,
    StatisticalCandidate,
    UnresolvedCandidate,
}

/// Prevents structural role labels (e.g. `"heading"`) from leaking into semantic tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Content,
    Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ByteSpan {
    pub start: usize,
    pub end: usize,
}

/// Provenance linking a tag candidate back to both pointerized MD and original byte spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagProvenance {
    pub parser_id: String,
    pub parser_revision: String,
    pub source_sha256: String,
    pub pointerized_span: ByteSpan,
    pub original_span: Option<ByteSpan>,
    pub rule: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawCandidate {
    pub surface_label: String,
    pub origin: CandidateOrigin,
    pub span_kind: SpanKind,
    pub provenance: TagProvenance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsolidatedCandidate {
    pub normalized_label: String,
    pub origin: CandidateOrigin,
    pub resolved_tag: Option<TagPair>,
    pub dict_version: Option<String>,
    pub provenances: Vec<TagProvenance>,
}

/// Anchor mapping a compact `u64` posting ID back to the authoritative source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceAnchor {
    pub doc_id: u64,
    pub scope_id: String,
    pub memory_id: Option<String>,
    pub source_sha256: String,
    pub byte_start: u64,
    pub byte_end: u64,
}

/// Read-only dictionary projection supplied externally (no ID issuance here).
#[derive(Clone, Debug)]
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
}

pub fn normalize_label(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// Order-independent consolidation matching `COSM-TAGG::tag_quality::consolidate_candidates`.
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
        // Demote unmatched ConfirmedObservation BEFORE grouping for permutation invariance.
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
        provenances.sort_by(|a, b| {
            (
                a.pointerized_span.start,
                a.pointerized_span.end,
                a.parser_id.as_str(),
                a.rule.as_str(),
            )
                .cmp(&(
                    b.pointerized_span.start,
                    b.pointerized_span.end,
                    b.parser_id.as_str(),
                    b.rule.as_str(),
                ))
        });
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

/// Deterministic posting set (`concept -> TagPair -> Set<u64> -> SourceAnchor`).
#[derive(Clone, Debug, Default)]
pub struct SemanticTagIndex {
    scope_id: String,
    anchors: BTreeMap<u64, SourceAnchor>,
    tombstoned: BTreeSet<u64>,
    postings: BTreeMap<TagPair, BTreeSet<u64>>,
    raw_observations: BTreeMap<u64, Vec<RawCandidate>>,
}

impl SemanticTagIndex {
    pub fn new(scope_id: impl Into<String>) -> Self {
        Self {
            scope_id: scope_id.into(),
            anchors: BTreeMap::new(),
            tombstoned: BTreeSet::new(),
            postings: BTreeMap::new(),
            raw_observations: BTreeMap::new(),
        }
    }

    /// Indexes deterministic observations for one document. Refuses tombstoned doc_ids
    /// and documents from another scope. Never accepts Base64 data URIs.
    pub fn index_document(
        &mut self,
        anchor: SourceAnchor,
        observations: Vec<RawCandidate>,
        vocab: &TagDictionary,
    ) -> Result<Vec<ConsolidatedCandidate>, &'static str> {
        if anchor.scope_id != self.scope_id {
            return Err("scope mismatch");
        }
        if self.tombstoned.contains(&anchor.doc_id) {
            return Err("document is tombstoned");
        }
        let doc_id = anchor.doc_id;
        let consolidated = consolidate_candidates(observations.clone(), Some(vocab));
        for c in &consolidated {
            if let Some(tag) = c.resolved_tag {
                self.postings.entry(tag).or_default().insert(doc_id);
            }
        }
        self.anchors.insert(doc_id, anchor);
        self.raw_observations.insert(doc_id, observations);
        Ok(consolidated)
    }

    /// Excludes a document immediately (logical forget / tombstone).
    pub fn tombstone(&mut self, doc_id: u64) {
        self.tombstoned.insert(doc_id);
        self.anchors.remove(&doc_id);
        self.raw_observations.remove(&doc_id);
        for set in self.postings.values_mut() {
            set.remove(&doc_id);
        }
    }

    /// Reclassifies all retained observations when the dictionary version changes.
    pub fn reclassify(&mut self, vocab: &TagDictionary) {
        self.postings.clear();
        for (&doc_id, obs) in &self.raw_observations {
            if self.tombstoned.contains(&doc_id) {
                continue;
            }
            for c in consolidate_candidates(obs.clone(), Some(vocab)) {
                if let Some(tag) = c.resolved_tag {
                    self.postings.entry(tag).or_default().insert(doc_id);
                }
            }
        }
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
        result
            .into_iter()
            .filter(|id| !self.tombstoned.contains(id))
            .filter_map(|id| self.anchors.get(&id))
            .collect()
    }

    pub fn query_or(&self, tags: &[TagPair]) -> Vec<&SourceAnchor> {
        let mut result = BTreeSet::new();
        for t in tags {
            if let Some(set) = self.postings.get(t) {
                result.extend(set.iter().copied());
            }
        }
        result
            .into_iter()
            .filter(|id| !self.tombstoned.contains(id))
            .filter_map(|id| self.anchors.get(&id))
            .collect()
    }

    pub fn query_diff(&self, include: TagPair, exclude: TagPair) -> Vec<&SourceAnchor> {
        let Some(inc) = self.postings.get(&include) else {
            return Vec::new();
        };
        let empty = BTreeSet::new();
        let exc = self.postings.get(&exclude).unwrap_or(&empty);
        inc.difference(exc)
            .copied()
            .filter(|id| !self.tombstoned.contains(id))
            .filter_map(|id| self.anchors.get(&id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prov(start: usize, end: usize) -> TagProvenance {
        TagProvenance {
            parser_id: "md-obs".to_string(),
            parser_revision: "1".to_string(),
            source_sha256: "aa".repeat(32),
            pointerized_span: ByteSpan { start, end },
            original_span: Some(ByteSpan { start, end }),
            rule: "exact".to_string(),
        }
    }

    #[test]
    fn order_independent_consolidation_and_role_exclusion() {
        let mut dict = TagDictionary::new("v1");
        let rust_tag = TagPair { group_id: 1, tag_id: 10 };
        dict.insert("Rust", rust_tag);

        let a = RawCandidate {
            surface_label: "heading".to_string(),
            origin: CandidateOrigin::ConfirmedObservation,
            span_kind: SpanKind::Role,
            provenance: prov(0, 7),
        };
        let b = RawCandidate {
            surface_label: "UnknownTerm".to_string(),
            origin: CandidateOrigin::ConfirmedObservation,
            span_kind: SpanKind::Content,
            provenance: prov(8, 19),
        };
        let c = RawCandidate {
            surface_label: "unknownterm".to_string(),
            origin: CandidateOrigin::UnresolvedCandidate,
            span_kind: SpanKind::Content,
            provenance: prov(20, 31),
        };
        let d = RawCandidate {
            surface_label: "rust".to_string(),
            origin: CandidateOrigin::ConfirmedObservation,
            span_kind: SpanKind::Content,
            provenance: prov(32, 36),
        };

        let out1 = consolidate_candidates(vec![a.clone(), b.clone(), c.clone(), d.clone()], Some(&dict));
        let out2 = consolidate_candidates(vec![d, c, b, a], Some(&dict));
        assert_eq!(out1, out2);
        // Role span excluded; unknown term demoted and merged cleanly.
        assert_eq!(out1.len(), 2);
        assert_eq!(out1[0].normalized_label, "rust");
        assert_eq!(out1[0].origin, CandidateOrigin::ConfirmedObservation);
        assert_eq!(out1[0].resolved_tag, Some(rust_tag));
        assert_eq!(out1[1].normalized_label, "unknownterm");
        assert_eq!(out1[1].origin, CandidateOrigin::UnresolvedCandidate);
        assert_eq!(out1[1].resolved_tag, None);
        assert_eq!(out1[1].provenances.len(), 2);
    }

    #[test]
    fn set_queries_reclassify_and_tombstone() {
        let tag_rust = TagPair { group_id: 1, tag_id: 1 };
        let tag_media = TagPair { group_id: 1, tag_id: 2 };
        let tag_pdf = TagPair { group_id: 1, tag_id: 3 };

        let mut dict1 = TagDictionary::new("v1");
        dict1.insert("rust", tag_rust);
        dict1.insert("media", tag_media);

        let mut idx = SemanticTagIndex::new("default");
        idx.index_document(
            SourceAnchor {
                doc_id: 1,
                scope_id: "default".to_string(),
                memory_id: Some("m1".to_string()),
                source_sha256: "11".repeat(32),
                byte_start: 0,
                byte_end: 100,
            },
            vec![
                RawCandidate { surface_label: "rust".into(), origin: CandidateOrigin::ConfirmedObservation, span_kind: SpanKind::Content, provenance: prov(0, 4) },
                RawCandidate { surface_label: "media".into(), origin: CandidateOrigin::ConfirmedObservation, span_kind: SpanKind::Content, provenance: prov(5, 10) },
                RawCandidate { surface_label: "pdf".into(), origin: CandidateOrigin::ConfirmedObservation, span_kind: SpanKind::Content, provenance: prov(11, 14) },
            ],
            &dict1,
        ).unwrap();
        idx.index_document(
            SourceAnchor {
                doc_id: 2,
                scope_id: "default".to_string(),
                memory_id: Some("m2".to_string()),
                source_sha256: "22".repeat(32),
                byte_start: 0,
                byte_end: 50,
            },
            vec![
                RawCandidate { surface_label: "rust".into(), origin: CandidateOrigin::ConfirmedObservation, span_kind: SpanKind::Content, provenance: prov(0, 4) },
            ],
            &dict1,
        ).unwrap();

        assert_eq!(idx.query_and(&[tag_rust, tag_media]).len(), 1);
        assert_eq!(idx.query_diff(tag_rust, tag_media).len(), 1);
        assert_eq!(idx.query_or(&[tag_rust, tag_media]).len(), 2);

        // Dictionary update promotes previously unresolved "pdf" without touching originals.
        let mut dict2 = dict1.clone();
        dict2.version = "v2".to_string();
        dict2.insert("pdf", tag_pdf);
        idx.reclassify(&dict2);
        assert_eq!(idx.query_and(&[tag_pdf]).len(), 1);

        // Tombstone removes doc 1 immediately and refuses re-index.
        idx.tombstone(1);
        assert!(idx.query_and(&[tag_pdf]).is_empty());
        assert!(idx.index_document(
            SourceAnchor {
                doc_id: 1,
                scope_id: "default".to_string(),
                memory_id: Some("m1".to_string()),
                source_sha256: "11".repeat(32),
                byte_start: 0,
                byte_end: 100,
            },
            vec![],
            &dict2,
        ).is_err());
    }
}
