use rphonetic::{DoubleMetaphone, Encoder};
use std::collections::HashSet;
use std::sync::OnceLock;

static COMMON: OnceLock<HashSet<&'static str>> = OnceLock::new();

fn common() -> &'static HashSet<&'static str> {
    COMMON.get_or_init(|| {
        let mut set = HashSet::with_capacity(5_200);
        set.extend(include_str!("common_words.txt").lines().map(str::trim).filter(|l| !l.is_empty()));
        set
    })
}

fn letters_only(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphabetic()).collect()
}

pub fn key(word: &str) -> String {
    let w = letters_only(word);
    if w.is_empty() {
        return String::new();
    }
    DoubleMetaphone::default().encode(&w)
}

pub fn is_common(word: &str) -> bool {
    // Cleanup already normalizes most tokens before looking them up.
    if word.bytes().any(|b| b.is_ascii_uppercase()) {
        common().contains(word.to_ascii_lowercase().as_str())
    } else {
        common().contains(word)
    }
}

/// True for a common word or a regular form of one: "cleaned", "failing", "longest", "planned", "tries".
pub fn is_common_form(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    is_common(&w)
        || ["s", "es", "d", "ed", "ing", "er", "est", "ly"].iter().filter_map(|suf| w.strip_suffix(suf)).filter(|stem| stem.len() >= 3).any(|stem| {
            let undoubled = stem.char_indices().next_back().map(|(i, _)| &stem[..i]).filter(|s| s.chars().next_back() == stem.chars().next_back());
            is_common(stem)
                || is_common(&format!("{stem}e"))
                || undoubled.is_some_and(is_common)
                || stem.strip_suffix('i').is_some_and(|s| is_common(&format!("{s}y")))
        })
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Case-insensitive bounded edit distance on the stack for short ASCII strings (returns false
/// immediately once every path exceeds `limit`).
fn ascii_within(a: &str, b: &str, limit: usize) -> Option<bool> {
    if a.len().max(b.len()) > 64 || !a.is_ascii() || !b.is_ascii() {
        return None;
    }
    if a.len().abs_diff(b.len()) > limit {
        return Some(false);
    }
    let mut row = [0usize; 65];
    for (i, cell) in row[..=b.len()].iter_mut().enumerate() {
        *cell = i;
    }
    for (i, x) in a.bytes().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        let mut best = row[0];
        for (j, y) in b.bytes().enumerate() {
            let above = row[j + 1];
            let cost = usize::from(!x.eq_ignore_ascii_case(&y));
            row[j + 1] = (diagonal + cost).min(1 + above.min(row[j]));
            best = best.min(row[j + 1]);
            diagonal = above;
        }
        if best > limit {
            return Some(false);
        }
    }
    Some(row[b.len()] <= limit)
}

/// Normalised Levenshtein <= 0.5, case-insensitive.
pub fn spelled_alike(a: &str, b: &str) -> bool {
    let limit = a.len().max(b.len()).max(1) / 2;
    if let Some(ok) = ascii_within(a, b, limit) {
        return ok;
    }
    let la = a.to_ascii_lowercase();
    let lb = b.to_ascii_lowercase();
    let max = la.chars().count().max(lb.chars().count()).max(1);
    (levenshtein(&la, &lb) as f32 / max as f32) <= 0.5
}

/// Normalised Levenshtein <= 1/3, case-insensitive: two letters in six, one in three.
pub fn spelled_close(a: &str, b: &str) -> bool {
    let limit = a.len().max(b.len()).max(1) / 3;
    if let Some(ok) = ascii_within(a, b, limit) {
        return ok;
    }
    let la = a.to_ascii_lowercase();
    let lb = b.to_ascii_lowercase();
    let max = la.chars().count().max(lb.chars().count()).max(1);
    levenshtein(&la, &lb) * 3 <= max
}

/// Tight edit distance for fuzzy screen-name matching: at most 2 edits and <= 1/3 of length
/// ("benaja"/"Vanaja", "Shawa"/"Showah"), blocking 3-edit long-word collisions ("repeating"/"Replying").
pub fn spelled_near_name(a: &str, b: &str) -> bool {
    let limit = (a.len().max(b.len()) / 3).min(2);
    if let Some(ok) = ascii_within(a, b, limit) {
        return ok;
    }
    let la = a.to_ascii_lowercase();
    let lb = b.to_ascii_lowercase();
    let dist = levenshtein(&la, &lb);
    let max = la.chars().count().max(lb.chars().count()).max(1);
    dist <= 2 && dist * 3 <= max
}

/// Spec rule: Metaphone keys equal, or normalised Levenshtein <= 0.5.
pub fn similar(a: &str, b: &str) -> bool {
    let (ka, kb) = (key(a), key(b));
    if !ka.is_empty() && ka == kb {
        return true;
    }
    spelled_alike(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_name_matching_agrees_with_full_edit_distance() {
        let mut words = vec![String::new(), "Élodie".into(), "x".repeat(64), "X".repeat(65)];
        for n in 1..128u32 {
            words.push(format!("{n:b}").replace('1', "A").replace('0', "b"));
        }
        for a in &words {
            for b in &words {
                let dist = levenshtein(&a.to_ascii_lowercase(), &b.to_ascii_lowercase());
                let expected = dist <= 2 && dist * 3 <= a.chars().count().max(b.chars().count());
                assert_eq!(spelled_near_name(a, b), expected, "{a} vs {b}");
            }
        }
    }

    #[test]
    fn hob_and_hawb_share_a_key() {
        assert_eq!(key("hob"), key("HAWB"));
        assert!(!key("hob").is_empty());
    }

    #[test]
    fn unrelated_words_differ() {
        assert_ne!(key("shipment"), key("invoice"));
    }

    #[test]
    fn common_guard() {
        assert!(is_common("bowl"));
        assert!(is_common("The"));
        assert!(!is_common("hob"));
    }

    #[test]
    fn regular_forms_of_common_words_are_common() {
        for w in ["cleaned", "Cleanly", "resets", "failing", "longest", "planned", "tries", "using"] {
            assert!(is_common_form(w), "{w}");
        }
        for w in ["benaja", "Shawa", "Vinaja", "Atlasian", "Reyes"] {
            assert!(!is_common_form(w), "{w}");
        }
    }

    #[test]
    fn similarity_rules() {
        assert!(similar("hob", "HAWB"));        // metaphone equal
        assert!(similar("delgato", "Delgado")); // edit distance
        assert!(!similar("very good", "excellent"));
    }
}
