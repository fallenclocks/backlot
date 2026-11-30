//! Dotted hierarchical GameplayTag engine (`Status.*`, `Anchor.*`, `Event.*`, `Region.*`,
//! `BodyZone.*`) with deterministic prefix matching (`has_tag("Anchor.Seat")` matches
//! `Anchor.Seat.Barstool`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Maximum UTF-8 byte length for a canonical dotted tag.
pub const MAX_GAMEPLAY_TAG_BYTES: usize = 128;

/// Maximum segment depth (e.g. `A.B.C.D.E.F.G.H`).
pub const MAX_GAMEPLAY_TAG_DEPTH: usize = 8;

/// Normalized dotted hierarchical tag (ASCII lowercase segments separated by `.`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameplayTag(String);

impl GameplayTag {
    /// Parse and normalize a dotted tag string (`"Anchor.Seat.Barstool"` -> `"anchor.seat.barstool"`).
    /// Also accepts `:` separators as legacy aliases (`"status:tired"` -> `"status.tired"`).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_GAMEPLAY_TAG_BYTES {
            return None;
        }
        let mut normalized = String::with_capacity(trimmed.len());
        let mut depth = 0usize;
        for segment in trimmed.split(['.', ':']) {
            let seg = segment.trim();
            if seg.is_empty() {
                return None;
            }
            if !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return None;
            }
            depth += 1;
            if depth > MAX_GAMEPLAY_TAG_DEPTH {
                return None;
            }
            if !normalized.is_empty() {
                normalized.push('.');
            }
            normalized.push_str(&seg.to_ascii_lowercase());
        }
        if normalized.is_empty() {
            None
        } else {
            Some(Self(normalized))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Iterate normalized dot-delimited segments.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('.')
    }

    /// Returns the immediate parent tag (`"anchor.seat.barstool"` -> `Some("anchor.seat")`).
    pub fn parent(&self) -> Option<Self> {
        let (prefix, _) = self.0.rsplit_once('.')?;
        Some(Self(prefix.to_string()))
    }

    /// Returns all ancestor tags from root down to `self` inclusive.
    pub fn hierarchy(&self) -> Vec<Self> {
        let mut out = Vec::new();
        let mut cur = String::with_capacity(self.0.len());
        for seg in self.segments() {
            if !cur.is_empty() {
                cur.push('.');
            }
            cur.push_str(seg);
            out.push(Self(cur.clone()));
        }
        out
    }

    /// Returns `true` if `self` equals `prefix` or is a strict descendant (`self == "a.b.c"`,
    /// `prefix == "a.b"`).
    pub fn matches_prefix(&self, prefix: &Self) -> bool {
        if self.0 == prefix.0 {
            return true;
        }
        self.0
            .strip_prefix(&prefix.0)
            .is_some_and(|rest| rest.starts_with('.'))
    }

    /// Convenience helper accepting raw strings (normalizing both sides).
    pub fn str_matches_prefix(tag: &str, prefix: &str) -> bool {
        match (Self::parse(tag), Self::parse(prefix)) {
            (Some(t), Some(p)) => t.matches_prefix(&p),
            _ => false,
        }
    }
}

impl std::fmt::Display for GameplayTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TrieNode {
    exact_count: u32,
    subtree_count: u32,
    children: BTreeMap<String, TrieNode>,
}

/// Prefix-matching dotted GameplayTag trie with O(depth) insert, remove, exact match,
/// and prefix query (`has_prefix("Anchor.Seat")` returns `true` if `"Anchor.Seat.Barstool"`
/// is present).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameplayTagTrie {
    root: TrieNode,
}

impl GameplayTagTrie {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.root.subtree_count == 0
    }

    pub fn len(&self) -> usize {
        self.root.subtree_count as usize
    }

    /// Insert a tag. Returns `true` if the tag was newly added (deduplicated set semantics).
    pub fn insert(&mut self, tag: &GameplayTag) -> bool {
        if self.contains_exact(tag) {
            return false;
        }
        let mut node = &mut self.root;
        node.subtree_count = node.subtree_count.saturating_add(1);
        for seg in tag.segments() {
            node = node.children.entry(seg.to_string()).or_default();
            node.subtree_count = node.subtree_count.saturating_add(1);
        }
        node.exact_count = node.exact_count.saturating_add(1);
        true
    }

    /// Parse and insert a raw tag string. Returns `true` if valid and newly added.
    pub fn insert_str(&mut self, raw: &str) -> bool {
        let Some(tag) = GameplayTag::parse(raw) else {
            return false;
        };
        self.insert(&tag)
    }

    /// Remove an exact tag. Returns `true` if the tag was present.
    pub fn remove(&mut self, tag: &GameplayTag) -> bool {
        if !self.contains_exact(tag) {
            return false;
        }
        let segments: Vec<&str> = tag.segments().collect();
        fn remove_rec(node: &mut TrieNode, segs: &[&str]) {
            node.subtree_count = node.subtree_count.saturating_sub(1);
            if let Some((&head, tail)) = segs.split_first() {
                if let Some(child) = node.children.get_mut(head) {
                    remove_rec(child, tail);
                    if child.subtree_count == 0 {
                        node.children.remove(head);
                    }
                }
            } else {
                node.exact_count = node.exact_count.saturating_sub(1);
            }
        }
        remove_rec(&mut self.root, &segments);
        true
    }

    pub fn remove_str(&mut self, raw: &str) -> bool {
        let Some(tag) = GameplayTag::parse(raw) else {
            return false;
        };
        self.remove(&tag)
    }

    /// Returns `true` iff the exact tag is present.
    pub fn contains_exact(&self, tag: &GameplayTag) -> bool {
        let mut node = &self.root;
        for seg in tag.segments() {
            let Some(child) = node.children.get(seg) else {
                return false;
            };
            node = child;
        }
        node.exact_count > 0
    }

    /// Returns `true` if any inserted tag equals `prefix` or starts with `prefix.`.
    pub fn matches_prefix(&self, prefix: &GameplayTag) -> bool {
        let mut node = &self.root;
        for seg in prefix.segments() {
            let Some(child) = node.children.get(seg) else {
                return false;
            };
            node = child;
        }
        node.subtree_count > 0
    }

    /// Convenience prefix match accepting a raw string.
    pub fn matches_prefix_str(&self, raw_prefix: &str) -> bool {
        let Some(prefix) = GameplayTag::parse(raw_prefix) else {
            return false;
        };
        self.matches_prefix(&prefix)
    }

    /// Collect all tags in sorted canonical order.
    pub fn all_tags(&self) -> Vec<GameplayTag> {
        let mut out = Vec::with_capacity(self.len());
        fn walk(node: &TrieNode, cur: &mut String, out: &mut Vec<GameplayTag>) {
            if node.exact_count > 0 && !cur.is_empty() {
                out.push(GameplayTag(cur.clone()));
            }
            for (seg, child) in &node.children {
                let prev_len = cur.len();
                if !cur.is_empty() {
                    cur.push('.');
                }
                cur.push_str(seg);
                walk(child, cur, out);
                cur.truncate(prev_len);
            }
        }
        let mut buf = String::new();
        walk(&self.root, &mut buf, &mut out);
        out
    }

    /// Collect all tags matching `prefix` in sorted canonical order.
    pub fn tags_under(&self, prefix: &GameplayTag) -> Vec<GameplayTag> {
        let mut node = &self.root;
        for seg in prefix.segments() {
            let Some(child) = node.children.get(seg) else {
                return Vec::new();
            };
            node = child;
        }
        let mut out = Vec::new();
        fn walk(node: &TrieNode, cur: &mut String, out: &mut Vec<GameplayTag>) {
            if node.exact_count > 0 {
                out.push(GameplayTag(cur.clone()));
            }
            for (seg, child) in &node.children {
                let prev_len = cur.len();
                cur.push('.');
                cur.push_str(seg);
                walk(child, cur, out);
                cur.truncate(prev_len);
            }
        }
        let mut buf = prefix.as_str().to_string();
        walk(node, &mut buf, &mut out);
        out
    }
}

/// Serializable set of canonical dotted GameplayTags supporting optional per-tag expiry
/// timestamps and fast prefix matching.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GameplayTagSet {
    #[serde(default)]
    tags: BTreeMap<GameplayTag, Option<f64>>,
    #[serde(skip)]
    trie: GameplayTagTrie,
}

impl GameplayTagSet {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_trie(&mut self) {
        if self.trie.len() != self.tags.len() {
            let mut trie = GameplayTagTrie::new();
            for tag in self.tags.keys() {
                trie.insert(tag);
            }
            self.trie = trie;
        }
    }

    pub fn insert(&mut self, raw: &str, expires_at_sec: Option<f64>) -> Option<GameplayTag> {
        let tag = GameplayTag::parse(raw)?;
        self.ensure_trie();
        self.tags.insert(tag.clone(), expires_at_sec);
        self.trie.insert(&tag);
        Some(tag)
    }

    pub fn remove(&mut self, raw: &str) -> bool {
        let Some(tag) = GameplayTag::parse(raw) else {
            return false;
        };
        self.ensure_trie();
        let removed = self.tags.remove(&tag).is_some();
        if removed {
            self.trie.remove(&tag);
        }
        removed
    }

    pub fn has_prefix(&self, raw_prefix: &str) -> bool {
        let Some(prefix) = GameplayTag::parse(raw_prefix) else {
            return false;
        };
        if self.trie.len() == self.tags.len() {
            self.trie.matches_prefix(&prefix)
        } else {
            self.tags.keys().any(|t| t.matches_prefix(&prefix))
        }
    }

    pub fn reap_expired(&mut self, now_sec: f64) -> Vec<GameplayTag> {
        let mut expired = Vec::new();
        self.tags.retain(|tag, exp| match exp {
            Some(ts) if *ts <= now_sec => {
                expired.push(tag.clone());
                false
            }
            _ => true,
        });
        if !expired.is_empty() {
            self.ensure_trie();
            for tag in &expired {
                self.trie.remove(tag);
            }
        }
        expired
    }

    pub fn iter(&self) -> impl Iterator<Item = (&GameplayTag, Option<f64>)> {
        self.tags.iter().map(|(k, &v)| (k, v))
    }

    pub fn len(&self) -> usize {
        self.tags.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    pub fn as_sorted_strings(&self) -> BTreeSet<String> {
        self.tags.keys().map(|t| t.as_str().to_string()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_normalizes_case_and_colon_aliases_and_rejects_malformed() {
        let t = GameplayTag::parse("Anchor.Seat.Barstool").unwrap();
        assert_eq!(t.as_str(), "anchor.seat.barstool");
        assert_eq!(t.parent().unwrap().as_str(), "anchor.seat");
        assert_eq!(
            t.hierarchy()
                .iter()
                .map(|x| x.as_str())
                .collect::<Vec<_>>(),
            vec!["anchor", "anchor.seat", "anchor.seat.barstool"]
        );

        let legacy = GameplayTag::parse("Status:Restrained:HandsBound").unwrap();
        assert_eq!(legacy.as_str(), "status.restrained.handsbound");

        assert!(GameplayTag::parse("").is_none());
        assert!(GameplayTag::parse(".leading").is_none());
        assert!(GameplayTag::parse("trailing.").is_none());
        assert!(GameplayTag::parse("double..dot").is_none());
        assert!(GameplayTag::parse("bad space.tag").is_none());
        assert!(GameplayTag::parse("a.b.c.d.e.f.g.h.i").is_none());
    }

    #[test]
    fn trie_prefix_matching_and_pruning_behave_accurately() {
        let mut trie = GameplayTagTrie::new();
        assert!(trie.insert_str("Anchor.Seat.Barstool"));
        assert!(!trie.insert_str("anchor.seat.barstool")); // deduplicated
        assert!(trie.insert_str("Anchor.Seat.Bench"));
        assert!(trie.insert_str("Region.Leonida.ViceBeach.Club01"));
        assert_eq!(trie.len(), 3);

        assert!(trie.matches_prefix_str("Anchor"));
        assert!(trie.matches_prefix_str("Anchor.Seat"));
        assert!(trie.matches_prefix_str("Anchor.Seat.Barstool"));
        assert!(!trie.matches_prefix_str("Anchor.Bed"));
        assert!(!trie.matches_prefix_str("Anchor.Sea")); // partial segment must NOT match

        let seat_tags = trie.tags_under(&GameplayTag::parse("Anchor.Seat").unwrap());
        assert_eq!(
            seat_tags.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            vec!["anchor.seat.barstool", "anchor.seat.bench"]
        );

        assert!(trie.remove_str("Anchor.Seat.Barstool"));
        assert!(trie.matches_prefix_str("Anchor.Seat"));
        assert!(trie.remove_str("Anchor.Seat.Bench"));
        assert!(!trie.matches_prefix_str("Anchor.Seat"));
        assert!(!trie.matches_prefix_str("Anchor"));
        assert_eq!(trie.len(), 1);
    }

    #[test]
    fn tag_set_supports_ttl_reaping_and_serde_roundtrip() {
        let mut set = GameplayTagSet::new();
        set.insert("Status.Restrained.HandsBound", Some(10.0));
        set.insert("Status.Fatigued", None);
        assert!(set.has_prefix("Status.Restrained"));

        let json = serde_json::to_string(&set).unwrap();
        let mut restored: GameplayTagSet = serde_json::from_str(&json).unwrap();
        assert!(restored.has_prefix("Status.Restrained"));
        assert!(restored.has_prefix("Status"));

        let expired = restored.reap_expired(12.0);
        assert_eq!(expired.len(), 1);
        assert!(!restored.has_prefix("Status.Restrained"));
        assert!(restored.has_prefix("Status.Fatigued"));
    }
}
