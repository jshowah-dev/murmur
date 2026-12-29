use crate::config::config_dir;
pub use crate::config::{file_stamp, SaveOutcome, Stamp};
use crate::phonetic;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Term {
    pub written: String,
    #[serde(default)]
    pub spoken: Vec<String>,
    #[serde(default = "default_true")]
    pub phonetic: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Dictionary {
    #[serde(rename = "term", default)]
    pub terms: Vec<Term>,
    #[serde(skip, default = "default_loaded_cleanly")]
    loaded_cleanly: bool,
    /// Names read from the field being dictated into, for this dictation only. Never saved.
    #[serde(skip)]
    screen: Vec<String>,
}

fn default_loaded_cleanly() -> bool {
    true
}


const SEED: &[(&str, &[&str])] = &[
    ("HAWB", &["hob", "hawb", "haub"]),
    ("MAWB", &["mob", "mawb", "maub"]),
    ("BOL", &["bee oh el"]),
    ("WildFly", &["wild fly"]),
    ("Jira", &["jerry"]),
    ("QA", &["queue ay"]),
    ("EAR", &["ear"]),
];

pub fn path() -> PathBuf {
    config_dir().join("dictionary.toml")
}

/// Split into (leading, core, trailing) where core is the alphabetic-ish token.
fn split_token(tok: &str) -> (&str, &str, &str) {
    let start = tok.find(|c: char| c.is_alphanumeric()).unwrap_or(tok.len());
    let end = tok.char_indices().rev().find(|(_, c)| c.is_alphanumeric()).map_or(start, |(i, c)| i + c.len_utf8());
    (&tok[..start], &tok[start..end], &tok[end..])
}

struct Token<'a> {
    raw: &'a str,
    lead: &'a str,
    core: &'a str,
    trail: &'a str,
    stem: &'a str,
    suffix: &'a str,
}

/// Keep surrounding punctuation without doubling a final 'e' ("Dictate" + "es" -> "Dictates").
fn append_term(out: &mut String, lead: &str, written: &str, suffix: &str, trail: &str) {
    out.push_str(lead);
    out.push_str(written);
    if suffix.eq_ignore_ascii_case("es") && written.ends_with(['e', 'E']) {
        out.push_str(&suffix[1..]);
    } else {
        out.push_str(suffix);
    }
    out.push_str(trail);
}

/// "an Eon review" → "a Neon review": the article before a respelled name follows its new first
/// sound. "u" and "h" don't show theirs, and an acronym is said by its letters, so those are left.
fn fix_article(out: &mut String, heard: &str, written: &str) {
    let vowel = |w: &str| match w.chars().next().map(|c| c.to_ascii_lowercase()) {
        Some('a' | 'e' | 'i' | 'o') => Some(true),
        Some(c) if c.is_ascii_alphabetic() && !matches!(c, 'u' | 'h') => Some(false),
        _ => None,
    };
    let (Some(was), Some(now)) = (vowel(heard), vowel(written)) else { return };
    if was == now || written.chars().all(|c| !c.is_lowercase()) {
        return;
    }
    let start = out.trim_end_matches(' ').char_indices().rev().find(|(_, c)| !c.is_alphabetic()).map_or(0, |(i, c)| i + c.len_utf8());
    match (&out[start..], now) {
        ("an " | "An ", false) => {
            out.truncate(start + 1);
            out.push(' ');
        }
        ("a " | "A ", true) => {
            out.truncate(start + 1);
            out.push_str("n ");
        }
        _ => {}
    }
}

/// True when `a` and `b` are just inflectional/derivational variants of the same English word
/// ("prune"/"Pruned", "hook"/"Hooks", "artifact"/"Artifacts", "scriptural"/"Scripture") rather
/// than a misheard proper name ("benaja"/"Vanaja", "Shawa"/"Showah").
fn is_word_inflection(heard: &str, screen: &str) -> bool {
    const SUFFIXES: &[&str] = &["s", "es", "d", "ed", "ing", "er", "est", "ly", "al"];
    let h = heard.to_ascii_lowercase();
    let s = screen.to_ascii_lowercase();
    let adds_suffix = |base: &str, longer: &str| {
        longer.strip_prefix(base).is_some_and(|rest| SUFFIXES.contains(&rest))
            || base.strip_suffix('e').is_some_and(|stem| longer.strip_prefix(stem).is_some_and(|rest| SUFFIXES.contains(&rest)))
    };
    adds_suffix(&h, &s) || adds_suffix(&s, &h)
}
/// Strip a plural/possessive suffix; returns (stem, suffix).
fn strip_suffix(core: &str) -> (&str, &str) {
    for suf in ["'s", "es", "s"] {
        if core.len() > suf.len() + 1 && core.as_bytes()[core.len() - suf.len()..].eq_ignore_ascii_case(suf.as_bytes()) {
            let cut = core.len() - suf.len();
            return (&core[..cut], &core[cut..]);
        }
    }
    (core, "")
}

impl Dictionary {
    pub fn from_terms(terms: Vec<Term>) -> Self {
        Dictionary { terms, loaded_cleanly: true, screen: vec![] }
    }

    /// An empty dictionary marked as not loaded cleanly; used as a fallback when the real
    /// dictionary failed to load so it can never overwrite the on-disk file.
    pub fn empty_unloaded() -> Self {
        Dictionary { terms: vec![], loaded_cleanly: false, screen: vec![] }
    }

    pub fn seed() -> Self {
        Dictionary::from_terms(
            SEED.iter()
                .map(|(w, s)| Term { written: w.to_string(), spoken: s.iter().map(|x| x.to_string()).collect(), phonetic: true })
                .collect(),
        )
    }

    pub fn load_or_seed() -> Result<Self> {
        let p = path();
        if p.exists() {
            Self::from_toml(&std::fs::read_to_string(&p).context("read dictionary.toml")?)
        } else {
            let d = Self::seed();
            d.save()?;
            Ok(d)
        }
    }

    pub fn from_toml(s: &str) -> Result<Self> {
        toml::from_str(s).context("parse dictionary.toml")
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&path())
    }

    pub fn save_to(&self, p: &Path) -> Result<()> {
        if !self.loaded_cleanly {
            return Err(anyhow!("dictionary was not loaded cleanly; fix dictionary.toml first"));
        }
        crate::config::write_with_backup(p, &self.to_toml()?)
    }

    /// Load for editing. The stamp is read before the file, so a write landing mid-read shows
    /// up later as a conflict rather than being silently overwritten.
    pub fn load_stamped(p: &Path) -> Result<(Self, Stamp)> {
        let stamp = file_stamp(p);
        if stamp.is_none() {
            return Ok((Self::from_terms(vec![]), None));
        }
        let d = Self::from_toml(&std::fs::read_to_string(p).context("read dictionary.toml")?)?;
        Ok((d, stamp))
    }

    /// Save only if the file is still the version stamped at load (or at the last save).
    pub fn save_if_unchanged(&self, p: &Path, stamp: Stamp) -> Result<SaveOutcome> {
        if file_stamp(p) != stamp {
            return Ok(SaveOutcome::Conflict);
        }
        self.save_to(p)?;
        Ok(SaveOutcome::Saved(file_stamp(p)))
    }

    /// Longest phrase first, preserving dictionary order for ties. Matching ignores ASCII
    /// case, so borrow the words directly. Blank forms would match any token.
    fn phrases(&self) -> Vec<(Vec<&str>, &str)> {
        let mut v = Vec::new();
        for t in self.terms.iter().filter(|t| !t.written.trim().is_empty()) {
            for form in std::iter::once(&t.written).chain(&t.spoken) {
                let words: Vec<_> = form.split_whitespace().collect();
                if !words.is_empty() {
                    v.push((words, t.written.as_str()));
                }
            }
        }
        v.sort_by_key(|e| std::cmp::Reverse(e.0.len()));
        v
    }

    fn phonetic_lookup(&self, core: &str) -> Option<&str> {
        if core.is_empty() || phonetic::is_common(core) {
            return None;
        }
        let k = phonetic::key(core);
        if k.is_empty() {
            return None;
        }
        // Double Metaphone codes are short and collide across word lengths
        // (e.g. "hob"/"hobby" both -> "HP"); require equal length so an
        // unrelated longer word doesn't false-match a shorter dictionary entry.
        // Keys also collide across unrelated words of the same length ("scroll"/"sequel"
        // both -> "SKL"), so the spelling must be close too.
        let len = core.chars().count();
        let close = |candidate: &str| {
            candidate.chars().count() == len && phonetic::key(candidate) == k && phonetic::spelled_alike(candidate, core)
        };
        // An all-caps acronym is spelled out when spoken ("bee oh el"), so its written form
        // is never what the STT heard; matching it phonetically turns any short "PL"-sounding
        // word into "BOL". Acronyms match only through their spoken forms.
        let acronym = |w: &str| w.len() > 1 && w.chars().all(|c| c.is_ascii_uppercase());
        for t in self.terms.iter().filter(|t| t.phonetic) {
            if (!acronym(&t.written) && close(&t.written))
                || t.spoken.iter().any(|s| !s.contains(' ') && close(s))
            {
                return Some(&t.written);
            }
        }
        None
    }

    /// The written forms of the terms `text` holds, in any case: what an AI edit must keep as is.
    pub fn terms_in(&self, text: &str) -> Vec<String> {
        let lower = text.to_lowercase();
        self.terms.iter().filter(|t| !t.written.trim().is_empty() && lower.contains(&t.written.to_lowercase())).map(|t| t.written.clone()).collect()
    }

    /// This dictionary plus names read from the screen, for one dictation.
    pub fn with_screen_words(&self, words: Vec<String>) -> Dictionary {
        Dictionary { screen: words, ..self.clone() }
    }

    /// A screen name the heard word is likely a mishearing of: the same word in other case
    /// ("vanaja"), or one spelled within a letter or two of it ("Benaja"). The name is on screen,
    /// in the very field being dictated into, so a looser match than the dictionary's is safe;
    /// common words and acronyms are never changed.
    fn screen_lookup<'a>(screen: &'a [String], core: &str) -> Option<&'a str> {
        if screen.is_empty() {
            return None;
        }
        let n = core.chars().count();
        // Contractions ("can't" -> "Carnet") are never misheard proper names; possessives already
        // had "'s" stripped into `stem` before calling this.
        if n < 3 || core.contains('\'') || phonetic::is_common(core) || !core.chars().all(char::is_alphabetic) || core.chars().all(char::is_uppercase) {
            return None;
        }
        if let Some(w) = screen.iter().find(|w| w.eq_ignore_ascii_case(core)) {
            return Some(w);
        }
        // "cleaned" is a word that was said, not a mishearing of a "Cleanup" on screen
        if phonetic::is_common_form(core) {
            return None;
        }
        screen
            .iter()
            .map(String::as_str)
            .find(|w| w.chars().count().abs_diff(n) <= 1 && phonetic::spelled_near_name(w, core) && !is_word_inflection(core, w))
    }

    pub(crate) fn screen_words(&self) -> &[String] {
        &self.screen
    }

    pub fn apply(&self, text: &str) -> String {
        self.apply_with_screen(text, &self.screen)
    }

    pub(crate) fn apply_with_screen(&self, text: &str, screen: &[String]) -> String {
        if self.terms.is_empty() && screen.is_empty() {
            return text.to_string();
        }
        // Each token can be compared with every phrase. Split punctuation and suffixes once.
        let tokens: Vec<_> = text.split(' ').map(|raw| {
            let (lead, core, trail) = split_token(raw);
            let (stem, suffix) = strip_suffix(core);
            Token { raw, lead, core, trail, stem, suffix }
        }).collect();
        let phrases = self.phrases();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        'outer: while i < tokens.len() {
            if i > 0 {
                out.push(' ');
            }
            let first = &tokens[i];
            // exact, longest first
            for (phrase, written) in &phrases {
                let n = phrase.len();
                let Some(words) = tokens.get(i..i + n) else { continue };
                if !words[..n - 1].iter().zip(phrase).all(|(t, word)| t.core.eq_ignore_ascii_case(word)) {
                    continue;
                }
                // the last word whole ("chris"), else with a plural or possessive ending ("hobs")
                let last = &words[n - 1];
                let suffix = if last.core.eq_ignore_ascii_case(phrase[n - 1]) {
                    ""
                } else if last.stem.eq_ignore_ascii_case(phrase[n - 1]) {
                    last.suffix
                } else {
                    continue;
                };
                if !first.core.eq_ignore_ascii_case(written) {
                    fix_article(&mut out, first.core, written);
                }
                append_term(&mut out, first.lead, written, suffix, last.trail);
                i += n;
                continue 'outer;
            }
            // a screen name whole first: "Jones" isn't "Jon" plus "es"
            let found = self.phonetic_lookup(first.stem)
                .map(|w| (w, first.suffix))
                .or_else(|| Self::screen_lookup(screen, first.core).map(|w| (w, "")))
                .or_else(|| {
                    if first.suffix.is_empty() { None } else { Self::screen_lookup(screen, first.stem).map(|w| (w, first.suffix)) }
                });
            if let Some((written, suffix)) = found {
                fix_article(&mut out, first.core, written);
                append_term(&mut out, first.lead, written, suffix, first.trail);
            } else {
                out.push_str(first.raw);
            }
            i += 1;
        }
        out
    }

    /// What `learn` would add for this edit, without changing the dictionary.
    pub fn preview_learn(&self, before: &str, after: &str) -> Vec<Term> {
        self.clone().learn(before, after)
    }

    /// Word-level diff of before/after; phonetically similar replace-hunks (<=3 words a side) become terms.
    pub fn learn(&mut self, before: &str, after: &str) -> Vec<Term> {
        self.learn_checked(before, after).0
    }

    /// A correction can still be pasted when its spoken form belongs to a different term.
    pub fn learn_checked(&mut self, before: &str, after: &str) -> (Vec<Term>, Vec<String>) {
        let mut conflicts = Vec::new();
        let diff = TextDiff::from_words(before, after);
        let mut learned = Vec::new();
        let mut old: Vec<String> = Vec::new();
        let mut new: Vec<String> = Vec::new();
        let mut flush = |old: &mut Vec<String>, new: &mut Vec<String>, this: &mut Self, learned: &mut Vec<Term>| {
            if !old.is_empty() && !new.is_empty() && old.len() <= 3 && new.len() <= 3 {
                let o = old.join(" ");
                let n = new.join(" ");
                let (_, o_core, _) = split_token(&o);
                let (_, n_core, _) = split_token(&n);
                // whole words, not stems: "brinks" -> "Brinks" is the name, not "Brink" plus "s"
                let (o_word, n_word) = (o_core, n_core);
                let (o_stem, o_suf) = strip_suffix(o_core);
                let (n_stem, n_suf) = strip_suffix(n_core);
                // Only strip the written (after) side's suffix when both sides share the
                // same suffix (e.g. "hobs"->"HAWBs"); otherwise keep the written side verbatim
                // (e.g. "hermez"->"Hermes" must not become "Herme").
                let (o_core, n_core) = if !o_suf.is_empty() && o_suf.eq_ignore_ascii_case(n_suf) {
                    (o_stem, n_stem)
                } else {
                    (o_stem, n_core)
                };
                // Only the case changed ("murmur" -> "Murmur"): the written form alone does it,
                // since exact matching ignores case. A common word stays as the model cased it.
                if !n_word.is_empty() && o_word != n_word && o_word.eq_ignore_ascii_case(n_word) && !phonetic::is_common(n_word) {
                    if let Some(t) = this.terms.iter_mut().find(|t| t.written.eq_ignore_ascii_case(n_word)) {
                        if t.written != n_word {
                            t.written = n_word.to_string();
                            learned.push(Term { written: t.written.clone(), spoken: vec![], phonetic: t.phonetic });
                        }
                    } else {
                        let t = Term { written: n_word.to_string(), spoken: vec![], phonetic: false };
                        this.terms.push(t.clone());
                        learned.push(t);
                    }
                }
                // Never learn a common word as a spoken form: exact matching would then
                // rewrite it everywhere ("all" -> "Call" after a clipped first word).
                else if !o_core.is_empty() && !n_core.is_empty() && !phonetic::is_common(o_core) && !o_core.eq_ignore_ascii_case(n_core) && !crate::homophones::paired(o_core, n_core) && phonetic::similar(o_core, n_core) {
                    let spoken = o_core.to_ascii_lowercase();
                    if let Some(owner) = this.terms.iter().find(|t| !t.written.eq_ignore_ascii_case(n_core)
                        && (t.written.eq_ignore_ascii_case(&spoken) || t.spoken.iter().any(|s| s.eq_ignore_ascii_case(&spoken)))) {
                        conflicts.push(format!("“{spoken}” already matches “{}”. This edit won’t change that mapping.", owner.written));
                    } else if let Some(t) = this.terms.iter_mut().find(|t| t.written.eq_ignore_ascii_case(n_core)) {
                        if !t.spoken.iter().any(|s| s.eq_ignore_ascii_case(&spoken)) {
                            t.spoken.push(spoken.clone());
                            learned.push(Term { written: t.written.clone(), spoken: vec![spoken], phonetic: t.phonetic });
                        }
                    } else {
                        let t = Term { written: n_core.to_string(), spoken: vec![spoken], phonetic: true };
                        this.terms.push(t.clone());
                        learned.push(t);
                    }
                }
            }
            old.clear();
            new.clear();
        };
        for change in diff.iter_all_changes() {
            let word = change.value().trim();
            match change.tag() {
                ChangeTag::Equal => flush(&mut old, &mut new, self, &mut learned),
                ChangeTag::Delete => { if !word.is_empty() { old.push(word.to_string()); } }
                ChangeTag::Insert => { if !word.is_empty() { new.push(word.to_string()); } }
            }
        }
        flush(&mut old, &mut new, self, &mut learned);
        (learned, conflicts)
    }
}

/// dictionary.toml as the pipeline sees it: reloaded into the shared dictionary when its
/// modified time changes (the editor, Fix-last or a hand edit). A bad edit keeps the last good terms.
pub struct DictionaryFile {
    path: PathBuf,
    stamp: Stamp,
}

impl DictionaryFile {
    /// Starts from the file's current stamp: the shared dictionary was loaded from it at startup.
    pub fn new(path: PathBuf) -> Self {
        let stamp = file_stamp(&path);
        DictionaryFile { path, stamp }
    }

    /// Reload if the file changed since the last check. Returns what was wrong, once per bad edit.
    pub fn refresh(&mut self, shared: &std::sync::Mutex<Dictionary>) -> Option<crate::notice::FileProblem> {
        let stamp = file_stamp(&self.path);
        if stamp == self.stamp {
            return None;
        }
        // deleted: keep what we have; it comes back on the next save or restart
        if stamp.is_none() {
            self.stamp = stamp;
            return None;
        }
        // briefly locked (a scanner, a rename in flight): keep the old stamp so the next dictation retries
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("dictionary.toml not readable yet: {e}");
                return None;
            }
        };
        self.stamp = stamp;
        match Dictionary::from_toml(&text) {
            Ok(d) => {
                log::info!("reloaded {} dictionary terms", d.terms.len());
                *shared.lock().unwrap_or_else(|e| e.into_inner()) = d;
                None
            }
            Err(e) => {
                log::error!("dictionary.toml: {e:#}");
                // after a failed startup there are no previous terms to keep
                let effect = if shared.lock().unwrap_or_else(|e| e.into_inner()).loaded_cleanly {
                    crate::notice::Effect::KeepingTerms
                } else {
                    crate::notice::Effect::CorrectionsOff
                };
                Some(crate::notice::file_problem(&self.path, &e, effect))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict() -> Dictionary {
        Dictionary::from_terms(vec![
            Term { written: "HAWB".into(), spoken: vec!["hob".into(), "hawb".into()], phonetic: true },
            Term { written: "BOL".into(), spoken: vec!["bee oh el".into()], phonetic: true },
            Term { written: "Delgado".into(), spoken: vec![], phonetic: true },
        ])
    }

    fn on_screen(words: &[&str]) -> Dictionary {
        dict().with_screen_words(words.iter().map(|w| w.to_string()).collect())
    }

    #[test]
    fn a_misheard_name_takes_the_screen_spelling() {
        let d = on_screen(&["Vanaja", "Showah"]);
        assert_eq!(d.apply("thanks benaja, talk soon"), "thanks Vanaja, talk soon");
        assert_eq!(d.apply("ask vanaja's team"), "ask Vanaja's team");
        assert_eq!(d.apply("from Shawa"), "from Showah");
    }

    #[test]
    fn screen_names_leave_common_words_and_acronyms_alone() {
        let d = on_screen(&["Mike", "Utah", "Will"]);
        assert_eq!(d.apply("I like it, will do"), "I like it, will do");
        assert_eq!(d.apply("deploy to UAT"), "deploy to UAT");
    }

    #[test]
    fn a_whole_screen_name_beats_its_plural_stem() {
        assert_eq!(on_screen(&["Reyes"]).apply("call reyes"), "call Reyes");
    }

    #[test]
    fn a_fix_between_paired_words_is_not_learned() {
        let mut d = dict();
        assert!(d.learn("ask Claude about it", "ask cloud about it").is_empty());
        assert!(!d.terms.iter().any(|t| t.written == "cloud"));
    }

    #[test]
    fn terms_in_finds_terms_in_any_case() {
        assert_eq!(dict().terms_in("the hawb count and the delgado file"), ["HAWB", "Delgado"]);
    }

    #[test]
    fn screen_names_never_reach_the_saved_file() {
        let toml = on_screen(&["Vanaja"]).to_toml().unwrap();
        assert!(!toml.contains("Vanaja"));
    }

    #[test]
    fn non_ascii_words_pass_through() {
        assert_eq!(dict().apply("meet me at the café, Zoë"), "meet me at the café, Zoë");
        let mut d = dict();
        d.learn("the cafe", "the café");
    }

    #[test]
    fn an_empty_spoken_form_matches_nothing() {
        let d = Dictionary::from_terms(vec![
            Term { written: "Acme".into(), spoken: vec!["".into(), " ".into()], phonetic: false },
            Term { written: "".into(), spoken: vec![], phonetic: false },
        ]);
        assert_eq!(d.apply("wait … then go"), "wait … then go");
    }

    #[test]
    fn a_spoken_form_ending_in_s_matches_whole() {
        let d = Dictionary::from_terms(vec![Term { written: "Kris".into(), spoken: vec!["chris".into()], phonetic: false }]);
        assert_eq!(d.apply("call chris now"), "call Kris now");
        assert_eq!(d.apply("call chris's phone"), "call Kris's phone");
    }

    #[test]
    fn preview_learn_reports_terms_without_mutating() {
        let d = dict();
        let before = d.terms.clone();
        let l = d.preview_learn("load the hermez truck", "load the Hermes truck");
        assert_eq!(l.iter().map(|t| t.written.as_str()).collect::<Vec<_>>(), ["Hermes"]);
        assert_eq!(d.terms, before);
    }

    #[test]
    fn learn_refuses_common_word_as_spoken_form() {
        let mut d = dict();
        assert!(d.learn("All Mr. Kowalczyk today.", "Call Mr. Kowalczyk today.").is_empty());
        assert_eq!(d.apply("all of them"), "all of them");
    }

    #[test]
    fn acronym_written_form_is_not_phonetically_matched() {
        // "bul" keys to "PL" like "BOL"; it must stay as heard (Jeff said "plus", got "BOL")
        assert_eq!(dict().apply("add the bul now"), "add the bul now");
        assert_eq!(dict().apply("the hob is late"), "the HAWB is late");
    }

    #[test]
    fn exact_single_word_case_insensitive() {
        assert_eq!(dict().apply("the Hob is late"), "the HAWB is late");
    }

    #[test]
    fn matching_preserves_spacing_punctuation_suffix_case_and_tie_order() {
        let d = Dictionary::from_terms(vec![
            Term { written: "HQ".into(), spoken: vec!["main".into()], phonetic: false },
            Term { written: "NorthGate".into(), spoken: vec!["Main  Gate".into()], phonetic: false },
            Term { written: "Other".into(), spoken: vec!["main gate".into()], phonetic: false },
        ]);
        assert_eq!(d.apply("  (MAIN gate'S),  main! "), "  (NorthGate'S),  HQ! ");
    }

    #[test]
    fn exact_multi_word_longest_first() {
        assert_eq!(dict().apply("check the bee oh el now"), "check the BOL now");
    }

    #[test]
    fn word_boundary_respected() {
        assert_eq!(dict().apply("hobby"), "hobby");
    }

    #[test]
    fn phonetic_match_for_uncommon_token() {
        assert_eq!(dict().apply("the haub arrived"), "the HAWB arrived");
    }

    #[test]
    fn phonetic_needs_close_spelling() {
        // "scroll" keys to "SKL" like "sequel"; Jeff said "scroll up", got "SQL up"
        let d = Dictionary::from_terms(vec![Term { written: "SQL".into(), spoken: vec!["sequel".into()], phonetic: true }]);
        assert_eq!(d.apply("so I don't have to scroll up"), "so I don't have to scroll up");
        assert_eq!(d.apply("write the sequel query"), "write the SQL query");
    }

    #[test]
    fn phonetic_skips_common_words() {
        assert_eq!(dict().apply("a bowl of soup"), "a bowl of soup");
    }

    #[test]
    fn suffix_carry() {
        assert_eq!(dict().apply("two hobs, the hob's label"), "two HAWBs, the HAWB's label");
    }

    #[test]
    fn punctuation_preserved() {
        assert_eq!(dict().apply("Hob."), "HAWB.");
    }

    #[test]
    fn conflicting_correction_keeps_the_existing_mapping() {
        let mut d = Dictionary::from_terms(vec![Term { written: "Other".into(), spoken: vec!["delgato".into()], phonetic: false }]);
        let (learned, warnings) = d.learn_checked("delgato", "Delgado");
        assert!(learned.is_empty());
        assert!(warnings[0].contains("Other"));
        assert_eq!(d.apply("delgato"), "Other");
    }

    #[test]
    fn learn_similar_substitution() {
        let mut d = Dictionary::from_terms(vec![]);
        let learned = d.learn("send the hob to delgato", "send the HAWB to Delgado");
        assert_eq!(learned.len(), 2);
        assert_eq!(learned[0].written, "HAWB");
        assert_eq!(learned[0].spoken, vec!["hob"]);
        assert_eq!(d.apply("hob"), "HAWB");
    }

    #[test]
    fn learn_plural_strips_suffix() {
        let mut d = Dictionary::from_terms(vec![]);
        let learned = d.learn("two hobs", "two HAWBs");
        assert_eq!(learned.len(), 1);
        assert_eq!(learned[0].written, "HAWB");
        assert!(learned[0].spoken.contains(&"hob".to_string()));
        assert_eq!(d.apply("hobs"), "HAWBs");
    }

    #[test]
    fn learn_keeps_written_form_when_suffixes_differ() {
        let mut d = Dictionary::from_terms(vec![]);
        let learned = d.learn("send to hermez", "send to Hermes");
        assert_eq!(learned.len(), 1);
        assert_eq!(learned[0].written, "Hermes");
        assert_eq!(d.apply("hermez"), "Hermes");
    }

    #[test]
    fn learn_a_capital_only_fix() {
        let mut d = Dictionary::from_terms(vec![]);
        let learned = d.learn("we shipped murmur today", "we shipped Murmur today");
        assert_eq!(learned.len(), 1);
        assert_eq!(learned[0].written, "Murmur");
        assert_eq!(d.apply("open murmur now"), "open Murmur now");
        // a common word keeps the model's case
        assert!(Dictionary::from_terms(vec![]).learn("and the cat", "and The cat").is_empty());
        // an existing term takes the new case instead of gaining a twin
        let mut d = Dictionary::from_terms(vec![Term { written: "brinks".into(), spoken: vec![], phonetic: true }]);
        d.learn("call brinks", "call Brinks");
        assert_eq!(d.terms.len(), 1);
        assert_eq!(d.terms[0].written, "Brinks");
    }

    #[test]
    fn a_two_word_written_form_matches_in_any_case() {
        let d = Dictionary::from_terms(vec![Term { written: "Showah Co".into(), spoken: vec![], phonetic: false }]);
        assert_eq!(d.apply("email showah co, today"), "email Showah Co, today");
    }

    #[test]
    fn learn_ignores_rewording() {
        let mut d = Dictionary::from_terms(vec![]);
        let learned = d.learn("that is very good", "that is excellent");
        assert!(learned.is_empty());
    }

    #[test]
    fn learn_appends_to_existing_term() {
        let mut d = dict();
        d.learn("the haub", "the HAWB");
        let t = d.terms.iter().find(|t| t.written == "HAWB").unwrap();
        assert!(t.spoken.contains(&"haub".to_string()));
        assert_eq!(d.terms.len(), 3);
    }

    #[test]
    fn toml_round_trip() {
        let d = dict();
        let s = d.to_toml().unwrap();
        let back = Dictionary::from_toml(&s).unwrap();
        assert_eq!(back.terms.len(), 3);
        assert_eq!(back.terms[0].written, "HAWB");
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-dict-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("dictionary.toml")
    }

    #[test]
    fn save_if_unchanged_saves_when_stamp_matches() {
        let p = temp_path("match");
        dict().save_to(&p).unwrap();
        let (mut d, stamp) = Dictionary::load_stamped(&p).unwrap();
        assert!(stamp.is_some());
        d.terms.push(Term { written: "Kowalczyk".into(), spoken: vec![], phonetic: true });
        let out = d.save_if_unchanged(&p, stamp).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(Some(_))));
        let (back, _) = Dictionary::load_stamped(&p).unwrap();
        assert_eq!(back.terms.len(), 4);
        assert!(p.with_extension("toml.bak").exists());
    }

    #[test]
    fn save_if_unchanged_reports_conflict_after_outside_write() {
        let p = temp_path("conflict");
        dict().save_to(&p).unwrap();
        let (d, stamp) = Dictionary::load_stamped(&p).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "[[term]]\nwritten = \"Outside\"\n").unwrap();
        assert_eq!(d.save_if_unchanged(&p, stamp).unwrap(), SaveOutcome::Conflict);
        let (back, _) = Dictionary::load_stamped(&p).unwrap();
        assert_eq!(back.terms[0].written, "Outside");
    }

    #[test]
    fn save_if_unchanged_refuses_when_not_loaded_cleanly() {
        let p = temp_path("unloaded");
        dict().save_to(&p).unwrap();
        let stamp = file_stamp(&p);
        assert!(Dictionary::empty_unloaded().save_if_unchanged(&p, stamp).is_err());
        assert_eq!(Dictionary::load_stamped(&p).unwrap().0.terms.len(), 3);
    }

    #[test]
    fn load_stamped_missing_file_is_empty_with_no_stamp() {
        let p = temp_path("missing");
        let (d, stamp) = Dictionary::load_stamped(&p).unwrap();
        assert!(d.terms.is_empty());
        assert_eq!(stamp, None);
    }

    #[test]
    fn a_broken_reload_after_a_failed_startup_says_corrections_are_off() {
        let p = temp_path("reload-unloaded");
        std::fs::write(&p, "[[term]\nbroken").unwrap();
        let shared = std::sync::Mutex::new(Dictionary::empty_unloaded());
        let mut f = DictionaryFile::new(p.clone());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "# a\n# b\n# c\nbroken\n").unwrap();
        // no good terms were ever loaded, so none are kept
        assert_eq!(f.refresh(&shared).unwrap().effect, crate::notice::Effect::CorrectionsOff);
    }

    #[test]
    fn a_broken_reload_names_the_line_and_keeps_the_terms() {
        let p = temp_path("reload-line");
        dict().save_to(&p).unwrap();
        let shared = std::sync::Mutex::new(dict());
        let mut f = DictionaryFile::new(p.clone());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "# a\n# b\n# c\nbroken\n").unwrap();
        let got = f.refresh(&shared).unwrap();
        assert_eq!(got.line, Some(4));
        assert_eq!(got.effect, crate::notice::Effect::KeepingTerms);
        assert_eq!(got.path, p);
        // deleted while running: nothing to report
        std::fs::remove_file(&p).unwrap();
        assert_eq!(f.refresh(&shared), None);
    }

    #[test]
    fn dictionary_file_reloads_on_change_and_keeps_last_good() {
        let p = temp_path("reload");
        dict().save_to(&p).unwrap();
        let shared = std::sync::Mutex::new(dict());
        let mut f = DictionaryFile::new(p.clone());
        // unchanged since new(): not re-read
        assert_eq!(f.refresh(&shared), None);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "[[term]]\nwritten = \"Kowalczyk\"\nspoken = [\"kowalski\"]\n").unwrap();
        assert_eq!(f.refresh(&shared), None);
        assert_eq!(shared.lock().unwrap().apply("call kowalski"), "call Kowalczyk");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "[[term]\nbroken").unwrap();
        assert!(f.refresh(&shared).is_some());
        // reported once per bad version
        assert_eq!(f.refresh(&shared), None);
        assert_eq!(shared.lock().unwrap().terms[0].written, "Kowalczyk");
    }

    #[test]
    fn dictionary_file_revives_after_failed_startup() {
        let p = temp_path("revive");
        std::fs::write(&p, "[[term]\nbroken").unwrap();
        let shared = std::sync::Mutex::new(Dictionary::empty_unloaded());
        let mut f = DictionaryFile::new(p.clone());
        std::thread::sleep(std::time::Duration::from_millis(20));
        dict().save_to(&p).unwrap();
        assert_eq!(f.refresh(&shared), None);
        let d = shared.lock().unwrap();
        assert_eq!(d.terms.len(), 3);
        // the reloaded copy is saveable again
        d.save_to(&p).unwrap();
    }

    // macOS has no share-mode locks for a scanner to hold the file with
    #[cfg(windows)]
    #[test]
    fn unreadable_file_is_retried_without_a_notice() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = temp_path("locked");
        dict().save_to(&p).unwrap();
        let shared = std::sync::Mutex::new(dict());
        let mut f = DictionaryFile::new(p.clone());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "[[term]]\nwritten = \"Kowalczyk\"\n").unwrap();
        // another process (e.g. a virus scanner) holds the file with no sharing
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        assert_eq!(f.refresh(&shared), None);
        assert_eq!(shared.lock().unwrap().terms.len(), 3);
        drop(lock);
        assert_eq!(f.refresh(&shared), None);
        assert_eq!(shared.lock().unwrap().terms[0].written, "Kowalczyk");
    }

    #[test]
    fn missing_file_keeps_current_terms() {
        let p = temp_path("gone");
        dict().save_to(&p).unwrap();
        let shared = std::sync::Mutex::new(dict());
        let mut f = DictionaryFile::new(p.clone());
        std::fs::remove_file(&p).unwrap();
        assert_eq!(f.refresh(&shared), None);
        assert_eq!(shared.lock().unwrap().terms.len(), 3);
    }

    #[test]
    fn screen_words_do_not_corrupt_contractions_or_regular_words() {
        // Jeff's corpus, 2026-12-06: "can't" -> "Carnet", "prune" -> "Pruned",
        // "artifact" -> "Artifacts", "hook" -> "Hooks", "scriptural" -> "Scripture",
        // "repeating" -> "Replying"
        let d = on_screen(&["Carnet", "Pruned", "Hooks", "Artifacts", "Scripture", "Replying"]);
        assert_eq!(d.apply("I can't remember where the documents are kept."), "I can't remember where the documents are kept.");
        assert_eq!(d.apply("Please prune any branches that have been merged."), "Please prune any branches that have been merged.");
        assert_eq!(d.apply("create an artifact of how we did this audit."), "create an artifact of how we did this audit.");
        assert_eq!(d.apply("whether it's a hook or a plugin"), "whether it's a hook or a plugin");
        assert_eq!(d.apply("link the quotes to a scriptural truth"), "link the quotes to a scriptural truth");
        assert_eq!(d.apply("I'm kind of repeating what others have said."), "I'm kind of repeating what others have said.");
    }

    #[test]
    fn suffix_on_term_ending_in_e_does_not_double_e() {
        // Jeff's corpus: Term "Dictate" (spoken "dictat") turned "dictates" into "Dictatees"
        let d = Dictionary::from_terms(vec![Term { written: "Dictate".into(), spoken: vec!["dictat".into()], phonetic: true }]);
        assert_eq!(d.apply("my app dictates well"), "my app Dictates well");
    }
}
