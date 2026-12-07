//! Picking the next token from the model's scores.
//!
//! Temperature 0 takes the highest score (greedy), which is deterministic: the same
//! prompt gives the same text on any split of the model, and speculative decoding can
//! check a draft exactly. Otherwise p(i) = softmax(score/T), cut to the smallest set of
//! tokens whose probability reaches `top_p` (nucleus sampling), and drawn with a seeded
//! generator so a request can be replayed.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sampling {
    pub temperature: f32,
    pub top_p: f32,
    pub seed: u64,
    /// Only token ids in `[start, end)` may be picked: a forced choice, such as one digit
    /// of a numbered list, that any model answers validly. A device from before this field
    /// leaves it out and picks freely, which the caller must still read safely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<[u32; 2]>,
}

impl Default for Sampling {
    fn default() -> Self {
        Sampling { temperature: 0.0, top_p: 1.0, seed: 0, allow: None }
    }
}

pub fn argmax(scores: &[f32]) -> u32 {
    let mut best = 0;
    for (i, s) in scores.iter().enumerate() {
        if *s > scores[best] {
            best = i;
        }
    }
    best as u32
}

/// `step` varies the draw between positions of one request.
pub fn sample(scores: &[f32], s: &Sampling, step: u64) -> u32 {
    if let Some([start, end]) = s.allow {
        let (start, end) = (start as usize, (end as usize).min(scores.len()));
        if start < end {
            return start as u32 + sample(&scores[start..end], &Sampling { allow: None, ..*s }, step);
        }
    }
    if s.temperature <= 0.0 {
        return argmax(scores);
    }
    let max = scores.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let mut p: Vec<(u32, f32)> = scores.iter().enumerate().map(|(i, v)| (i as u32, ((v - max) / s.temperature).exp())).collect();
    let total: f32 = p.iter().map(|x| x.1).sum();
    let keep = nucleus(&mut p, total, s.top_p);
    p.truncate(keep.max(1));
    let kept: f32 = p.iter().map(|x| x.1).sum();
    let mut r = uniform(s.seed ^ step.wrapping_mul(0x9e3779b97f4a7c15)) * kept;
    for (id, w) in &p {
        r -= w;
        if r <= 0.0 {
            return *id;
        }
    }
    p[0].0
}

/// Orders the likeliest of `p` first, as a full sort by weight (ties by id) would, far
/// enough to hold the smallest set whose share of `total` reaches `top_p`, and returns its
/// size. Sorting a whole vocabulary of 150,000 took 3 ms a token; the nucleus is usually a
/// few dozen tokens, so the largest `k` are picked out first and `k` grows only if needed.
fn nucleus(p: &mut [(u32, f32)], total: f32, top_p: f32) -> usize {
    let order = |a: &(u32, f32), b: &(u32, f32)| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0));
    let mut k = 64;
    loop {
        let whole = k >= p.len();
        if whole {
            p.sort_unstable_by(order);
        } else {
            p.select_nth_unstable_by(k - 1, order);
            p[..k].sort_unstable_by(order);
        }
        let mut mass = 0.0;
        for (i, (_, w)) in p.iter().take(k).enumerate() {
            mass += w / total;
            if mass >= top_p {
                return i + 1;
            }
        }
        if whole {
            return p.len();
        }
        k *= 8;
    }
}

/// A uniform number in [0, 1) from a seed (splitmix64).
fn uniform(seed: u64) -> f32 {
    let mut z = seed.wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greedy_and_nucleus() {
        let scores = [0.1, 3.0, 2.9, -5.0];
        assert_eq!(sample(&scores, &Sampling::default(), 0), 1);
        // A tight nucleus keeps only the top token.
        let s = Sampling { temperature: 1.0, top_p: 0.01, seed: 7, allow: None };
        assert!((0..20).all(|i| sample(&scores, &s, i) == 1));
        // A wide one draws both close candidates, never the far ones.
        let s = Sampling { temperature: 1.0, top_p: 0.95, seed: 7, allow: None };
        let picks: Vec<u32> = (0..200).map(|i| sample(&scores, &s, i)).collect();
        assert!(picks.contains(&1) && picks.contains(&2) && !picks.contains(&3));
        assert_eq!(picks, (0..200).map(|i| sample(&scores, &s, i)).collect::<Vec<_>>(), "seeded");
        // A forced choice picks the best token inside its range, whatever is outside.
        let forced = Sampling { allow: Some([2, 4]), ..Sampling::default() };
        assert_eq!(sample(&scores, &forced, 0), 2);
        assert_eq!(sample(&scores, &Sampling { allow: Some([3, 99]), ..forced }, 0), 3);
    }

    #[test]
    fn the_nucleus_is_what_a_full_sort_keeps() {
        // A vocabulary's worth of scores, with ties, against the full stable sort.
        let w: Vec<f32> = (0..150_000).map(|i| if i % 1000 == 0 { 0.5 } else { (uniform(i) * 12.0).exp() * if i % 7 == 0 { 40.0 } else { 1.0 } }).collect();
        let total: f32 = w.iter().sum();
        for top_p in [0.0, 0.1, 0.8, 0.95, 0.999, 1.0, 2.0] {
            let mut full: Vec<(u32, f32)> = w.iter().enumerate().map(|(i, &v)| (i as u32, v)).collect();
            full.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut keep = 0;
            let mut mass = 0.0;
            for (_, x) in &full {
                keep += 1;
                mass += x / total;
                if mass >= top_p {
                    break;
                }
            }
            let mut p: Vec<(u32, f32)> = w.iter().enumerate().map(|(i, &v)| (i as u32, v)).collect();
            let n = nucleus(&mut p, total, top_p);
            assert_eq!(n, keep, "top_p {top_p}");
            assert_eq!(p[..n], full[..n], "top_p {top_p}");
        }
    }
}
