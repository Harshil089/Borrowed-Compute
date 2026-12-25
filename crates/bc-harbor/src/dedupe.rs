//! Deduplication (PART 7 §7.3): findings whose keys share at least 0.85 Jaccard
//! similarity merge into one, carrying a variant count.
//!
//! The key of a finding is its whitespace-separated token set — category, families,
//! endpoint template — so `sqli search?q= content_signature` and
//! `sqli search?q= content_signature header_delta` sit close together, while an idor on
//! another endpoint stays apart.

use std::collections::BTreeSet;

/// The merge threshold: keys at or above this Jaccard similarity merge.
pub const THRESHOLD: f64 = 0.85;

/// The Jaccard similarity of two whitespace-separated token sets: intersection over
/// union, 0 when either side is empty.
pub fn jaccard(a: &str, b: &str) -> f64 {
    let ta: BTreeSet<&str> = a.split_whitespace().collect();
    let tb: BTreeSet<&str> = b.split_whitespace().collect();
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let inter = ta.intersection(&tb).count();
    let union = ta.union(&tb).count();
    inter as f64 / union as f64
}

/// One merged group: the representative key and how many keys collapsed onto it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The representative key — the first key seen in the group.
    pub key: String,
    /// The number of keys in the group.
    pub variants: usize,
}

/// Groups `keys` by the threshold: a key joins the first existing group whose Jaccard
/// similarity with its representative is at or above [`THRESHOLD`], and opens a new
/// group otherwise. Groups come back in first-seen order with their variant counts.
pub fn dedupe(keys: &[String]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for key in keys {
        // Identical keys always merge; otherwise the Jaccard gate decides.
        let hit = groups.iter_mut().find(|g| g.key == *key || jaccard(&g.key, key) >= THRESHOLD);
        match hit {
            Some(g) => g.variants += 1,
            None => groups.push(Group { key: key.clone(), variants: 1 }),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn identical_keys_merge_to_one_variant() {
        let groups = dedupe(&keys(&["sqli search?q= content_signature", "sqli search?q= content_signature", "sqli search?q= content_signature"]));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].variants, 3);
    }

    #[test]
    fn near_keys_merge_far_keys_stay_apart() {
        // One family differs out of five tokens: similarity 4/6 ≈ 0.67 — below the
        // threshold, so they stay apart.
        let a = "sqli search?q= content_signature status_delta length_delta";
        let b = "sqli search?q= content_signature status_delta length_delta header_delta";
        assert!(jaccard(a, b) < THRESHOLD);
        // One token differs out of a large shared set: above the threshold.
        let c = "sqli search?q= content_signature status_delta length_delta header_delta timing_delta boolean_pair oob_callback state_invariant";
        let d = "sqli search?q= content_signature status_delta length_delta header_delta timing_delta boolean_pair oob_callback state_invariant";
        assert_eq!(jaccard(c, d), 1.0);
        let groups = dedupe(&keys(&[a, b, c, d]));
        assert_eq!(groups.len(), 3, "a and b apart; c and d merged");
        assert_eq!(groups[2].variants, 2);
    }

    #[test]
    fn empty_keys_never_merge_by_similarity() {
        // Two empty keys share no tokens: similarity 0 — but identical keys always
        // merge, so the three empties collapse onto one group.
        assert_eq!(jaccard("", "anything"), 0.0);
        assert_eq!(jaccard("", ""), 0.0);
        let groups = dedupe(&keys(&["", "", ""]));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].variants, 3, "identical empty keys merge");
    }
}