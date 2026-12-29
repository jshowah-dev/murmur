use crate::config::Config;
use crate::context::Profile;
use crate::dictionary::Dictionary;
use crate::snippets::Snippets;

/// True when `dropped`, said after `prev`, opened a sentence that the next word now has to open.
/// Only after "p.m." and the like: anywhere else `tidy` sees the sentence end for itself.
fn passes_capital(prev: Option<&str>, dropped: &str) -> bool {
    dropped.starts_with(char::is_uppercase) && prev.is_some_and(|p| crate::lists::shortened(p).is_some())
}

fn strip_fillers(text: &str, fillers: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut opens = false;
    for tok in text.split(' ') {
        let raw: String = tok.chars().filter(|c| c.is_alphanumeric()).collect();
        let core = raw.to_ascii_lowercase();
        // "the ER" and "5 mm" are words, not hesitations
        let acronym = raw.len() > 1 && raw.chars().all(|c| c.is_ascii_uppercase());
        let unit = core == "mm" && out.last().is_some_and(|p| p.ends_with(|c: char| c.is_ascii_digit()));
        if !acronym && !unit && fillers.iter().any(|f| f.eq_ignore_ascii_case(&core)) {
            opens |= passes_capital(out.last().map(String::as_str), tok);
            // keep the filler's trailing sentence punctuation on the previous token
            if tok.ends_with(['.', '!', '?']) {
                if let Some(last) = out.last_mut() {
                    // "I think, um. Yes." → "I think. Yes.", not "think,."
                    if last.ends_with([',', ';', ':']) {
                        last.pop();
                    }
                    if !last.ends_with(['.', '!', '?']) {
                        last.push_str(&tok[tok.len() - 1..]);
                    }
                }
            } else if tok.ends_with(',') {
                // drop a redundant trailing comma left on the previous token
                if let Some(last) = out.last_mut() {
                    if last.ends_with(',') {
                        last.pop();
                    }
                }
            }
            continue;
        }
        out.push(if opens { crate::lists::capitalise(tok, true) } else { tok.to_string() });
        opens &= tok.is_empty();
    }
    out.join(" ")
}

/// Words that are said twice on purpose: "I know that that works", "what it is is", "no no".
const DOUBLED_ON_PURPOSE: &[&str] = &["that", "had", "is", "no", "bye", "very", "really"];
const DIGIT_WORDS: &[&str] = &["zero", "oh", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
/// Short technical terms outside the common-word list that can look like false starts.
const JARGON: &[&str] = &["prod", "auth", "env", "spec", "docs", "stat", "temp", "init", "ops"];

/// True when `prev` is a stutter of `next`: the same word again, or the start of `next` cut off.
/// A sentence end between them is a real repeat ("Done. Done."), and a cut-off that is itself a
/// real word is more likely meant ("pro professional", "app approval").
fn stutters(prev: &str, next: &str, opens: bool, dict: &Dictionary) -> bool {
    if prev.ends_with(['.', '!', '?']) {
        return false;
    }
    let (p, n) = (bare(prev), bare(next));
    if p.is_empty() || p.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    if p == n {
        // "on eleven eleven" is a date
        return !DOUBLED_ON_PURPOSE.contains(&p.as_str()) && !DIGIT_WORDS.contains(&p.as_str()) && !NUMBER_WORDS.contains(&p.as_str());
    }
    if inflects(&p, &n) {
        return true;
    }
    if crate::phonetic::is_common(&p) || JARGON.contains(&p.as_str()) || in_dictionary(&p, dict) {
        return false;
    }
    let (p_len, n_len) = (p.chars().count(), n.chars().count());
    if p_len >= 2 && n_len > p_len + 1 && n.starts_with(&p) {
        return true;
    }
    // Cut-off word whose trailing letter diverged by one char ("reduct reduced", "descrip
    // describe"): uncommon, shares a 5+ char stem, shorter than the finished word, and not a
    // mid-sentence proper noun.
    let mid_sentence_cap = !opens
        && prev
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .starts_with(|c: char| c.is_uppercase());
    if mid_sentence_cap {
        return false;
    }
    let shared = p.chars().zip(n.chars()).take_while(|(a, b)| a == b).count();
    // cut off with the vowel lost before its last letter: "undr understand", not "admins
    // administrative"
    let lost_vowel = n.chars().nth(shared).is_some_and(|c| !is_consonant(c)) && n.chars().nth(p_len) == p.chars().last() && !p.ends_with('s');
    if p_len >= 4 && shared == p_len - 1 && n_len > p_len + 1 && lost_vowel && p.chars().rev().take(2).all(is_consonant) {
        return true;
    }
    shared >= 5 && p_len - shared == 1 && n_len > p_len && crate::phonetic::spelled_alike(&p, &n)
}

/// True when `next` is `prev` with an ending added: "guess guessing", "make making", "run running".
/// Short words are left out, since "give it its due" and "give her hers" are said on purpose.
fn inflects(prev: &str, next: &str) -> bool {
    const ENDINGS: &[&str] = &["s", "es", "ed", "ing"];
    if prev.len() < 3 || prev == "her" {
        return false;
    }
    let Some(rest) = next.strip_prefix(prev) else {
        // "make making": the silent e goes before -ing
        return prev.strip_suffix('e').is_some_and(|stem| next.strip_prefix(stem) == Some("ing"));
    };
    if ENDINGS.contains(&rest) {
        return true;
    }
    // "run running", "stop stopped": the last letter doubles before -ing or -ed
    let last = prev.chars().next_back().expect("three or more bytes");
    rest.strip_prefix(last).is_some_and(|e| e == "ing" || e == "ed")
}

/// The word is a term's written form or one of its single-word spoken forms.
fn in_dictionary(word: &str, dict: &Dictionary) -> bool {
    dict.terms
        .iter()
        .any(|t| t.written.eq_ignore_ascii_case(word) || t.spoken.iter().any(|s| s.eq_ignore_ascii_case(word)))
}

/// True when `frags`, two short made-up words in a row, sound like the start of `next` cut off: the
/// model wrote a "dic-" as "dach sh" before "dictionary" (Jeff, 2026-12-03). Each fragment is
/// lowercase (so not a name), unpunctuated, and not a common word, jargon or dictionary term. One
/// fragment alone isn't enough: the common-word list misses real words ("coin counter", "glee club").
fn sounds_cut_off(frags: &[&str], next: &str, dict: &Dictionary) -> bool {
    let fragment = |f: &&str| {
        f.len() <= 4
            && f.chars().all(|c| c.is_ascii_lowercase())
            && !crate::phonetic::is_common(f)
            && !JARGON.contains(f)
            && !in_dictionary(f, dict)
    };
    if frags.len() != 2 || !frags.iter().all(fragment) {
        return false;
    }
    let (said, whole) = (crate::phonetic::key(&frags.concat()), crate::phonetic::key(&bare(next)));
    said.len() >= 2 && whole.len() > said.len() && whole.starts_with(&said)
}

fn is_consonant(c: char) -> bool {
    c.is_ascii_lowercase() && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

/// Words a verb follows, so a letter after one isn't a label: "need to d do".
const BEFORE_VERB: &[&str] = &["to", "will", "can", "could", "would", "should", "must", "might", "be"];
/// "What s the status", "that s not": the model lost the apostrophe. Only between these words, or
/// "make sure that s stays" and "hit that s key" would get one too.
const TAKES_S: &[&str] = &["that", "what", "it", "he", "she", "there", "here", "where", "who", "how"];
const AFTER_S: &[&str] = &["the", "a", "an", "not", "my", "your", "our", "this", "going", "wrong", "next", "why", "how", "what", "because", "really", "fine", "good", "right", "all"];

/// True when `tok`, a consonant on its own, is the start of `next` that didn't come out: "need to d
/// do", "the other s sessions", "can d can", "pri t prioritize". Anywhere else it may be a label or
/// a lost apostrophe, and a sound left in is better than a word lost.
fn cut_off_letter(tok: &str, prev: &str, next: &str) -> bool {
    let restarts = next.len() > 1 && next.starts_with(tok);
    let before_verb = BEFORE_VERB.contains(&prev) && (restarts || prev == next && prev != "to" && prev != "be");
    let before_noun = tok == "s" && matches!(prev, "of" | "other") && restarts;
    let inside = prev.len() > 2 && next.len() > prev.len() && next.starts_with(prev) && !crate::phonetic::is_common(prev);
    // "can t tell"
    (before_verb || before_noun || inside) && !(tok == "t" && prev.ends_with('n'))
}

/// Drops the letters `cut_off_letter` finds, and puts back the apostrophe in "What s the status".
/// Letters in a dictionary term or a snippet trigger ("c corp"), and before a spoken symbol ("d dot
/// rs"), stay.
fn drop_cut_offs(text: &str, dict: &Dictionary, snippets: &Snippets, cfg: &Config) -> String {
    let tokens: Vec<&str> = text.split(' ').filter(|t| !t.is_empty()).collect();
    let spelled = |t: &str| {
        let terms = dict.terms.iter().flat_map(|d| d.spoken.iter().chain([&d.written]));
        terms.chain(snippets.snippets.iter().map(|s| &s.trigger)).any(|s| s.split_whitespace().any(|w| w.eq_ignore_ascii_case(t)))
    };
    let symbol = |t: &str| PUNCTUATION.iter().any(|(words, _)| words[0] == t) || cfg.symbols.keys().any(|s| s.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(t)));
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut changed = false;
    for (i, tok) in tokens.iter().enumerate() {
        let letter = tok.len() == 1 && tok.chars().all(is_consonant);
        let next = tokens.get(i + 1).filter(|n| letter && n.starts_with(char::is_alphanumeric)).map(|n| bare(n)).unwrap_or_default();
        let asked = out.len().checked_sub(2).is_some_and(|k| HELPERS.contains(&bare(&out[k]).as_str()));
        // said on from the word before, with no pause
        if let Some(prev) = out.last_mut().filter(|p| !next.is_empty() && p.ends_with(char::is_alphanumeric)) {
            let word = bare(prev);
            if *tok == "s" && !asked && TAKES_S.contains(&word.as_str()) && AFTER_S.contains(&next.as_str()) {
                prev.push_str("'s");
                changed = true;
                continue;
            }
            // "Will s settings": a name
            if cut_off_letter(tok, prev, &next) && !symbol(&next) && !spelled(tok) {
                changed = true;
                continue;
            }
        }
        out.push(tok.to_string());
    }
    // rebuilt only on a change, so spacing elsewhere is left as it was
    if changed { out.join(" ") } else { text.to_string() }
}

/// Words that open a saying with the same words twice: "What stays in Vegas stays in Vegas", "if we
/// win we win".
const TWICE_AFTER: &[&str] = &[
    "what", "whatever", "who", "whoever", "where", "wherever", "when", "whenever", "how", "however", "which", "whichever", "why", "if", "once", "that", "as",
    "while", "because", "unless", "until", "since",
];

/// A phrase started again keeps the second go: "will you will you also", "find a PR can you find a
/// PR that". It has to go on from there: said on purpose, a repeat ends the clause ("I get it I get
/// it."), follows a word like "if", or has a rhythm ("up and down up and down").
fn drop_restarts(text: &str) -> String {
    let mut tokens: Vec<String> = text.split(' ').filter(|t| !t.is_empty()).map(String::from).collect();
    let before = tokens.len();
    let mut i = 0;
    while i < tokens.len() {
        let restart = (2..=6).rev().find(|&k| {
            let Some(both) = tokens.get(i..i + 2 * k).filter(|_| i + 2 * k < tokens.len()) else { return false };
            let unbroken = both.iter().all(|t| t.starts_with(char::is_alphanumeric) && t.ends_with(char::is_alphanumeric));
            if !unbroken || !(0..k).all(|n| bare(&both[n]) == bare(&both[k + n])) {
                return false;
            }
            let words: Vec<String> = both[..k].iter().map(|t| bare(t)).collect();
            let counted = words.iter().any(|w| w.chars().any(|c| c.is_ascii_digit()) || NUMBER_WORDS.contains(&w.as_str()));
            // "years and years and", "up and down up and down"
            let rhythm = !(1..k).all(|p| words[p..] != words[..k - p]) || words.iter().any(|w| w == "and");
            let opens = HELPERS.contains(&words[0].as_str()) || PEOPLE.contains(&words[0].as_str()) && !matches!(words[1].as_str(), "know" | "do" | "will" | "said");
            let saying = i > 0 && TWICE_AFTER.contains(&bare(&tokens[i - 1]).as_str());
            !counted && !rhythm && !saying && (k > 2 || opens)
        });
        match restart {
            Some(k) => {
                // the first go's capital opens the sentence
                if tokens[i].starts_with(char::is_uppercase) {
                    tokens[i + k] = crate::lists::capitalise(&tokens[i + k], true);
                }
                tokens.drain(i..i + k);
            }
            None => i += 1,
        }
    }
    if tokens.len() == before { text.to_string() } else { tokens.join(" ") }
}

/// Each stutter goes and the word after it stays, keeping that word's punctuation.
fn drop_stutters(text: &str, dict: &Dictionary) -> String {
    let mut out: Vec<std::borrow::Cow<str>> = Vec::new();
    for tok in text.split(' ') {
        let mut tok = std::borrow::Cow::from(tok);
        let opens = out.iter().rev().skip(1).find(|t| !t.is_empty()).is_none_or(|t| t.ends_with(['.', '!', '?']));
        if out.last().is_some_and(|prev| stutters(prev, &tok, opens, dict)) {
            let cut = out.pop().expect("checked above");
            if passes_capital(out.last().map(|p| p.as_ref()), &cut) {
                tok = crate::lists::capitalise(&tok, true).into();
            }
        } else if out.len() >= 2 && sounds_cut_off(&[&out[out.len() - 2], &out[out.len() - 1]], &tok, dict) {
            out.truncate(out.len() - 2);
        }
        out.push(tok);
    }
    out.join(" ")
}

/// Said between two like items, these take back the first: "Tuesday, no, Wednesday".
const MARKERS: &[&[&str]] = &[&["no"], &["i", "mean"], &["actually"], &["sorry"]];
const DAYS: &[&str] = &["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "today", "tomorrow", "tonight", "yesterday"];
const MONTHS: &[&str] = &["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
const NUMBER_WORDS: &[&str] = &[
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen",
    "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty", "thirty", "forty", "fifty", "sixty",
    "seventy", "eighty", "ninety", "hundred",
];

#[derive(PartialEq)]
enum Kind {
    Day,
    Month,
    /// Times too: "3, I mean 4pm".
    Number,
    Name,
}

/// What kind of item `tok` is, if any. A capitalised word is a name unless it opens the sentence
/// or is "I"; a month must be capitalised, so "may" stays a verb.
fn kind(tok: &str, opens_sentence: bool) -> Option<Kind> {
    let w = bare(tok);
    let capital = tok.trim_start_matches(|c: char| !c.is_alphanumeric()).starts_with(|c: char| c.is_uppercase());
    if DAYS.contains(&w.as_str()) {
        Some(Kind::Day)
    } else if capital && MONTHS.contains(&w.as_str()) {
        Some(Kind::Month)
    } else if w.starts_with(|c: char| c.is_ascii_digit()) || NUMBER_WORDS.contains(&w.as_str()) {
        Some(Kind::Number)
    } else if capital && !opens_sentence && w != "i" && !w.starts_with("i'") && !w.starts_with("i\u{2019}") {
        Some(Kind::Name)
    } else {
        None
    }
}

/// How many tokens from `at` make up a marker, if one starts there. Only its last word may carry
/// a comma: "No." is an answer.
fn marker_len(tokens: &[String], at: usize) -> Option<usize> {
    MARKERS.iter().find_map(|m| {
        let said = tokens.get(at..at + m.len())?;
        let fits = said.iter().zip(m.iter()).enumerate().all(|(k, (tok, word))| {
            let tok = if k + 1 == m.len() { tok.strip_suffix(',').unwrap_or(tok) } else { tok.as_str() };
            tok.eq_ignore_ascii_case(word)
        });
        fits.then_some(m.len())
    })
}

/// "Tuesday, no, Wednesday" → "Wednesday": a marker between two items of the same kind keeps
/// only the second. The first must run on into the marker, so "Is it Tuesday? No, Wednesday."
/// stays an answer.
fn drop_self_corrections(text: &str) -> String {
    let mut tokens: Vec<String> = text.split(' ').filter(|t| !t.is_empty()).map(String::from).collect();
    let before = tokens.len();
    let mut i = 0;
    while i < tokens.len() {
        let x = tokens[i].strip_suffix(',').unwrap_or(&tokens[i]);
        let runs_on = x.ends_with(|c: char| c.is_alphanumeric() || c == '%');
        let opens = i == 0 || tokens[i - 1].ends_with(['.', '!', '?']);
        let y = marker_len(&tokens, i + 1).map(|n| i + 1 + n);
        match (runs_on, y) {
            (true, Some(y)) if y < tokens.len() && kind(&tokens[i], opens).is_some_and(|k| kind(&tokens[y], false) == Some(k)) => {
                // stay on i: "Tuesday, no, Wednesday, no, Thursday" goes again
                if i > 0 && passes_capital(Some(&tokens[i - 1]), &tokens[i]) {
                    tokens[y] = crate::lists::capitalise(&tokens[y], true);
                }
                tokens.drain(i..y);
            }
            _ => i += 1,
        }
    }
    // rebuilt only on a change, so spacing elsewhere is left as it was
    if tokens.len() == before { text.to_string() } else { tokens.join(" ") }
}

/// Helper verbs that open a question when flipped before their subject: "is there", "can you".
/// "had" is left out: "Had I known, ..." opens a statement far more often than a question.
const HELPERS: &[&str] = &[
    "is", "are", "was", "were", "am", "do", "does", "did", "can", "could", "will", "would", "should", "shall", "may",
    "might", "must", "have", "has", "isn't", "aren't", "wasn't", "weren't", "don't", "doesn't", "didn't", "can't",
    "couldn't", "won't", "wouldn't", "shouldn't", "haven't", "hasn't", "hadn't", "mustn't",
];
/// Subjects of a flipped helper. "do" and "have" take only people, so "Do it now." and
/// "Have a look." stay commands.
const PEOPLE: &[&str] = &["i", "you", "we", "they", "he", "she", "anyone", "anybody", "someone", "somebody", "everyone"];
const THINGS: &[&str] = &[
    "it", "there", "this", "that", "these", "those", "the", "a", "an", "my", "your", "our", "their", "his", "her", "its",
    "any", "anything", "something", "everything", "all",
];
const WH: &[&str] = &["what", "why", "how", "where", "when", "who"];
const WH_IS: &[&str] = &["what's", "why's", "how's", "where's", "when's", "who's"];
/// Words that lead into a question without changing it: "So, can you check it."
const LEADS: &[&str] = &["and", "but", "so", "okay", "ok", "also", "well", "hey", "then", "now"];

fn flipped(helper: &str, subject: &str) -> bool {
    HELPERS.contains(&helper)
        && (PEOPLE.contains(&subject) || (!matches!(helper, "do" | "have") && THINGS.contains(&subject)))
}

/// A sentence shaped like a question: a flipped helper or wh-word at the start ("Do we ship
/// today", "What do you think"), or a tag at the end ("..., right", "..., isn't it").
fn is_question(sentence: &str) -> bool {
    let words = |s: &str| s.split_whitespace().map(|t| bare(&t.replace('\u{2019}', "'"))).collect::<Vec<_>>();
    let all = words(sentence);
    let w: Vec<&str> = all.iter().map(String::as_str).skip_while(|w| LEADS.contains(w)).collect();
    let opens = match w.as_slice() {
        [first, ..] if WH_IS.contains(first) => true,
        [first, second, ..] if WH.contains(first) => HELPERS.contains(second),
        [first, second, ..] => flipped(first, second),
        _ => false,
    };
    let tagged = sentence.rsplit_once(',').is_some_and(|(_, tail)| match words(tail).as_slice() {
        [one] => one == "right" || one == "correct",
        [helper, subject] => flipped(helper, subject),
        _ => false,
    });
    opens || tagged
}

/// A question-shaped sentence ending in "." ends in "?" instead. A "." inside a word ("3.5",
/// "showah.co") is not a sentence end.
fn mark_questions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let at_end = chars.peek().is_none_or(|(_, c)| c.is_whitespace());
        if ch == '\n' || (matches!(ch, '.' | '!' | '?') && at_end) {
            let sentence = &text[start..i];
            let abbrev = ch == '.'
                && text[start..=i]
                    .split_whitespace()
                    .next_back()
                    .is_some_and(|tok| crate::lists::shortened(tok).is_some());
            if abbrev {
                continue;
            }
            out.push_str(sentence);
            // Don't turn the final dot of an ellipsis ("get...") into "..?"
            out.push(if ch == '.' && !sentence.ends_with('.') && is_question(sentence) { '?' } else { ch });
            start = i + ch.len_utf8();
        }
    }
    out.push_str(&text[start..]);
    out
}

/// Abbreviations whose trailing period never marks a sentence boundary.
const ABBREVS: &[&str] = &["mr", "mrs", "ms", "dr", "prof", "vs", "etc", "st", "eg", "ie", "e.g", "i.e", "no"];

/// Prepositions and subordinators that frequently open a trailing fragment split off by a brief pause
/// (e.g. "...more secure for now. As step one,", "...daylight is coming. With hope as you make...,").
const FRAGMENT_OPENERS: &[&str] = &[
    "as", "for", "with", "without", "in", "on", "at", "to", "from", "by", "of", "into", "onto", "through", "during",
    "including", "especially", "regarding", "like", "instead", "due", "per", "via", "after", "before", "until", "since",
    "between", "against", "about", "around", "across", "along", "among", "beyond", "within", "toward", "towards",
];

/// Auxiliaries/verbs that signal a finite clause rather than a verbless trailing fragment.
const FINITE_MARKERS: &[&str] = &[
    "is", "am", "are", "was", "were", "be", "been", "has", "have", "had", "do", "does", "did", "will", "would",
    "shall", "should", "can", "could", "may", "might", "must",
];

fn ends_single_sentence_mark(tok: &str) -> Option<char> {
    let last = tok.chars().next_back()?;
    if !matches!(last, '.' | '?' | '!') {
        return None;
    }
    if last == '.' {
        if tok.ends_with("..") {
            return None;
        }
        let stem = tok
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if ABBREVS.contains(&stem.as_str()) || crate::lists::initials(&stem) {
            return None;
        }
    }
    Some(last)
}

fn lower_first(tok: &str) -> String {
    let core = tok.trim_matches(|c: char| !c.is_alphanumeric());
    // Keep "I" and all-caps acronyms ("SQL", "BAJ") as cased.
    if core == "I" || (core.len() > 1 && core.chars().all(|c| !c.is_alphabetic() || c.is_uppercase())) {
        return tok.to_string();
    }
    let mut chars = tok.chars();
    match chars.next() {
        Some(c) if c.is_uppercase() => c.to_lowercase().chain(chars).collect(),
        _ => tok.to_string(),
    }
}

/// Mends obvious mid-sentence punctuation splits emitted by the speech model before `apply_punctuation`
/// and `tidy` run:
/// 1. A sentence-end mark (".", "?", "!") followed directly by a lowercase word ("orchestrator? to pick up",
///    "the app. as being"): drop the stray mark (moving "?" to the next sentence end).
/// 2. A trailing verbless prepositional/adverbial fragment split off at the end of an utterance
///    ("...for now. As step one,", "...daylight is coming. With hope as you make this journey,"): join it
///    back into one sentence.
/// 3. A stray trailing comma at the end of a multi-word dictation becomes a period.
///
/// With `files`, the names on screen in a code app, a lowercase file name can open a sentence ("The
/// build broke. main.rs has…").
fn mend_splits(text: &str, files: Option<&[String]>) -> String {
    let mut tokens: Vec<String> = text.split(' ').filter(|t| !t.is_empty()).map(String::from).collect();
    if tokens.len() < 2 {
        return text.to_string();
    }
    // Pass 1: sentence-end mark followed by a lowercase word.
    let mut carried_question = false;
    for i in 0..tokens.len() {
        let next_lower = tokens.get(i + 1).is_some_and(|n| n.starts_with(char::is_lowercase)) && !files.is_some_and(|names| crate::code_names::says_file(&tokens[i + 1..], names));
        if next_lower {
            if let Some(mark) = ends_single_sentence_mark(&tokens[i]) {
                tokens[i].pop();
                if mark == '?' {
                    carried_question = true;
                }
                continue;
            }
        }
        if carried_question {
            if let Some(mark) = ends_single_sentence_mark(&tokens[i]) {
                if mark == '.' {
                    tokens[i].pop();
                    tokens[i].push('?');
                }
                carried_question = false;
            }
        }
    }
    // Pass 2: trailing prepositional fragment split off by a premature period.
    if let Some(split_idx) = (0..tokens.len().saturating_sub(2)).rev().find(|&i| ends_single_sentence_mark(&tokens[i]) == Some('.')) {
        let prev_start = (0..split_idx).rev().find(|&j| ends_single_sentence_mark(&tokens[j]).is_some()).map_or(0, |j| j + 1);
        let prev_words = split_idx + 1 - prev_start;
        let tail = &tokens[split_idx + 1..];
        let opener = FRAGMENT_OPENERS.contains(&bare(&tail[0]).as_str());
        let no_later_break = tail[..tail.len() - 1].iter().all(|t| ends_single_sentence_mark(t).is_none());
        if prev_words >= 4 && tail.len() >= 2 && opener && no_later_break {
            let dangling_comma = tail.last().is_some_and(|t| t.ends_with(','));
            let has_internal_pause = tail[..tail.len() - 1].iter().any(|t| t.ends_with([',', ';', ':']));
            let ends_question_or_excl = tail.last().is_some_and(|t| t.ends_with(['?', '!']));
            let has_finite = tail.iter().any(|t| {
                let w = bare(&t.replace('\u{2019}', "'"));
                FINITE_MARKERS.contains(&w.as_str()) || t.contains(['\'', '\u{2019}'])
            });
            let short_verbless = tail.len() <= 5 && !has_internal_pause && !ends_question_or_excl && !has_finite;
            if dangling_comma || short_verbless {
                tokens[split_idx].pop();
                tokens[split_idx + 1] = lower_first(&tokens[split_idx + 1]);
            }
        }
    }
    // Pass 3: a dangling comma at the very end of a multi-word dictation becomes a period.
    if tokens.len() >= 5 {
        if let Some(last) = tokens.last_mut() {
            if last.ends_with(',') && last.len() > 1 {
                last.pop();
                last.push('.');
            }
        }
    }
    tokens.join(" ")
}

/// Lowercased token with STT punctuation stripped, so "New" / "line." match command words.
fn bare(tok: &str) -> String {
    tok.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase()
}

fn is_scratch_words(words: &[String]) -> bool {
    matches!(words, [verb, that] if (verb == "scratch" || verb == "delete") && that == "that")
}

/// The whole dictation is "scratch that" or "delete that": undo the one before it.
pub fn is_scratch(raw: &str, cfg: &Config) -> bool {
    let words: Vec<String> = strip_fillers(raw, &cfg.fillers).split_whitespace().map(bare).collect();
    cfg.spoken_commands && is_scratch_words(&words)
}

/// The dictation ends in "Scratch that.", so nothing of it is left to paste.
pub fn scratches_itself(raw: &str, cfg: &Config) -> bool {
    let s = strip_fillers(raw, &cfg.fillers);
    cfg.spoken_commands && !s.trim().is_empty() && drop_scratched(&s).is_empty()
}

/// The dictation opens with "Scratch that." and goes on, so the new text replaces the one before it.
pub fn opens_with_scratch(raw: &str, cfg: &Config) -> bool {
    let s = strip_fillers(raw, &cfg.fillers);
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let Some(end) = tokens.iter().position(|t| t.ends_with(['.', '!', '?'])) else { return false };
    let words: Vec<String> = tokens[..=end].iter().map(|t| bare(t)).collect();
    cfg.spoken_commands && is_scratch_words(&words) && end + 1 < tokens.len()
}

/// What follows the last "Scratch that." said as its own sentence; the text before it is dropped.
fn drop_scratched(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').filter(|t| !t.is_empty()).collect();
    let mut keep_from = 0;
    let mut start = 0;
    for (i, tok) in tokens.iter().enumerate() {
        if tok.ends_with(['.', '!', '?']) {
            let words: Vec<String> = tokens[start..=i].iter().map(|t| bare(t)).collect();
            if is_scratch_words(&words) {
                keep_from = i + 1;
            }
            start = i + 1;
        }
    }
    if start < tokens.len() {
        let words: Vec<String> = tokens[start..].iter().map(|t| bare(t)).collect();
        if is_scratch_words(&words) {
            keep_from = tokens.len();
        }
    }
    tokens[keep_from..].join(" ")
}

fn apply_commands(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let cur = bare(tokens[i]);
        // after "a", "an" or "the" it's the words: "add a new line", "the new paragraph"
        let article = out.last().is_some_and(|p| matches!(bare(p).as_str(), "a" | "an" | "the"));
        if cur == "new" && i + 1 < tokens.len() && !article {
            let next = bare(tokens[i + 1]);
            let brk = match next.as_str() {
                "line" => Some("\n"),
                "paragraph" => Some("\n\n"),
                _ => None,
            };
            if let Some(brk) = brk {
                // the model punctuates the command ("Thanks, New Line, Jeff."):
                // a comma left on the word before a break was a sentence end
                if let Some(prev) = out.last_mut() {
                    if prev.ends_with(',') {
                        prev.pop();
                        prev.push('.');
                    }
                }
                out.push(brk.to_string());
                i += 2;
                continue;
            }
        }
        out.push(tokens[i].to_string());
        i += 1;
    }
    let mut result = String::new();
    for (idx, tok) in out.iter().enumerate() {
        if idx == 0 || tok.starts_with('\n') || result.ends_with('\n') {
            result.push_str(tok);
        } else {
            result.push(' ');
            result.push_str(tok);
        }
    }
    result
}

fn tidy(text: &str, files: bool) -> String {
    // collapse runs of spaces, drop space before punctuation, capitalise sentence starts
    let mut s = text.split(' ').filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
    for p in [",", ".", "!", "?", ";", ":"] {
        s = s.replace(&format!(" {p}"), p);
    }
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    let mut prev = ' ';
    for (i, ch) in s.char_indices() {
        // a dot inside a word is not a sentence end: "showah.co", not "showah.Co"
        if cap && matches!(prev, '.' | '!' | '?') && !ch.is_whitespace() {
            cap = false;
        }
        // the model runs a currency sign onto the word before it: "costs$125"
        if matches!(ch, '$' | '€' | '£') && prev.is_alphanumeric() {
            out.push(' ');
        }
        if cap && ch.is_alphabetic() {
            // the model wrote it lowercase after "p.m." or "e.g.", whose full stop is their own
            let runs_on = !out.ends_with('\n') && out.split_whitespace().next_back().is_some_and(|t| crate::lists::shortened(t).is_some());
            if runs_on || (files && crate::code_names::opens_with_file(&s[i..])) {
                out.push(ch);
            } else {
                out.extend(ch.to_uppercase());
            }
            cap = false;
        } else {
            out.push(ch);
        }
        if matches!(ch, '.' | '!' | '?' | '\n') {
            cap = true;
        } else if !ch.is_whitespace() && !matches!(ch, '(' | '[' | '{' | '"' | '\u{201C}') {
            cap = false;
        }
        prev = ch;
    }
    out
}

/// Words a path or address does not run on from: "the path is slash users" → "is /users".
const NO_GLUE: &[&str] = &[
    "is", "are", "was", "it's", "at", "in", "to", "from", "into", "under", "on", "of", "and", "or", "called", "named", "type",
];

/// Spoken symbols: "showah dot co" → "showah.co", "open paren that close paren" → "(that)".
/// A symbol word after "a", "an" or "the" stays a word ("a dash of"). "literal dot" keeps the
/// word; "symbol dash" always gives the symbol. Email only takes "@" and a dot between two words.
fn apply_symbols(text: &str, symbols: &std::collections::BTreeMap<String, String>, profile: Profile) -> String {
    // a blank key in config.toml would match nowhere and everywhere
    let mut phrases: Vec<(Vec<&str>, &str)> = symbols
        .iter()
        .map(|(said, sym)| (said.split_whitespace().collect::<Vec<_>>(), sym.as_str()))
        .filter(|(words, _)| !words.is_empty())
        .collect();
    phrases.sort_by_key(|(words, _)| std::cmp::Reverse(words.len()));
    let tokens: Vec<&str> = text.split(' ').collect();
    // the phrase at `i`, with its length; only its last word may carry punctuation
    let phrase_at = |i: usize| {
        phrases.iter().find_map(|(words, sym)| {
            let toks = tokens.get(i..i + words.len())?;
            let fits = words.iter().zip(toks).enumerate().all(|(k, (w, t))| {
                bare(t).eq_ignore_ascii_case(w) && (k + 1 == words.len() || t.chars().all(char::is_alphanumeric))
            });
            fits.then_some((words.len(), *sym))
        })
    };
    // each piece with whether it joins the piece before and the piece after it
    let mut pieces: Vec<(String, bool, bool)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let lead = bare(tokens[i]);
        let plain_lead = !tokens[i].ends_with(|c: char| !c.is_alphanumeric());
        let forced = plain_lead && lead == "symbol" && phrase_at(i + 1).is_some();
        if plain_lead && lead == "literal" {
            if let Some((n, _)) = phrase_at(i + 1) {
                pieces.extend(tokens[i + 1..=i + n].iter().map(|t| (t.to_string(), false, false)));
                i += 1 + n;
                continue;
            }
        }
        let at = if forced { i + 1 } else { i };
        let Some((n, sym)) = phrase_at(at) else {
            pieces.push((tokens[i].to_string(), false, false));
            i += 1;
            continue;
        };
        let last = tokens[at + n - 1];
        let trail = &last[last.trim_end_matches(|c: char| !c.is_alphanumeric()).len()..];
        let prev = pieces.last().map(|(p, _, _)| p.as_str());
        let next = tokens.get(at + n).copied();
        // a comma before or after is a pause, so nothing joins across it
        let word_before = prev.is_some_and(|p| p.ends_with(|c: char| c.is_alphanumeric()));
        let left = word_before && !prev.is_some_and(|p| NO_GLUE.contains(&bare(p).as_str()));
        let right = trail.is_empty() && next.is_some();
        let (left, right) = match sym {
            "(" | "[" | "{" => (false, right),
            ")" | "]" | "}" => (word_before, false),
            "%" => (prev.is_some_and(|p| p.ends_with(|c: char| c.is_ascii_digit())), false),
            ":" => (word_before, right && next.is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit()))),
            _ => (left, right),
        };
        let article = prev.is_some_and(|p| matches!(bare(p).as_str(), "a" | "an" | "the"));
        let allowed = match profile {
            _ if forced => true,
            _ if article => false,
            Profile::Email => sym == "@" || (sym == "." && left && right),
            // a joiner needs something after it with no pause: "the hundred yard dash." stays
            _ => match sym {
                "(" | "[" | "{" | ")" | "]" | "}" => true,
                "%" | ":" => left,
                _ => right,
            },
        };
        if allowed {
            pieces.push((format!("{sym}{trail}"), left, right));
        } else {
            pieces.extend(tokens[at..at + n].iter().map(|t| (t.to_string(), false, false)));
        }
        i = at + n;
    }
    let mut out = String::with_capacity(text.len());
    for (k, (piece, left, _)) in pieces.iter().enumerate() {
        if k > 0 && !left && !pieces[k - 1].2 {
            out.push(' ');
        }
        out.push_str(piece);
    }
    out
}

/// The model writes numbers as digits but a spoken decimal as a word: "5 point 2" → "5.2".
/// Only between two numbers, so "the point 2 of us made" keeps its word.
fn join_decimals(text: &str) -> String {
    // ends in a digit, so a sentence-ending "5." doesn't take the next sentence's "Point 2"
    let number = |t: &str| t.ends_with(|c: char| c.is_ascii_digit()) && t.chars().all(|c| c.is_ascii_digit() || c == '.');
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let joins = out.last().is_some_and(|p| number(p))
            && tokens[i].eq_ignore_ascii_case("point")
            && tokens.get(i + 1).is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit()));
        if joins {
            let last = out.last_mut().expect("checked above");
            last.push('.');
            last.push_str(tokens[i + 1]);
            i += 2;
        } else {
            out.push(tokens[i].to_string());
            i += 1;
        }
    }
    out.join(" ")
}

/// A time the speech model wrote as bare digits comes out with a colon: "at 815, so" → "at 8:15, so",
/// "by 8.15." → "by 8:15.". Only after "at", "by", "around" and the like, and only where the number
/// ends a clause or "am", "pm", "tonight" and such come next, so "at 815 Main" and "by 250 people" stay.
fn join_clock(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    for (i, tok) in tokens.iter().enumerate() {
        let cue = out.last().is_some_and(|p| {
            p.ends_with(|c: char| c.is_alphabetic()) && matches!(bare(p).as_str(), "at" | "by" | "around" | "until" | "till" | "before" | "after")
        });
        out.push(cue.then(|| clock(tok, tokens.get(i + 1).copied())).flatten().unwrap_or_else(|| tok.to_string()));
    }
    out.join(" ")
}

/// "815" or "8.15" (with any punctuation after it) as "8:15", when what follows says it's a time.
fn clock(tok: &str, next: Option<&str>) -> Option<String> {
    let core = tok.trim_end_matches(['.', ',', ';', '!', '?']);
    let trail = &tok[core.len()..];
    let (h, m) = match core.split_once('.') {
        Some((h, m)) => (h, m),
        None if core.is_ascii() && (3..=4).contains(&core.len()) => core.split_at(core.len() - 2),
        None => return None,
    };
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if !digits(h) || h.len() > 2 || h.starts_with('0') || !digits(m) || m.len() != 2 {
        return None;
    }
    let (hour, min): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    let suffix = next.map(bare).is_some_and(|w| matches!(w.as_str(), "am" | "pm" | "a.m" | "p.m" | "o'clock"));
    let follows = next.map(bare).is_some_and(|w| {
        matches!(w.as_str(), "tonight" | "tomorrow" | "today" | "this" | "sharp" | "and" | "so" | "then" | "but" | "or")
    });
    // "at 800" is more likely a count than a time unless "am" or "pm" says so
    let round = core.len() > 2 && !core.contains('.') && min == 0 && !suffix;
    let ends = !trail.is_empty() || next.is_none();
    ((1..=12).contains(&hour) && min <= 59 && !round && (ends || suffix || follows)).then(|| format!("{hour}:{m}{trail}"))
}

const ONES: &[&str] = &[
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen",
    "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const ORDINALS: &[&str] = &[
    "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh", "twelfth",
    "thirteenth", "fourteenth", "fifteenth", "sixteenth", "seventeenth", "eighteenth", "nineteenth",
];
const TENS: &[&str] = &["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

/// 0 to 99 said as digits or words, and whether it was an ordinal: "29", "eleven", "twenty-nine", "22nd", "twenty-second".
fn number(w: &str) -> Option<(u32, bool)> {
    let unit = |w: &str| {
        let pos = |list: &[&str]| list.iter().position(|o| *o == w).map(|i| i as u32 + 1);
        pos(ONES).map(|n| (n, false)).or_else(|| pos(ORDINALS).map(|n| (n, true)))
    };
    let tens = |w: &str| TENS.iter().position(|t| *t == w).map(|i| i as u32 * 10 + 20);
    let digits = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    if !digits.is_empty() && digits.len() <= 2 && digits.chars().all(|c| c.is_ascii_digit()) {
        let suffix = &w[digits.len()..];
        let ordinal = matches!(suffix, "st" | "nd" | "rd" | "th");
        return (suffix.is_empty() || ordinal).then(|| digits.parse().ok().map(|n| (n, ordinal))).flatten();
    }
    match w.split_once('-') {
        Some((t, o)) => unit(o).filter(|(n, _)| *n < 10).and_then(|(n, ord)| Some((tens(t)? + n, ord))),
        None => unit(w).or_else(|| tens(w).map(|n| (n, false))).or(match w {
            "twentieth" => Some((20, true)),
            "thirtieth" => Some((30, true)),
            _ => None,
        }),
    }
}

/// The number starting at token i, with how many tokens it takes: "twenty-two", "twenty two", "twenty 2".
fn number_at(tokens: &[&str], i: usize) -> Option<(u32, bool, usize)> {
    let t = tokens.get(i)?;
    let (n, ord) = number(&bare(t))?;
    let plain = t.chars().all(char::is_alphanumeric);
    let ones = tokens.get(i + 1).filter(|_| plain && !ord && n >= 20 && n % 10 == 0 && !t.contains(|c: char| c.is_ascii_digit()));
    match ones.and_then(|o| number(&bare(o))) {
        Some((o, ord)) if (1..10).contains(&o) => Some((n + o, ord, 2)),
        _ => Some((n, ord, 1)),
    }
}

/// A month and day or an hour and minute the speech model wrote as words come out as digits:
/// "on eleven twenty-nine" → "on 11/29", "at three thirty" → "at 3:30". The words around the pair
/// pick which: "on", "the … date", a year or an ordinal mean a date; "at", "by", "pm" or "o'clock"
/// mean a time. With no such word, each number is written on its own.
fn join_dates(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let plain = |t: &str| !t.is_empty() && t.chars().all(char::is_alphanumeric);
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if let Some(done) = date_or_time(&tokens, i, &out).filter(|_| plain(tokens[i])) {
            out.push(done.0);
            i += done.1;
            continue;
        }
        out.push(tokens[i].to_string());
        i += 1;
    }
    out.join(" ")
}

/// The pair starting at token i written as digits, with how many tokens it took.
fn date_or_time(tokens: &[&str], i: usize, out: &[String]) -> Option<(String, usize)> {
    let (lead, lead_ord, 1) = number_at(tokens, i)? else { return None };
    if lead_ord || !(1..=12).contains(&lead) {
        return None;
    }
    let oh = tokens.get(i + 1).is_some_and(|t| t.eq_ignore_ascii_case("oh"));
    let second_idx = i + 1 + oh as usize;
    if tokens.get(second_idx).is_none_or(|t| t.starts_with(|c: char| !c.is_alphanumeric())) {
        return None;
    }
    let (second, ord, n) = number_at(tokens, second_idx)?;
    // "one second" is a moment, not January 2nd
    if ord && second < 10 {
        return None;
    }
    let n = n + oh as usize;
    // the end of what is taken so far, and any punctuation after it
    let ends = |taken: usize| {
        let last = tokens[i + taken];
        let trail = &last[last.trim_end_matches(|c: char| !c.is_alphanumeric()).len()..];
        (trail, tokens.get(i + 1 + taken).filter(|_| trail.is_empty()).map(|t| bare(t)))
    };
    let (trail, next) = ends(n);
    // "eleven twenty-two twenty twenty-six" or "11 22 2026"
    let year = next.as_deref().and_then(|w| {
        if w.len() == 4 && w.starts_with("20") && w.chars().all(|c| c.is_ascii_digit()) {
            return Some((w.to_string(), 1));
        }
        let (y, yord, yn) = number_at(tokens, i + 1 + n + 1)
            .filter(|_| w == "twenty" && tokens.get(i + 1 + n).is_some_and(|t| t.chars().all(char::is_alphanumeric)))?;
        (!yord && y >= 10).then(|| (format!("20{y}"), yn + 1))
    });
    let (dtrail, dnext) = year.as_ref().map_or((trail, next.clone()), |(_, yn)| ends(n + yn));
    let word = |o: &Option<String>, list: &[&str]| o.as_deref().is_some_and(|w| list.contains(&w));
    let prev = out.last().map(|p| bare(p));
    let prev2 = out.len().checked_sub(2).map(|k| bare(&out[k]));
    let before = |list: &[&str]| word(&prev, list) || (prev.as_deref() == Some("the") && word(&prev2, list));
    let after_to_noon =
        word(&next, &["to", "until", "till"]) && tokens.get(i + 2 + n).is_some_and(|t| matches!(bare(t).as_str(), "noon" | "midnight"));

    let days = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][lead as usize - 1];
    let date_ok = !oh && (1..=days).contains(&second);
    let time_ok = !ord && second <= 59 && (second >= 10 || oh);
    let date = || {
        let y = year.as_ref().map_or(String::new(), |(y, _)| format!("/{y}"));
        (format!("{lead}/{second}{y}{dtrail}"), 1 + n + year.as_ref().map_or(0, |(_, yn)| *yn))
    };
    let time = || (format!("{lead}:{second:02}{trail}"), 1 + n);
    // "on one two three" is a count
    let counting = year.is_none() && dnext.as_deref().is_some_and(|w| number(w).is_some());
    if counting && !word(&next, &["am", "pm", "a.m", "p.m"]) {
        return None;
    }

    if oh || word(&next, &["am", "pm", "a.m", "p.m", "o'clock", "time"]) || after_to_noon {
        return time_ok.then(time);
    }
    if ord || year.is_some() || word(&dnext, &["date", "dates", "dated", "deadline"]) || before(&["on", "due", "dated", "since", "through"])
        || (prev.as_deref() == Some("the") && before(&["from", "until", "till", "by", "before", "after"]))
    {
        return if date_ok { Some(date()) } else { time_ok.then(time) };
    }
    if before(&["at", "around", "by", "until", "till", "before", "after"]) {
        return if time_ok { Some(time()) } else { date_ok.then(date) };
    }
    // no word to go by: words_to_digits writes each number on its own
    None
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// one to nineteen, or a one- or two-digit number
    Unit,
    /// twenty, thirty, ... with no ones yet
    Tens,
    /// twenty-seven, or twenty and then seven
    TensUnit,
    Hundred,
    /// thousand, million, billion
    Scale,
}

/// One cardinal said in words, possibly with digits mixed in: "twenty 7", "two hundred and five".
struct Run {
    /// tokens taken
    len: usize,
    value: u64,
    /// "five million" stays "5 million"
    big: Option<&'static str>,
    ordinal: bool,
    /// a single word under ten, as said
    small_word: bool,
    trail: String,
}

/// The cardinal or ordinal starting at token i, said as words or mixed with digits.
fn number_run(tokens: &[&str], i: usize) -> Option<Run> {
    // "a hundred and fifty" is 150, but "a hundred reasons" keeps its words
    if matches!(*tokens.get(i)?, "a" | "A") && tokens.get(i + 1).is_some_and(|t| matches!(*t, "hundred" | "thousand")) {
        let run = number_run_from(tokens, i + 1, 1, Some(Part::Unit))?;
        return (run.len > 1).then(|| Run { len: run.len + 1, small_word: false, ..run });
    }
    number_run_from(tokens, i, 0, None)
}

fn number_run_from(tokens: &[&str], i: usize, start: u64, start_part: Option<Part>) -> Option<Run> {
    let mut total = 0u64;
    let mut current = start;
    let mut last: Option<Part> = start_part;
    let mut big = None;
    let mut last_scale = 0u64;
    let mut ordinal = false;
    let mut words = start as usize;
    let mut k = i;
    let mut trail = String::new();
    while let Some(t) = tokens.get(k) {
        if t.starts_with(|c: char| !c.is_alphanumeric()) {
            break;
        }
        let w = bare(t);
        let is_digits = w.chars().all(|c| c.is_ascii_digit());
        let (part, v, ord) = match w.as_str() {
            "hundred" => (Part::Hundred, 100, false),
            "thousand" => (Part::Scale, 1_000, false),
            "million" => (Part::Scale, 1_000_000, false),
            "billion" => (Part::Scale, 1_000_000_000, false),
            "and" if matches!(last, Some(Part::Hundred | Part::Scale))
                && tokens.get(k + 1).is_some_and(|n| !n.starts_with(|c: char| !c.is_alphanumeric()) && number(&bare(n)).is_some_and(|(v, o)| v > 0 && !o))
                && !t.ends_with(|c: char| !c.is_alphanumeric()) =>
            {
                k += 1;
                continue;
            }
            _ if is_digits && !w.is_empty() && w.len() <= 2 => (Part::Unit, w.parse().unwrap_or(0), false),
            "zero" => (Part::Unit, 0, false),
            _ => {
                let Some((v, ord)) = number(&w) else { break };
                let part = match (w.contains('-'), v) {
                    (true, _) => Part::TensUnit,
                    (false, v) if v >= 20 && v % 10 == 0 && !ord => Part::Tens,
                    (false, v) if v >= 20 => Part::TensUnit,
                    _ => Part::Unit,
                };
                (part, v as u64, ord)
            }
        };
        // whether this token carries on the number said so far
        let fits = match (last, part) {
            (None, Part::Hundred | Part::Scale) => false,
            (None, _) => true,
            // "a thirty second clip" is a length of time
            (Some(Part::Tens), Part::Unit) => (1..10).contains(&v) && w != "second",
            (Some(Part::Hundred | Part::Scale), Part::Unit | Part::Tens | Part::TensUnit) => v > 0,
            (Some(Part::Unit | Part::Tens | Part::TensUnit), Part::Hundred) => (1..100).contains(&current),
            // "two million three thousand", never "three thousand two million"
            (Some(Part::Unit | Part::Tens | Part::TensUnit | Part::Hundred), Part::Scale) => current > 0 && (last_scale == 0 || v < last_scale),
            _ => false,
        };
        if !fits {
            break;
        }
        let tail = &t[t.trim_end_matches(|c: char| !c.is_alphanumeric()).len()..];
        match part {
            Part::Hundred => current *= 100,
            Part::Scale => {
                last_scale = v;
                if v >= 1_000_000 && total == 0 && current < 1000 && (!tail.is_empty() || tokens.get(k + 1).is_none_or(|n| number(&bare(n)).is_none())) {
                    big = Some(if v == 1_000_000 { "million" } else { "billion" });
                } else {
                    total += current * v;
                    current = 0;
                }
            }
            _ => current += v,
        }
        if !is_digits {
            words += 1;
        }
        last = Some(if part == Part::Unit && last == Some(Part::Tens) { Part::TensUnit } else { part });
        k += 1;
        if ord || big.is_some() || !tail.is_empty() {
            ordinal = ord;
            trail = tail.to_string();
            break;
        }
    }
    // "twenty five-year-old" stays words
    if last == Some(Part::Tens)
        && tokens.get(k).is_some_and(|t| t.split_once('-').is_some_and(|(u, _)| number(&u.to_ascii_lowercase()).is_some_and(|(v, _)| v < 10)))
    {
        return None;
    }
    let len = k - i;
    if len == 0 || words == 0 || matches!(last, Some(Part::Hundred | Part::Scale)) && total + current == 0 {
        return None;
    }
    let value = total + current;
    Some(Run { len, value, big, ordinal, small_word: len == 1 && value < 10, trail })
}

fn with_suffix(n: u64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Words a "1" after "every" or "no" counts, so it stays a digit: "every 1 hour".
const COUNTED: &[&str] = &[
    "minute", "minutes", "hour", "hours", "day", "days", "week", "weeks", "month", "months", "year", "years", "second", "seconds",
    "time", "times", "percent", "or", "to",
];

/// Determiners and adjectives after which a bare digit "1" is the pronoun "one" ("this 1" -> "this one").
const PRONOUN_BEFORE_ONE: &[&str] = &[
    "this", "that", "which", "another", "either", "neither", "such", "only", "other", "same", "new", "good", "bad", "old", "big",
    "small", "right", "wrong", "last", "next", "first", "best", "real", "main", "whole", "single",
];

/// Nouns after which "one" is a label/identifier and should be a digit when `small_numbers_as_digits` is on
/// ("step 1", "part 1", "wave 1", "number 1").
const LABEL_BEFORE_ONE: &[&str] = &[
    "step", "part", "phase", "wave", "number", "no", "option", "item", "point", "level", "tier", "stage", "version", "v",
    "chapter", "section", "page", "line", "row", "column", "col", "day", "week", "month", "year", "round", "sprint", "release",
    "build", "priority", "p", "rule", "case", "issue", "ticket", "task", "test", "check", "tab", "slot", "group", "type",
    "class", "grade", "track", "node", "port", "box", "room", "floor", "gate", "lane", "model", "plan", "list", "attempt", "pass",
];

/// Units after "one" that signal a numeric quantity when `small_numbers_as_digits` is on ("1 year", "1 hour").
const UNITS_AFTER_ONE: &[&str] = &[
    "second", "seconds", "minute", "minutes", "hour", "hours", "day", "days", "week", "weeks", "month", "months", "year", "years",
    "percent", "dollar", "dollars", "cent", "cents", "mile", "miles", "foot", "feet", "inch", "inches", "meter", "meters",
    "km", "lb", "lbs", "kg", "oz", "gb", "mb", "kb", "tb", "ms", "px", "hz", "bit", "bits", "byte", "bytes", "k", "m", "b",
];

/// The model sometimes writes "everyone" as "every 1" or pronouns as "this 1" / "1 of the":
/// restore "one" (or compound "everyone", "anyone", "someone") where context is clearly pronominal.
fn join_pronouns(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let (tok, one) = (tokens[i], tokens.get(i + 1).copied().unwrap_or(""));
        let det = tok.to_lowercase();
        let trail = one.trim_start_matches('1');
        let bare_one = one.starts_with('1') && one.len() - trail.len() == 1 && trail.chars().all(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'));
        let next = if trail.is_empty() { tokens.get(i + 2).map(|t| bare(t)) } else { None };
        let counted = next.as_deref().is_some_and(|n| COUNTED.contains(&n) || n.starts_with(|c: char| c.is_ascii_digit()));
        if matches!(det.as_str(), "every" | "any" | "some" | "no") && bare_one && !counted {
            let joined = det != "no" && next.as_deref() != Some("of");
            out.push(format!("{tok}{}{trail}", if joined { "one" } else { " one" }));
            i += 2;
            continue;
        }
        // Standalone bare "1" in unmistakable pronoun/idiom position ("this 1", "1 of the", "1 at a time")
        let cur_trail = tok.trim_start_matches('1');
        let cur_bare_one = tok.starts_with('1') && tok.len() - cur_trail.len() == 1 && cur_trail.chars().all(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'));
        if cur_bare_one {
            let prev_tok = out.last().map(String::as_str);
            let prev_runs_on = prev_tok.is_some_and(|p| !p.ends_with(['.', ',', ';', ':', '!', '?']));
            let prev_w = prev_tok.filter(|_| prev_runs_on).map(bare);
            let after1 = if cur_trail.is_empty() { tokens.get(i + 1).map(|t| bare(t)) } else { None };
            let after2 = if cur_trail.is_empty() { tokens.get(i + 2).map(|t| bare(t)) } else { None };
            let after3 = if cur_trail.is_empty() { tokens.get(i + 3).map(|t| bare(t)) } else { None };
            let is_counted = after1.as_deref().is_some_and(|n| COUNTED.contains(&n) || n.starts_with(|c: char| c.is_ascii_digit()));
            let after_pronoun = prev_w.as_deref().is_some_and(|p| PRONOUN_BEFORE_ONE.contains(&p)) && !is_counted;
            let one_of = after1.as_deref() == Some("of") && prev_w.as_deref().is_none_or(|p| !LABEL_BEFORE_ONE.contains(&p));
            let one_at_a_time = after1.as_deref() == Some("at") && after2.as_deref() == Some("a") && after3.as_deref() == Some("time");
            let one_continuous = after1.as_deref() == Some("continuous");
            if after_pronoun || one_of || one_at_a_time || one_continuous {
                out.push(format!("one{cur_trail}"));
                i += 1;
                continue;
            }
        }
        out.push(tok.to_string());
        i += 1;
    }
    out.join(" ")
}

/// "Q 3" or "Q three" → "Q3". First, so "Q 3 twenty twenty 7" is not read as March 20th.
fn join_quarters(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let quarter = matches!(tokens[i], "Q" | "q")
            .then(|| tokens.get(i + 1))
            .flatten()
            .filter(|t| !t.starts_with(|c: char| !c.is_alphanumeric()))
            .and_then(|t| number(&bare(t)).filter(|(n, ord)| (1..=4).contains(n) && !ord).map(|(n, _)| (n, t)));
        if let Some((n, t)) = quarter {
            let trail = &t[t.trim_end_matches(|c: char| !c.is_alphanumeric()).len()..];
            out.push(format!("Q{n}{trail}"));
            i += 2;
            continue;
        }
        out.push(tokens[i].to_string());
        i += 1;
    }
    out.join(" ")
}

/// True when spoken "one" sits in a clearly numeric context (label, measurement unit, or numeric
/// list/range) and should become "1" when `small_numbers_as_digits` is enabled.
fn one_wants_digit(tokens: &[&str], out: &[String], i: usize, run_len: usize, trail: &str) -> bool {
    let prev_tok = out.last().map(String::as_str);
    let prev_runs_on = prev_tok.is_some_and(|p| !p.ends_with(['.', ',', ';', ':', '!', '?']));
    let prev = prev_tok.filter(|_| prev_runs_on).map(bare);
    let next = tokens.get(i + run_len).filter(|_| trail.is_empty()).map(|t| bare(t));
    let next2 = tokens.get(i + run_len + 1).filter(|_| trail.is_empty()).map(|t| bare(t));

    // "step 1", "part 1:", "wave 1", "number 1"
    if prev.as_deref().is_some_and(|p| LABEL_BEFORE_ONE.contains(&p)) {
        return true;
    }
    // "1 year", "1 hour" (but keep idiom "give me one second")
    if let Some(n) = next.as_deref() {
        if UNITS_AFTER_ONE.contains(&n) {
            if n == "second" && prev.as_deref().is_some_and(|p| matches!(p, "me" | "just" | "wait" | "hold")) {
                return false;
            }
            return true;
        }
    }
    // Numeric coordination/range: "1 and 2", "1 or 2", "1 to 3", "1, 2"
    let is_num = |w: &str| number(w).is_some() || (!w.is_empty() && w.chars().all(|c| c.is_ascii_digit()));
    if next.as_deref().is_some_and(|n| matches!(n, "and" | "or" | "to" | "through" | "thru"))
        && next2.as_deref().is_some_and(is_num)
    {
        return true;
    }
    if trail == "," && tokens.get(i + run_len).is_some_and(|t| is_num(&bare(t))) {
        return true;
    }
    if prev.as_deref().is_some_and(|p| matches!(p, "plus" | "minus" | "times" | "equals")) {
        return true;
    }
    false
}

fn decimal_digit(token: &str) -> Option<char> {
    let word = token.trim_end_matches(|c: char| !c.is_alphanumeric());
    if word.len() == 1 {
        return word.chars().next().filter(char::is_ascii_digit);
    }
    if word.eq_ignore_ascii_case("zero") {
        return Some('0');
    }
    ONES[..9].iter().position(|w| word.eq_ignore_ascii_case(w)).map(|i| char::from(b'1' + i as u8))
}

/// "three sixty" → 360, "one fifty eight" → 158: a number from 1 to 9 and then its tens, with how
/// many tokens they take and the punctuation after. Not a count of something ("two twenty minute
/// calls"), a label's number ("phase two"), or what is more likely a time ("three thirty").
fn short_hundreds(tokens: &[&str], out: &[String], i: usize) -> Option<(u64, usize, String)> {
    let lead = number_run(tokens, i).filter(|r| r.small_word && !r.ordinal && r.value > 0 && r.trail.is_empty())?;
    let rest = number_run(tokens, i + 1).filter(|r| (20..100).contains(&r.value) && !r.ordinal && r.big.is_none() && r.len <= 2)?;
    if matches!(rest.value, 30 | 45) || !tokens[i + 1].starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let prev = out.last().map(|p| bare(p)).unwrap_or_default();
    let prev = prev.as_str();
    if number(prev).is_some()
        || LABEL_BEFORE_ONE.contains(&prev)
        || matches!(prev, "you" | "us" | "these" | "those" | "point")
        || lead.value == 1 && (prev == "the" || PRONOUN_BEFORE_ONE.contains(&prev))
    {
        return None;
    }
    let next = tokens.get(i + 1 + rest.len).filter(|_| rest.trail.is_empty()).map(|t| bare(t)).unwrap_or_default();
    let counts = |w: &str| UNITS_AFTER_ONE.contains(&w) || COUNTED.contains(&w) || matches!(w, "page" | "person" | "point") || number(w).is_some();
    // "two fifty K" is an amount
    (next == "k" || !counts(&next)).then(|| (lead.value * 100 + rest.value, 1 + rest.len, rest.trail))
}

/// "you two", "the two of us": people, never "you 2".
fn counts_people(tokens: &[&str], out: &[String], i: usize) -> bool {
    let after = |k: usize| tokens.get(i + k).map(|t| bare(t)).unwrap_or_default();
    matches!(bare(tokens[i]).as_str(), "two" | "three" | "four")
        && (out.last().is_some_and(|p| p.eq_ignore_ascii_case("you")) || after(1) == "of" && matches!(after(2).as_str(), "you" | "us"))
}

/// Numbers the speech model wrote as words come out as digits: "twenty twenty 7" → "2027",
/// "two hundred and fifty" → "250", "twenty-first" → "21st". A single word under
/// ten stays a word ("one thing", "the second time") unless a digit is needed ("five percent",
/// "five point two"), or `small_digits` is on (where 2–9 become digits and "one" becomes "1" in
/// numeric/label contexts while staying "one" as a pronoun or prose determiner).
fn words_to_digits(text: &str, small_digits: bool) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let after_point = out.last().is_some_and(|p| p.eq_ignore_ascii_case("point"))
            && out.len() >= 2
            && out[out.len() - 2].ends_with(|c: char| c.is_ascii_digit())
            && out[out.len() - 2].chars().all(|c| c.is_ascii_digit() || c == '.');
        // "point two five": each digit after the point, as one number
        if after_point {
            let mut frac = String::new();
            while let Some(t) = tokens.get(i) {
                let Some(digit) = decimal_digit(t) else { break };
                frac.push(digit);
                i += 1;
                let trail = &t[t.trim_end_matches(|c: char| !c.is_alphanumeric()).len()..];
                if !trail.is_empty() {
                    frac.push_str(trail);
                    break;
                }
            }
            if !frac.is_empty() {
                out.push(frac);
                continue;
            }
        }
        if let Some((value, len, trail)) = short_hundreds(&tokens, &out, i) {
            out.push(format!("{value}{trail}"));
            i += len;
            continue;
        }
        let Some(run) = number_run(&tokens, i) else {
            out.push(tokens[i].to_string());
            i += 1;
            continue;
        };
        let next = tokens.get(i + run.len).filter(|_| run.trail.is_empty()).map(|t| bare(t));
        // "twenty twenty-seven", "nineteen ninety nine": a year said in pairs
        let year = (run.trail.is_empty() && run.big.is_none() && !run.ordinal && run.len <= 1 && matches!(run.value, 19 | 20))
            .then(|| number_run(&tokens, i + run.len))
            .flatten()
            .filter(|y| (10..100).contains(&y.value) && !y.ordinal && y.big.is_none() && y.len <= 2);
        if let Some(y) = year {
            out.push(format!("{}{}{}", run.value, y.value, y.trail));
            i += run.len + y.len;
            continue;
        }
        // "five percent", "five point two"; not "one point I want to make"
        let needs_digit = next.as_deref() == Some("percent")
            || next.as_deref() == Some("point") && tokens.get(i + run.len + 1).is_some_and(|t| decimal_digit(t).is_some());
        let small_as_digit = small_digits
            && !counts_people(&tokens, &out, i)
            && !run.ordinal
            && ((2..=9).contains(&run.value) || (run.value == 1 && one_wants_digit(&tokens, &out, i, run.len, &run.trail)));
        if run.small_word && !needs_digit && !small_as_digit {
            out.push(tokens[i].to_string());
            i += 1;
            continue;
        }
        let digits = match (run.big, run.ordinal) {
            (Some(b), _) => format!("{} {b}", run.value),
            (None, true) => with_suffix(run.value),
            (None, false) => run.value.to_string(),
        };
        out.push(format!("{digits}{}", run.trail));
        i += run.len;
    }
    out.join(" ")
}

/// Spoken punctuation. No "period": it is too common a word ("the trial period ends").
const PUNCTUATION: &[(&[&str], &str)] = &[
    (&["comma"], ","),
    (&["semicolon"], ";"),
    (&["full", "stop"], "."),
    (&["question", "mark"], "?"),
    (&["exclamation", "point"], "!"),
    (&["exclamation", "mark"], "!"),
];

/// "Hi comma Sarah" → "Hi, Sarah". The model often punctuates the word as well ("Hi, comma,
/// Sarah"), so the mark replaces whatever ends the word before and drops what ends its own.
/// After "a", "an" or "the" it stays a word ("add a comma"), as it does after "literal".
fn apply_punctuation(text: &str) -> String {
    let tokens: Vec<&str> = text.split(' ').collect();
    // the phrase at `i`, with its length; only its last word may carry punctuation
    let phrase_at = |i: usize| {
        PUNCTUATION.iter().find_map(|(words, mark)| {
            let toks = tokens.get(i..i + words.len())?;
            let fits = words
                .iter()
                .zip(toks)
                .enumerate()
                .all(|(k, (w, t))| bare(t) == *w && (k + 1 == words.len() || t.chars().all(char::is_alphanumeric)));
            fits.then_some((words.len(), *mark))
        })
    };
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut opens = false;
    let mut i = 0;
    while i < tokens.len() {
        if !tokens[i].ends_with(|c: char| !c.is_alphanumeric()) && bare(tokens[i]) == "literal" {
            if let Some((n, _)) = phrase_at(i + 1) {
                out.extend(tokens[i + 1..=i + n].iter().map(|t| t.to_string()));
                i += 1 + n;
                continue;
            }
        }
        let prev = out.last_mut().filter(|p| !matches!(bare(p).as_str(), "" | "a" | "an" | "the"));
        if let (Some(prev), Some((n, mark))) = (prev, phrase_at(i)) {
            prev.truncate(prev.trim_end_matches([',', '.', ';', ':', '!', '?']).len());
            prev.push_str(mark);
            // said, so it ends the sentence even after "p.m"
            opens = crate::lists::shortened(prev).is_some();
            i += n;
            continue;
        }
        out.push(if opens { crate::lists::capitalise(tokens[i], true) } else { tokens[i].to_string() });
        opens = false;
        i += 1;
    }
    out.join(" ")
}

pub fn clean(text: &str, dict: &Dictionary, snippets: &Snippets, cfg: &Config, profile: Profile) -> String {
    clean_with_screen(text, dict, snippets, cfg, profile, dict.screen_words(), &[])
}

/// Borrow this recording's screen names without copying the user's entire dictionary.
/// `code_names` are the file names on screen, for `Profile::Code`.
pub fn clean_with_screen(text: &str, dict: &Dictionary, snippets: &Snippets, cfg: &Config, profile: Profile, screen: &[String], code_names: &[String]) -> String {
    // before strip_fillers, so a sentence-opening filler ("I think. Uh set a reminder.") doesn't
    // leave a lowercase word after "." that looks like a mid-sentence split, and before
    // apply_punctuation so an explicit "full stop" keeps its sentence break
    // file names keep their case only where code is written: "node.js is fast" is prose elsewhere
    let files = profile == Profile::Code;
    let mut s = mend_splits(text, files.then_some(code_names));
    s = strip_fillers(&s, &cfg.fillers);
    if cfg.spoken_commands {
        s = drop_scratched(&s);
    }
    // after the fillers, so "the, um, the" is seen as a repeat
    if cfg.drop_stutters {
        // the cut-off sounds first: "can d can" is a repeat once the "d" is gone
        s = drop_restarts(&drop_stutters(&drop_cut_offs(&s, dict, snippets, cfg), dict));
    }
    if cfg.self_corrections {
        s = drop_self_corrections(&s);
    }
    // before the dictionary so phonetic matching cannot rewrite trigger words
    let (mut s, expansions) = snippets.mark(&s);
    if cfg.spoken_commands {
        s = apply_punctuation(&s);
    }
    // before the dictionary too, so a sound-alike term cannot take "dot" or "dash"
    s = apply_symbols(
        &join_clock(&join_decimals(&join_pronouns(&words_to_digits(&join_dates(&join_quarters(&s)), cfg.small_numbers_as_digits)))),
        &cfg.symbols,
        profile,
    );
    s = dict.apply_with_screen(&s, screen);
    // after the dictionary, so a swap there ("claude" → "cloud") can't overrule the context
    s = crate::homophones::apply(&s);
    if cfg.spoken_commands {
        s = apply_commands(&s);
    }
    let s = mark_questions(&tidy(&s, files));
    // trim spaces only: a leading/trailing "new line" command is deliberate
    let s = s.trim_matches(' ');
    // before the snippets come back, so their text is never reshaped or read as a name
    let s = match profile {
        Profile::Email => crate::email::format(s),
        _ => s.to_string(),
    };
    // after the email's sign-off has its own lines, so it isn't part of the last item
    let s = if cfg.spoken_lists { crate::lists::format(&s, files) } else { s };
    let s = crate::shape::apply(&s, profile, code_names);
    crate::snippets::restore(&s, &expansions)
}

/// `text` with a leading space when it would otherwise run on from `before`, the character
/// already in front of the insertion point: back-to-back dictations read "now.Where's" without it.
pub fn spaced_after(before: Option<char>, text: &str) -> String {
    let joins = |c: char| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '\u{201C}' | '\u{2018}' | '/' | '-');
    let attaches = |c: char| c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}');
    match (before, text.chars().next()) {
        (Some(b), Some(t)) if !joins(b) && !attaches(t) => format!(" {text}"),
        _ => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;
    use crate::dictionary::{Dictionary, Term};
    use crate::snippets::{Snippet, Snippets};
    use crate::context::Profile;

    /// The existing tests run as `Plain`: its output must stay what it was before profiles.
    fn clean(text: &str, dict: &Dictionary, snippets: &Snippets, cfg: &Config) -> String {
        super::clean(text, dict, snippets, cfg, Profile::Plain)
    }

    /// No dictionary terms, so sound-alike matching cannot touch the words under test.
    fn bare_env() -> (Dictionary, Config) {
        (Dictionary::from_terms(vec![]), Config::default())
    }

    #[test]
    fn borrowed_names_are_used_for_one_dictation_only() {
        let (d, c) = bare_env();
        let snippets = Snippets::default();
        let screen = vec!["Vanaja".into()];
        let said = "Thanks benaja, talk soon.";
        assert_eq!(super::clean_with_screen(said, &d, &snippets, &c, Profile::Plain, &screen, &[]), "Thanks Vanaja, talk soon.");
        assert_eq!(clean(said, &d, &snippets, &c), said);
    }

    #[test]
    fn fillers_leave_nothing_to_paste_but_newlines_survive() {
        let (d, c) = bare_env();
        let snippets = Snippets::default();
        assert_eq!(clean("Um, uh.", &d, &snippets, &c), "");
        assert_eq!(clean("New line.", &d, &snippets, &c), "\n");
    }

    /// Spoken lists as Parakeet wrote them, through the whole pipeline.
    #[test]
    fn lists_and_app_shaping_survive_the_whole_pipeline() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        assert_eq!(
            super::clean("Hi Sarah, here is what I need. Number 1: the invoice. Number 2: the signed contract. Thanks, Jeff.", &d, &none, &c, Profile::Email),
            "Hi Sarah,\n\nHere is what I need:\n1. The invoice\n2. The signed contract\n\nThanks,\nJeff"
        );
        let said = "Three things. One, the build is broken. Two, the tests are slow. Three, nobody owns the deploy.";
        for small_numbers_as_digits in [false, true] {
            let c = Config { small_numbers_as_digits, ..c.clone() };
            let got = clean(said, &d, &none, &c);
            assert!(got.ends_with(" things:\n1. The build is broken\n2. The tests are slow\n3. Nobody owns the deploy"), "{got}");
        }
        assert_eq!(clean(said, &d, &none, &Config { spoken_lists: false, ..c.clone() }), said);
        assert_eq!(super::clean("Um, sounds good.", &d, &none, &c, Profile::Chat), "Sounds good");
        let names = crate::code_names::find("src/TodoList.tsx  small_numbers_as_digits");
        assert_eq!(
            super::clean_with_screen("Open to do list dot tsx and turn on small numbers as digits.", &d, &none, &c, Profile::Code, &[], &names),
            "Open TodoList.tsx and turn on small numbers as digits."
        );
    }

    /// Jeff in T3 Code, 2026-12-21: said "user profile dot rs", got "Userprofile.rs".
    #[test]
    fn jeffs_user_profile_dot_rs_comes_out_right() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        let profile = crate::context::classify("com.t3tools.t3code", "", &c);
        let names = crate::code_names::find("Edit src/user_profile.rs next.");
        for heard in ["userprofile.rs", "User profile dot rs."] {
            let got = super::clean_with_screen(heard, &d, &none, &c, profile, &[], &names);
            assert_eq!(got.trim_end_matches('.'), "user_profile.rs", "{heard}");
        }
        assert_eq!(super::clean("userprofile.rs", &d, &none, &c, profile), "userprofile.rs", "not on screen");
        // his second try: the message on screen spelled it two ways, and "User profile.rs" was pasted
        let names = crate::code_names::find("I've put `user_profile.rs` in this message. Say \"user profile dot rs\". You should get `user_profile.rs`. If you get \"userprofile.rs\", tell me.");
        assert_eq!(super::clean_with_screen("user profile.rs", &d, &none, &c, profile, &[], &names), "user_profile.rs");
    }

    /// Found by review before v0.5.50 went out; each came out wrong in v0.5.49.
    #[test]
    fn files_and_prose_in_a_code_app() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        let names = crate::code_names::find("let one_at_a_time = is_empty(); src/user_profile.rs src/main.rs OpenInEditor");
        for (said, want) in [
            ("Let's fix them one at a time.", "Let's fix them one at a time."),
            ("This field is empty.", "This field is empty."),
            ("I want to open in editor.", "I want to open in editor."),
            ("Edit src slash user profile dot rs.", "Edit src/user_profile.rs."),
            ("Check (user profile dot rs) next.", "Check (user_profile.rs) next."),
            ("Fix the bug. main dot rs needs a test.", "Fix the bug. main.rs needs a test."),
            ("Fix the bug. user profile dot rs needs a test.", "Fix the bug. user_profile.rs needs a test."),
            ("userprofile.rs is long. main.rs isn't. Okay, go.", "user_profile.rs is long. main.rs isn't. Okay, go."),
            ("Number one, fix it. Number two, main.rs needs a test.", "1. Fix it\n2. main.rs needs a test"),
        ] {
            assert_eq!(super::clean_with_screen(said, &d, &none, &c, Profile::Code, &[], &names), want);
        }
    }

    /// What the model wrote for Jeff's own false starts, from the corpus (2026-12-21).
    #[test]
    fn jeffs_false_starts_are_dropped() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        for (said, want) in [
            ("The monitor instead of s staying on the Mac.", "The monitor instead of staying on the Mac."),
            ("We still need to d do a local run.", "We still need to do a local run."),
            ("Hand me will r run, especially SQL.", "Hand me will run, especially SQL."),
            ("So the user can d can set it.", "So the user can set it."),
            ("Tell the other s sessions and models.", "Tell the other sessions and models."),
            ("You should be h have handed this off.", "You should be have handed this off."),
            ("Should we pri t prioritize it?", "Should we prioritize it?"),
            ("But I don't undr understand localhost.", "But I don't understand localhost."),
            ("Will you will you also create one?", "Will you also create one?"),
            ("Keep them as they have as they have been.", "Keep them as they have been."),
            ("Can you find a PR can you find a PR that caused it?", "Can you find a PR that caused it?"),
            ("You have new classes or new classes or classes with a name.", "You have new classes or classes with a name."),
            // an apostrophe the model lost, not a false start
            ("No, that s not really it.", "No, that's not really it."),
            ("What s the status of this?", "What's the status of this?"),
        ] {
            assert_eq!(clean(said, &d, &none, &c), want);
            let off = Config { drop_stutters: false, ..c.clone() };
            assert_eq!(clean(said, &d, &none, &off), said, "off");
        }
    }

    #[test]
    fn letters_and_repeats_said_on_purpose_stay() {
        let (_, c) = bare_env();
        let d = Dictionary::from_terms(vec![Term { spoken: vec!["k means".into()], written: "k-means".into(), phonetic: false }]);
        let none = Snippets::default();
        for same in [
            "Someone on X is asking about plan B because of it.",
            "The user s account is locked.",
            "The PR s?",
            "They said they d go, and I m sure you don t mind.",
            "Meet me at 5 p m tomorrow.",
            "Go to f t p first.",
            "I ran a 10 k race.",
            "It went on for years and years and years.",
            "Is it all I want? I want the same thing.",
            "Thank you thank you so much.",
            "The metro metrics are in.",
            // a stray sound that doesn't match the next word can't be told from a label
            "It should become the new f default.",
            // found by review: each lost a word that was meant
            "I can t tell if it worked.",
            "You don t think so?",
            "They d do it anyway.",
            "We d decide tomorrow.",
            "The user s settings are saved.",
            "The PR s status is green.",
            "I know that, s something else.",
            "Don't cry if crying helps.",
            "Meet me at 5 a m tomorrow.",
            "Is the 5 a m meeting on?",
            "It is what it is. What can you do?",
            "I like what I like. What about you?",
            "I said what I said, what do you think?",
            "Will you will, you know, do it?",
            "He said will you \"will you\" come?",
            "If you know you know.",
            "It moves up and down up and down.",
            "I try and I try and I try.",
            // found by the second review
            "Pick plan b (backup).",
            "Press c \"copy\" to go on.",
            "The problem is x is null.",
            "Jeff d do it anyway.",
            "Nobody d dare try that.",
            "Will s settings are saved.",
            "It is zero m meters wide.",
            "Install the c compiler.",
            "Press d down to scroll.",
            "Can it s still run?",
            "Did he s say anything?",
            "Who s should we ask?",
            "Make sure that s stays on the Mac.",
            "Tell me what s settings we need.",
            "Spell it s m i t h.",
            "Hit that s key.",
            "What is done is done?",
            "Whatever will be will be.",
            "What stays in Vegas stays in Vegas.",
            "What stays in Vegas stays in Vegas and that is final.",
            "Anything that can go wrong can go wrong.",
            "Whoever breaks the build breaks the build for everyone.",
            "If we win we win and that is it.",
            "When you are ready you are ready.",
            "We go over and over again over and over again.",
            "I get it I get it.",
            "He said he said no.",
            "We scheduled the insect inspection.",
            "Give admins administrative access.",
            "The props proposal looks good.",
            "Give sales reps repository access.",
            "Check the perms permission error.",
            "We hit record highs, highest in years.",
        ] {
            assert_eq!(clean(same, &d, &none, &c), same);
        }
        for (said, want) in [
            ("Open src slash d dot rs.", "Open src/d.rs."),
            ("Copy it to d dot rs.", "Copy it to d.rs."),
            ("Change it to c comma then v.", "Change it to c, then v."),
            ("Use open paren c close paren.", "Use (c)."),
            ("Open that s dot rs.", "Open that s.rs."),
            ("Open src slash c dot rs.", "Open src/c.rs."),
            ("Type symbol dash v now.", "Type -v now."),
            ("Use open paren x close paren.", "Use (x)."),
            ("Send it to j at sign example dot com.", "Send it to j@example.com."),
            ("It is twenty-five m wide.", "It is 25 m wide."),
            ("The five thousand m marathon.", "The 5000 m marathon."),
        ] {
            assert_eq!(clean(said, &d, &none, &c), want);
        }
        assert_eq!(clean("Install five point two point two today.", &d, &none, &c), "Install 5.2.2 today.");
        assert!(clean("Use k means here.", &d, &none, &c).contains("k-means"));
    }

    /// Found by the second review, before v0.5.51 went out.
    #[test]
    fn a_split_near_a_file_name_is_still_mended() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        let names = crate::code_names::find("src/user_profile.rs src/main.rs config.rs README.md test_main.rs");
        for (said, want) in [
            ("Can you look at. the main.rs file?", "Can you look at the main.rs file?"),
            ("Should we update? the config.rs file.", "Should we update the config.rs file?"),
            ("I need to. edit user profile dot rs.", "I need to edit user_profile.rs."),
            ("I need to. read README.md.", "I need to read README.md."),
            ("We should. test main dot rs.", "We should test main.rs."),
            ("Open ui.rs. and check it.", "Open ui.rs and check it."),
            ("Number 1, open ui.rs. Number 2, open db.go.", "1. Open ui.rs\n2. Open db.go"),
            ("Fix the bug. src slash main dot rs needs a test.", "Fix the bug. src/main.rs needs a test."),
        ] {
            assert_eq!(super::clean_with_screen(said, &d, &none, &c, Profile::Code, &[], &names), want);
        }
    }

    /// `tidy` leaves "5 p.m. tomorrow" alone, so a dropped word that opened a sentence has to hand
    /// its capital on.
    #[test]
    fn a_sentence_after_a_shortened_word_keeps_its_capital() {
        let (d, c) = bare_env();
        let c = Config { self_corrections: true, drop_stutters: true, ..c };
        let none = Snippets::default();
        for (said, want) in [
            ("Let's meet at 5 p.m. Um, can you book the room?", "Let's meet at 5 p.m. Can you book the room?"),
            ("Bring chairs, cups, etc. Um, uh, let me know.", "Bring chairs, cups, etc. Let me know."),
            ("I live in the U.S. The the flight is next week.", "I live in the U.S. The flight is next week."),
            ("We open at 5 p.m. Two, no, three people are coming.", "We open at 5 p.m. Three people are coming."),
            ("Meet at 5 p.m. full stop let me know.", "Meet at 5 p.m. Let me know."),
            ("Meet at 5 p.m. um, tomorrow.", "Meet at 5 p.m. tomorrow."),
            ("Fix bugs, e.g. login crashes.", "Fix bugs, e.g. login crashes."),
        ] {
            assert_eq!(clean(said, &d, &none, &c), want);
        }
    }

    #[test]
    fn outside_code_apps_a_dotted_word_is_a_word() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        assert_eq!(clean("node dot js is fast.", &d, &none, &c), "Node.js is fast.");
        assert_eq!(clean("Number 1, fix login. Number 2, meet at 5 p.m. today.", &d, &none, &c), "1. Fix login\n2. Meet at 5 p.m. today");
        assert_eq!(clean("Fix bugs, e.g. login crashes. no. thanks.", &d, &none, &c), "Fix bugs, e.g. login crashes no. Thanks.");
        assert_eq!(clean("I went to. showah.co yesterday.", &d, &none, &c), "I went to showah.co yesterday.");
    }

    #[test]
    fn merge_in_prose_keeps_its_case_next_to_a_merge_button() {
        let dict = Dictionary::from_terms(vec![Term {
            written: "Jira".into(),
            spoken: vec![],
            phonetic: true,
        }])
        .with_screen_words(crate::context::screen_words("Merge"));
        assert_eq!(
            clean(
                "As always, whenever we have a merge, please move the associated JIRA item or items to the appropriate status, usually code complete.",
                &dict, &Snippets::default(), &Config::default(),
            ),
            "As always, whenever we have a merge, please move the associated Jira item or items to the appropriate status, usually code complete."
        );
    }

    #[test]
    fn a_real_word_is_not_a_misheard_screen_name() {
        // Jeff's corpus, 2026-12-24 and earlier: each came out as the name beside it
        let (d, c) = bare_env();
        for (said, name) in [
            ("No, I want it all cleaned up. Thanks.", "Cleanup"),
            ("The sink has to happen every day successfully and cleanly.", "Cleanup"),
            ("We can pick this back up when our usage resets in a couple of days.", "Recents"),
            ("You have been doing a decent amount of world building here.", "Recents"),
            ("The BOLQA build is failing as well.", "Filings"),
            ("I remind myself to be grateful.", "Gemini"),
            ("Yeah, for the longest time I just assumed I would retire with this company.", "Ingest"),
            ("I'm on Migration Jakarta branch.", "Migrating"),
        ] {
            let screen = crate::context::screen_words(name);
            for profile in [Profile::Plain, Profile::Code] {
                assert_eq!(super::clean_with_screen(said, &d, &Snippets::default(), &c, profile, &screen, &[]), said);
            }
        }
    }

    #[test]
    fn text_that_ends_on_twenty_does_not_panic() {
        // the live preview crashed on 2026-12: the words so far stopped at "twenty"
        let (d, c) = bare_env();
        for (said, want) in [("Give me twenty", "Give me 20"), ("I was nineteen", "I was 19"), ("Twenty", "20")] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want);
        }
    }

    #[test]
    fn a_hundreds_number_said_short_is_one_number() {
        let (d, c) = bare_env();
        let c = Config { small_numbers_as_digits: true, ..c };
        for (said, want) in [
            // Jeff's corpus
            ("Or yeah, Brink's three sixty portal rather.", "Or yeah, Brink's 360 portal rather."),
            ("The account mentioned above is not a three sixty five account, is it?", "The account mentioned above is not a 365 account, is it?"),
            ("Five twenty specifically doesn't work.", "520 specifically doesn't work."),
            // two numbers, or a time
            ("Book two twenty minute calls.", "Book 2 20 minute calls."),
            ("Write two fifty page reports.", "Write 2 50 page reports."),
            ("Let's meet at three twenty.", "Let's meet at 3:20."),
            ("I tried this one twenty times.", "I tried this one 20 times."),
            ("Count one two three sixty.", "Count one 2 3 60."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want);
        }
    }

    #[test]
    fn people_are_not_counted_in_digits() {
        let (d, c) = bare_env();
        let c = Config { small_numbers_as_digits: true, ..c };
        for said in ["How about you two audit our environment.", "I want the two of you to come to an agreement.", "I want you two to talk through it."] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), said);
        }
        assert_eq!(clean("The two of the files, and three branches.", &d, &Snippets::default(), &c), "The 2 of the files, and 3 branches.");
    }

    #[test]
    fn the_article_follows_a_corrected_name() {
        let (d, c) = bare_env();
        let fix = |said: &str, name: &str| super::clean_with_screen(said, &d, &Snippets::default(), &c, Profile::Plain, &[name.into()], &[]);
        assert_eq!(fix("Do you have an Eon Review.", "Neon"), "Do you have a Neon Review?");
        assert_eq!(fix("It needs a Natlassian login.", "Atlassian"), "It needs an Atlassian login.");
        assert_eq!(fix("Send a benaja note.", "Vanaja"), "Send a Vanaja note.");
    }

    fn snips() -> Snippets {
        Snippets {
            snippets: vec![
                Snippet { trigger: "my signature".into(), text: "best,
  jeff  new line".into() },
                Snippet { trigger: "hob number".into(), text: "hawb-123".into() },
            ],
        }
    }

    #[test]
    fn multi_line_snippet_is_pasted_verbatim() {
        let (d, c) = env();
        assert_eq!(clean("Thanks. New paragraph. My signature.", &d, &snips(), &c), "Thanks.

best,
  jeff  new line");
    }

    #[test]
    fn snippet_trigger_is_not_rewritten_by_the_dictionary() {
        let (d, c) = env();
        assert_eq!(clean("um, the hob number is, uh, late.", &d, &snips(), &c), "The hawb-123 is late.");
        assert_eq!(clean("Hob number.", &d, &snips(), &c), "hawb-123.");
    }

    #[test]
    fn claude_or_cloud_is_picked_by_context_even_against_a_dictionary_swap() {
        let d = Dictionary::from_terms(vec![Term { written: "cloud".into(), spoken: vec!["claude".into()], phonetic: true }]);
        let c = Config::default();
        assert_eq!(clean("ask claude to run it in the claude", &d, &Snippets::default(), &c), "Ask Claude to run it in the cloud");
        assert_eq!(clean("claude storage is cheap", &d, &Snippets::default(), &c), "Cloud storage is cheap");
    }

    fn env() -> (Dictionary, Config) {
        (
            Dictionary::from_terms(vec![Term { written: "HAWB".into(), spoken: vec!["hob".into()], phonetic: true }]),
            Config::default(),
        )
    }

    #[test]
    fn strips_fillers_and_fixes_spacing() {
        let (d, c) = env();
        assert_eq!(clean("um, the hob is, uh, late.", &d, &Snippets::default(), &c), "The HAWB is late.");
    }

    #[test]
    fn filler_at_sentence_start_recapitalises() {
        let (d, c) = env();
        assert_eq!(clean("Um, send it now.", &d, &Snippets::default(), &c), "Send it now.");
    }

    #[test]
    fn spoken_commands() {
        let (d, c) = env();
        assert_eq!(clean("first line new line second line new paragraph third", &d, &Snippets::default(), &c), "First line\nSecond line\n\nThird");
    }

    #[test]
    fn spoken_commands_with_stt_punctuation() {
        let (d, c) = env();
        // Parakeet punctuates: command words arrive as "New line." / "new paragraph,"
        assert_eq!(clean("The HAWB is late. New line. Send it to Delgado.", &d, &Snippets::default(), &c), "The HAWB is late.\nSend it to Delgado.");
        assert_eq!(clean("first, new paragraph, second", &d, &Snippets::default(), &c), "First.\n\nSecond");
        assert_eq!(clean("I'm in a comment new line. Next", &d, &Snippets::default(), &c), "I'm in a comment\nNext");
    }

    #[test]
    fn spoken_commands_consecutive() {
        let (d, c) = env();
        assert_eq!(clean("x new line new line y", &d, &Snippets::default(), &c), "X\n\nY");
    }

    #[test]
    fn new_line_after_an_article_is_words() {
        let (d, c) = env();
        assert_eq!(clean("Add a new line item for the HAWB.", &d, &Snippets::default(), &c), "Add a new line item for the HAWB.");
        assert_eq!(clean("Start the new paragraph with the date.", &d, &Snippets::default(), &c), "Start the new paragraph with the date.");
        assert_eq!(clean("Thanks, new line, Jeff.", &d, &Snippets::default(), &c), "Thanks.\nJeff.");
    }

    #[test]
    fn a_filler_with_a_period_after_a_comma_leaves_one_mark() {
        let (d, c) = bare_env();
        assert_eq!(clean("I think, um. Yes.", &d, &Snippets::default(), &c), "I think. Yes.");
    }

    #[test]
    fn spoken_commands_off() {
        let (d, mut c) = env();
        c.spoken_commands = false;
        assert_eq!(clean("a new line b", &d, &Snippets::default(), &c), "A new line b");
    }

    #[test]
    fn repeated_word_is_dropped() {
        let (d, c) = bare_env();
        assert_eq!(clean("I think the the build passed.", &d, &Snippets::default(), &c), "I think the build passed.");
        assert_eq!(clean("I, I think so.", &d, &Snippets::default(), &c), "I think so.");
        assert_eq!(clean("The the the build passed.", &d, &Snippets::default(), &c), "The build passed.");
        assert_eq!(clean("Send the, um, the file.", &d, &Snippets::default(), &c), "Send the file.");
    }

    #[test]
    fn cut_off_word_is_dropped() {
        let (d, c) = bare_env();
        assert_eq!(clean("That's not rel relevant here.", &d, &Snippets::default(), &c), "That's not relevant here.");
        assert_eq!(clean("Rel- relevant.", &d, &Snippets::default(), &c), "Relevant.");
    }

    #[test]
    fn non_ascii_words_never_panic() {
        let (d, c) = env();
        // each first word reads as a false start of the next; the point is that "ë" and "é" don't panic
        assert_eq!(clean("Zoë Zoë's bag.", &d, &Snippets::default(), &c), "Zoë's bag.");
        assert_eq!(clean("The café cafébar opens.", &d, &Snippets::default(), &c), "The cafébar opens.");
    }

    #[test]
    fn fillers_spare_real_words() {
        let (d, c) = bare_env();
        assert_eq!(clean("I went to the ER.", &d, &Snippets::default(), &c), "I went to the ER.");
        assert_eq!(clean("Use a 5 mm screw.", &d, &Snippets::default(), &c), "Use a 5 mm screw.");
        assert_eq!(clean("Er, send it.", &d, &Snippets::default(), &c), "Send it.");
    }

    #[test]
    fn a_sentence_ending_number_takes_no_decimal() {
        let (d, c) = bare_env();
        assert_eq!(clean("I counted 5. Point 2 is next.", &d, &Snippets::default(), &c), "I counted 5. Point 2 is next.");
    }

    #[test]
    fn word_restarted_with_an_ending_is_dropped() {
        let (d, c) = bare_env();
        for (raw, want) in [
            ("Okay, I'm guess guessing I was mistaken.", "Okay, I'm guessing I was mistaken."),
            ("She send sends it daily.", "She sends it daily."),
            ("We test tested it.", "We tested it."),
            ("I was make making dinner.", "I was making dinner."),
            ("He was run running late.", "He was running late."),
        ] {
            assert_eq!(clean(raw, &d, &Snippets::default(), &c), want);
        }
        for keep in ["Give it its due.", "Give her hers.", "Done. Doing more."] {
            assert_eq!(clean(keep, &d, &Snippets::default(), &c), keep);
        }
    }

    #[test]
    fn real_word_pairs_are_kept() {
        let (d, c) = bare_env();
        for keep in [
            "I know that that works.",
            "What it is is broken.",
            "No no, keep it.",
            "Call five five five one two.",
            "She's a pro professional.",
            "It's done. Done.",
            "Put it in inside.",
            "The app approval flow.",
            "Check the repo report.",
            // a mis-start that is not a prefix stays as dictated
            "That's not rev relevant.",
        ] {
            assert_eq!(clean(keep, &d, &Snippets::default(), &c), keep);
        }
    }

    #[test]
    fn question_shaped_sentences_get_a_question_mark() {
        let (d, c) = bare_env();
        for (said, want) in [
            ("Is there a test for this.", "Is there a test for this?"),
            ("Can you check the build.", "Can you check the build?"),
            ("Do we ship today.", "Do we ship today?"),
            ("Should I merge it.", "Should I merge it?"),
            ("Would it be faster.", "Would it be faster?"),
            ("Isn't it done.", "Isn't it done?"),
            ("What do you think.", "What do you think?"),
            ("What\u{2019}s the status.", "What\u{2019}s the status?"),
            ("So, can you look at it.", "So, can you look at it?"),
            ("It's ready, right.", "It's ready, right?"),
            ("The build passed, didn't it.", "The build passed, didn't it?"),
            ("It's done. Can you test it. Thanks.", "It's done. Can you test it? Thanks."),
            ("Is it version 3.5 now.", "Is it version 3.5 now?"),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want);
        }
    }

    #[test]
    fn statements_keep_their_period() {
        let (d, c) = bare_env();
        for keep in [
            "Do it now.",
            "Have a look at this.",
            "Do the dishes.",
            "It is there.",
            "What I mean is it works.",
            "Turn right.",
            "We can, if you want.",
            "Can you believe it!",
        ] {
            assert_eq!(clean(keep, &d, &Snippets::default(), &c), keep);
        }
    }

    #[test]
    fn spoken_symbols_become_symbols() {
        let (d, c) = bare_env();
        for (said, want) in [
            ("Send it to jeff at sign showah dot co.", "Send it to jeff@showah.co."),
            ("The path is slash users slash jeff slash code.", "The path is /users/jeff/code."),
            ("Open paren that one close paren.", "(That one)."),
            ("Name it my underscore file dash two.", "Name it my_file-two."),
            ("Note colon ship it.", "Note: ship it."),
            ("Port localhost colon 8080.", "Port localhost:8080."),
            ("It grew 20 percent.", "It grew 20%."),
            ("Type symbol dash v.", "Type -v."),
            ("Say the literal dot com.", "Say the dot com."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want);
        }
    }

    #[test]
    fn symbol_words_kept_as_words() {
        let (d, c) = bare_env();
        for keep in [
            "Use an underscore between the words, and a dash in the name.",
            "Add a dash of salt.",
            "He won the hundred yard dash.",
            "A high percent of them.",
            "Put a dot here.",
        ] {
            assert_eq!(clean(keep, &d, &Snippets::default(), &c), keep);
        }
    }

    #[test]
    fn scratch_that_drops_what_came_before() {
        let (d, c) = bare_env();
        assert_eq!(clean("Send it Monday. Scratch that. Send it Friday.", &d, &Snippets::default(), &c), "Send it Friday.");
        assert_eq!(clean("One. Delete that! Two. Scratch that. Three.", &d, &Snippets::default(), &c), "Three.");
        assert_eq!(clean("Send it Monday. Um, scratch that. Friday.", &d, &Snippets::default(), &c), "Friday.");
        // not its own sentence, so it is just words
        assert_eq!(clean("I had to scratch that idea.", &d, &Snippets::default(), &c), "I had to scratch that idea.");
        let mut off = c.clone();
        off.spoken_commands = false;
        assert_eq!(clean("A. Scratch that. B.", &d, &Snippets::default(), &off), "A. Scratch that. B.");
    }

    #[test]
    fn a_marker_between_like_items_keeps_the_second() {
        let (d, c) = bare_env();
        let cl = |s: &str| clean(s, &d, &Snippets::default(), &c);
        assert_eq!(cl("Let's meet Tuesday, no, Wednesday."), "Let's meet Wednesday.");
        assert_eq!(cl("Call me at 3, I mean 4."), "Call me at 4.");
        assert_eq!(cl("It's due in March, actually, April."), "It's due in April.");
        assert_eq!(cl("Send it to Jim, sorry, Jen."), "Send it to Jen.");
        assert_eq!(cl("Book two, no, three rooms."), "Book three rooms.");
        assert_eq!(cl("At 3pm, no, 4:30pm."), "At 4:30pm.");
        assert_eq!(cl("Monday, no, Tuesday, no, Friday works."), "Friday works.");
        // an answer, not a correction
        assert_eq!(cl("Is it Tuesday? No, Wednesday."), "Is it Tuesday? No, Wednesday.");
        // items of different kinds
        assert_eq!(cl("Thanks Mike, sorry, Monday doesn't work."), "Thanks Mike, sorry, Monday doesn't work.");
        assert_eq!(cl("I saw Jim, sorry, I was late."), "I saw Jim, sorry, I was late.");
        assert_eq!(cl("I have 2 kids, no, 3 dogs."), "I have 2 kids, no, 3 dogs.");
        // a capitalised word that opens the sentence isn't a name
        assert_eq!(cl("Okay, sorry, Jim is here."), "Okay, sorry, Jim is here.");
        let mut off = c.clone();
        off.self_corrections = false;
        assert_eq!(clean("Tuesday, no, Wednesday.", &d, &Snippets::default(), &off), "Tuesday, no, Wednesday.");
    }

    #[test]
    fn a_scratch_on_its_own_is_a_command() {
        let (_, c) = bare_env();
        assert!(super::is_scratch("Scratch that.", &c));
        assert!(super::is_scratch("Um, delete that", &c));
        assert!(!super::is_scratch("Scratch that idea.", &c));
        assert!(!super::is_scratch("A. Scratch that.", &c));
        assert!(super::scratches_itself("A. Scratch that.", &c));
        assert!(!super::scratches_itself("Um.", &c));
        assert!(!super::scratches_itself("Scratch that. B.", &c));
        assert!(super::opens_with_scratch("Um, scratch that. B.", &c));
        assert!(!super::opens_with_scratch("Scratch that.", &c));
        assert!(!super::opens_with_scratch("A. Scratch that. B.", &c));
        assert!(!super::opens_with_scratch("Scratch that idea. B.", &c));
        let mut off = c.clone();
        off.spoken_commands = false;
        assert!(!super::is_scratch("Scratch that.", &off));
        assert!(!super::opens_with_scratch("Scratch that. B.", &off));
    }

    #[test]
    fn a_blank_symbol_key_is_ignored() {
        let (d, mut c) = bare_env();
        c.symbols.insert(" ".into(), "x".into());
        assert_eq!(clean("Go dot com.", &d, &Snippets::default(), &c), "Go.com.");
    }

    #[test]
    fn email_takes_only_addresses() {
        let (d, c) = bare_env();
        let got = super::clean("Mail jeff at sign showah dot co slash later.", &d, &Snippets::default(), &c, Profile::Email);
        assert_eq!(got, "Mail jeff@showah.co slash later.");
    }

    #[test]
    fn spoken_decimal_points_become_dots() {
        let (d, c) = bare_env();
        for (said, want) in [
            ("Update the 5 Point 2 release.", "Update the 5.2 release."),
            ("Ship 0 point 5 point 3 today.", "Ship 0.5.3 today."),
            ("It weighs 2 point 75kg.", "It weighs 2.75kg."),
            ("That's 3 point.", "That's 3 point."),
            ("Make a point 2 times.", "Make a point 2 times."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want, "{said}");
        }
    }

    #[test]
    fn spoken_dates_and_times_become_digits() {
        let (d, c) = bare_env();
        for (said, want) in [
            (
                "I'm using the App, then this item should be on eleven twenty-nine, right? Not today.",
                "I'm using the App, then this item should be on 11/29, right? Not today.",
            ),
            ("Move it on eleven twenty nine.", "Move it on 11/29."),
            ("It ships on 3 15.", "It ships on 3/15."),
            ("Due on eleven eleven.", "Due on 11/11."),
            ("Due on seven seventeen.", "Due on 7/17."),
            ("On twelve thirty-one we close.", "On 12/31 we close."),
            ("We close on twelve thirty-one.", "We close on 12/31."),
            // the words around it say date
            (
                "So I'm considering everything from the eleven twenty 2 date.",
                "So I'm considering everything from the 11/22 date.",
            ),
            ("From the eleven twenty-two date on.", "From the 11/22 date on."),
            ("Past the eleven twenty two deadline.", "Past the 11/22 deadline."),
            ("Since the 11 22 date.", "Since the 11/22 date."),
            ("Everything from the eleven twenty-two forward.", "Everything from the 11/22 forward."),
            ("It's due eleven twenty-two.", "It's due 11/22."),
            ("Ship it eleven twenty-second.", "Ship it 11/22."),
            ("Ship it eleven 22nd.", "Ship it 11/22."),
            ("Due on eleven twenty two twenty twenty-six.", "Due on 11/22/2026."),
            ("Due eleven twenty-two 2026.", "Due 11/22/2026."),
            // no word to go by: each number on its own
            ("Eleven twenty-two works for me.", "11 22 works for me."),
            ("Give me one second.", "Give me one second."),
            ("Room two twenty.", "Room two 20."),
            // the words around it say time
            ("Call on two thirty.", "Call on 2:30."),
            ("Call on two thirty pm.", "Call on 2:30 pm."),
            ("Done by three thirty.", "Done by 3:30."),
            ("Meet at eleven twenty-two.", "Meet at 11:22."),
            ("Meet at eleven oh five.", "Meet at 11:05."),
            ("From eleven twenty to noon.", "From 11:20 to noon."),
            ("Lunch at twelve forty-five.", "Lunch at 12:45."),
            ("Eleven twenty-two time works.", "11:22 time works."),
            // not a date or a time
            ("Focus on one two three.", "Focus on one two three."),
            ("Focus on one thing.", "Focus on one thing."),
            ("Pick one two.", "Pick one two."),
            ("Ready on eleven, twenty people.", "Ready on 11, 20 people."),
            // digits the speech model wrote for a time
            ("It went out to Greg and I at 815, so that's good.", "It went out to Greg and I at 8:15, so that's good."),
            ("It went out at 8.15.", "It went out at 8:15."),
            ("Meet at 1130 pm.", "Meet at 11:30 pm."),
            ("Done by 8.15 tonight.", "Done by 8:15 tonight."),
            ("Meet at 800 am.", "Meet at 8:00 am."),
            // not a time
            ("Grew by 250 people.", "Grew by 250 people."),
            ("Ship it at 815 Main Street.", "Ship it at 815 Main Street."),
            ("Capped at 800.", "Capped at 800."),
            ("Up 8.15 points.", "Up 8.15 points."),
            ("Rates at 8.15%.", "Rates at 8.15%."),
            ("Selling at $8.15.", "Selling at $8.15."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want, "{said}");
        }
    }

    #[test]
    fn spoken_numbers_become_digits() {
        let (d, c) = bare_env();
        for (said, want) in [
            (
                "Well, the Q 3 twenty twenty 7, once again, is for applications in general.",
                "Well, the Q3 2027, once again, is for applications in general.",
            ),
            ("I think that would go well into twenty twenty-eight.", "I think that would go well into 2028."),
            ("Back in nineteen ninety nine.", "Back in 1999."),
            ("By two thousand twenty six.", "By 2026."),
            ("Q three numbers are up.", "Q3 numbers are up."),
            ("Twenty two people came.", "22 people came."),
            ("We have twenty-five open tickets.", "We have 25 open tickets."),
            ("About two hundred and fifty users.", "About 250 users."),
            ("Three thousand five hundred rows.", "3500 rows."),
            ("It cost five million.", "It cost 5 million."),
            ("The twenty-first century.", "The 21st century."),
            ("Ten items, then eleven.", "10 items, then 11."),
            ("It grew five percent.", "It grew 5%."),
            ("Version five point two.", "Version 5.2."),
            ("Rate is five point two five percent.", "Rate is 5.25%."),
            ("There is one point I want to make.", "There is one point I want to make."),
            ("A three point turn.", "A three point turn."),
            ("A thirty second clip.", "A 30 second clip."),
            ("The twenty-second item.", "The 22nd item."),
            ("I paid a hundred and fifty.", "I paid 150."),
            ("A hundred twenty people.", "120 people."),
            ("A twenty five-year-old.", "A twenty five-year-old."),
            ("Twenty zero.", "20 zero."),
            ("It's 20 twenty-five now.", "It's 20 25 now."),
            // a single word under ten stays a word
            ("Focus on one thing.", "Focus on one thing."),
            ("No one came the second time.", "No one came the second time."),
            ("I have three kids.", "I have three kids."),
            ("A hundred reasons.", "A hundred reasons."),
            ("Hundreds of them.", "Hundreds of them."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want, "{said}");
        }
    }

    #[test]
    fn spoken_punctuation_becomes_marks() {
        let (d, c) = bare_env();
        for (said, want) in [
            ("Hi comma Sarah.", "Hi, Sarah."),
            ("Hi, comma, Sarah.", "Hi, Sarah."),
            ("Done full stop next one.", "Done. Next one."),
            ("Is it ready question mark", "Is it ready?"),
            ("We shipped exclamation point.", "We shipped!"),
            ("First semicolon second.", "First; second."),
            ("Add a comma here.", "Add a comma here."),
            ("Type literal comma here.", "Type comma here."),
            ("The trial period ends.", "The trial period ends."),
            ("Comma is a word.", "Comma is a word."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want, "{said}");
        }
    }

    #[test]
    fn spoken_punctuation_off() {
        let (d, mut c) = bare_env();
        c.spoken_commands = false;
        assert_eq!(clean("Hi comma Sarah.", &d, &Snippets::default(), &c), "Hi comma Sarah.");
    }

    #[test]
    fn dots_inside_words_and_currency() {
        let (d, c) = bare_env();
        assert_eq!(clean("Open showah.co now.", &d, &Snippets::default(), &c), "Open showah.co now.");
        assert_eq!(clean("It costs$125.", &d, &Snippets::default(), &c), "It costs $125.");
    }

    #[test]
    fn dictionary_words_are_not_cut_offs() {
        let d = Dictionary::from_terms(vec![Term { written: "Kube".into(), spoken: vec!["koob".into()], phonetic: false }]);
        let c = Config::default();
        assert_eq!(clean("Ask kube kubernetes.", &d, &Snippets::default(), &c), "Ask Kube kubernetes.");
    }

    #[test]
    fn stutters_kept_when_turned_off() {
        let (d, mut c) = bare_env();
        c.drop_stutters = false;
        assert_eq!(clean("the the rev relevant", &d, &Snippets::default(), &c), "The the rev relevant");
    }

    #[test]
    fn trims() {
        let (d, c) = env();
        assert_eq!(clean("  hi  ", &d, &Snippets::default(), &c), "Hi");
    }

    #[test]
    fn leading_new_line_command_is_kept() {
        let (d, c) = env();
        assert_eq!(clean("New line Put it in Delgado.", &d, &Snippets::default(), &c), "\nPut it in Delgado.");
        assert_eq!(clean("done new line", &d, &Snippets::default(), &c), "Done\n");
    }

    #[test]
    fn comma_before_new_line_command_becomes_period() {
        let (d, c) = env();
        assert_eq!(clean("Thanks, New Line, Jeff.", &d, &Snippets::default(), &c), "Thanks.\nJeff.");
        assert_eq!(clean("Thanks. New line. Jeff.", &d, &Snippets::default(), &c), "Thanks.\nJeff.");
    }

    #[test]
    fn email_profile_shapes_greeting_and_signoff() {
        let (d, c) = bare_env();
        let raw = "um, hi Sarah, thanks for the update. I'll review it tomorrow and send notes by Friday. Thanks, Jeff.";
        assert_eq!(
            super::clean(raw, &d, &Snippets::default(), &c, Profile::Email),
            "Hi Sarah,

Thanks for the update. I'll review it tomorrow and send notes by Friday.

Thanks,
Jeff"
        );
        assert_eq!(
            super::clean(raw, &d, &Snippets::default(), &c, Profile::Plain),
            "Hi Sarah, thanks for the update. I'll review it tomorrow and send notes by Friday. Thanks, Jeff."
        );
    }

    #[test]
    fn email_leaves_a_trailing_snippet_alone() {
        let (d, c) = bare_env();
        let plain = super::clean("Thanks. New paragraph. My signature.", &d, &snips(), &c, Profile::Plain);
        assert_eq!(super::clean("Thanks. New paragraph. My signature.", &d, &snips(), &c, Profile::Email), plain);
        // a one-line snippet after a closer is not a name
        assert_eq!(super::clean("Send it over. Thanks, hob number.", &d, &snips(), &c, Profile::Email), "Send it over. Thanks, hawb-123.");
    }

    #[test]
    fn email_keeps_spoken_line_breaks() {
        let (d, c) = bare_env();
        assert_eq!(
            super::clean("Hi Sarah, new line, the build is ready. New paragraph. Thanks, Jeff.", &d, &Snippets::default(), &c, Profile::Email),
            "Hi Sarah,

The build is ready.

Thanks,
Jeff"
        );
    }

    #[test]
    fn spaced_after_separates_back_to_back_dictations() {
        use super::spaced_after;
        assert_eq!(spaced_after(Some('.'), "Where's the handoff?"), " Where's the handoff?");
        assert_eq!(spaced_after(Some('w'), "And more."), " And more.");
        assert_eq!(spaced_after(None, "Start."), "Start.", "empty field or unknown");
        assert_eq!(spaced_after(Some(' '), "Next."), "Next.");
        assert_eq!(spaced_after(Some('\n'), "Next."), "Next.");
        assert_eq!(spaced_after(Some('('), "aside"), "aside");
        assert_eq!(spaced_after(Some('.'), "\nNext"), "\nNext", "a leading new line command");
        assert_eq!(spaced_after(Some('d'), ", then"), ", then");
        assert_eq!(spaced_after(Some('.'), ""), "");
    }
    /// Jeff's dictation, 2026-12-03: the model heard "auto" as "otto" and wrote "everyone" as "every 1".
    #[test]
    fn jeffs_otto_every_1_sentence_comes_out_right() {
        let (d, c) = bare_env();
        let raw = "With this new version, otto open it for every 1 under all circumstances, but allow them to dismiss it. And prompt them again after 30 days if they have not added the app as a shortcut.";
        assert_eq!(
            clean(raw, &d, &Snippets::default(), &c),
            "With this new version, auto open it for everyone under all circumstances, but allow them to dismiss it. And prompt them again after 30 days if they have not added the app as a shortcut."
        );
    }

    #[test]
    fn a_digit_1_after_every_any_some_no_is_the_pronoun() {
        assert_eq!(super::join_pronouns("thanks every 1."), "thanks everyone.");
        assert_eq!(super::join_pronouns("Every 1 agreed"), "Everyone agreed");
        assert_eq!(super::join_pronouns("is any 1 there?"), "is anyone there?");
        assert_eq!(super::join_pronouns("some 1 called"), "someone called");
        assert_eq!(super::join_pronouns("no 1, really"), "no one, really");
        assert_eq!(super::join_pronouns("every 1 of them"), "every one of them");
        assert_eq!(super::join_pronouns("any 1 of these"), "any one of these");
    }

    #[test]
    fn a_counted_1_stays_a_digit() {
        for s in ["every 1 hour", "every 1 day or so", "no 1.5 build", "every 10 minutes", "any 1st draft", "every 1 or 2 weeks", "version 1 is out"] {
            assert_eq!(super::join_pronouns(s), s);
        }
    }

    /// Jeff's dictation, 2026-12-03: a cut-off "dic-" the model wrote as "dach sh".
    #[test]
    fn jeffs_dach_sh_dictionary_sentence_comes_out_right() {
        let (d, c) = bare_env();
        let raw = "I guess I can just do the corrections and get those in the dach sh dictionary.";
        assert_eq!(clean(raw, &d, &Snippets::default(), &c), "I guess I can just do the corrections and get those in the dictionary.");
    }

    #[test]
    fn a_false_start_that_sounds_like_the_next_word_goes() {
        let (d, _) = bare_env();
        assert_eq!(super::drop_stutters("in the dach sh dictionary", &d), "in the dictionary");
    }

    #[test]
    fn real_or_unrelated_words_before_a_word_stay() {
        let (d, _) = bare_env();
        for s in ["the Dach dictionary", "a dachs dog", "the kubectl command", "a coin counter", "the glee club", "a dairy truck", "put sh in the dictionary", "the dach, sh dictionary"] {
            assert_eq!(super::drop_stutters(s, &d), s);
        }
    }

    /// Jeff's dictations, 2026-12-06: brief pause split ". As step one," into a new sentence,
    /// and "one" in prose ("one continuous sentence") must stay a word while "step 1" becomes a digit.
    #[test]
    fn jeffs_as_step_1_and_one_context_sentences_come_out_right() {
        let (d, mut c) = bare_env();
        c.small_numbers_as_digits = true;
        assert_eq!(
            clean("Let's just move the existing credentials to a new location that's more secure for now. As step one,", &d, &Snippets::default(), &c),
            "Let's just move the existing credentials to a new location that's more secure for now as step 1."
        );
        assert_eq!(
            clean("I've seen this a couple of times in just the last few minutes. That should have been one continuous sentence.", &d, &Snippets::default(), &c),
            "I've seen this a couple of times in just the last few minutes. That should have been one continuous sentence."
        );
        assert_eq!(
            clean("Also, I would rather have the number displayed rather than the word in most cases, but in this case it's plain to see that one should be spelled out in this context.", &d, &Snippets::default(), &c),
            "Also, I would rather have the number displayed rather than the word in most cases, but in this case it's plain to see that one should be spelled out in this context."
        );
        assert_eq!(
            clean("Please give me a clean SQL file where I can run everything in one pass.", &d, &Snippets::default(), &c),
            "Please give me a clean SQL file where I can run everything in one pass."
        );
        assert_eq!(
            clean("We need to pick one of the two.", &d, &Snippets::default(), &c),
            "We need to pick one of the 2."
        );
        assert_eq!(
            clean("Proceed with one and two, please.", &d, &Snippets::default(), &c),
            "Proceed with 1 and 2, please."
        );
        assert_eq!(
            clean("Yes, I have at least one year. Maybe two, maybe more.", &d, &Snippets::default(), &c),
            "Yes, I have at least 1 year. Maybe 2, maybe more."
        );
        assert_eq!(
            clean("Do you want to continue in this session or do we need a new one?", &d, &Snippets::default(), &c),
            "Do you want to continue in this session or do we need a new one?"
        );
        assert_eq!(
            clean("We can work through these one at a time.", &d, &Snippets::default(), &c),
            "We can work through these one at a time."
        );
        assert_eq!(
            clean("So can we park this one until Monday?", &d, &Snippets::default(), &c),
            "So can we park this one until Monday?"
        );
        assert_eq!(
            clean("Tell me what to do for C2 wave one.", &d, &Snippets::default(), &c),
            "Tell me what to do for C2 wave 1."
        );
        assert_eq!(
            clean("Let's start with part one: the website itself.", &d, &Snippets::default(), &c),
            "Let's start with part 1: the website itself."
        );
    }

    /// Jeff's dictations, 2026-12-06: mid-sentence split with lowercase continuation and trailing fragments.
    #[test]
    fn jeffs_mid_sentence_splits_and_ellipsis_come_out_right() {
        let (d, c) = bare_env();
        assert_eq!(
            clean("Should we start a new master orchestrator? to pick up the remaining Jira items.", &d, &Snippets::default(), &c),
            "Should we start a new master orchestrator to pick up the remaining Jira items?"
        );
        assert_eq!(
            clean("Really separating the app. as being professional and polished,", &d, &Snippets::default(), &c),
            "Really separating the app as being professional and polished."
        );
        assert_eq!(
            clean("Before dawn is the darkest, but daylight is coming. With hope as you make this journey and improve your mind and heart,", &d, &Snippets::default(), &c),
            "Before dawn is the darkest, but daylight is coming with hope as you make this journey and improve your mind and heart."
        );
        assert_eq!(
            clean("So do we need a QA build now or can we let new issues get...", &d, &Snippets::default(), &c),
            "So do we need a QA build now or can we let new issues get..."
        );
        // Real two-sentence utterances starting with a preposition + main clause stay separate,
        // and a sentence-opening filler ("I think. Uh set a reminder.") must keep its period.
        for (said, want) in [
            ("We shipped the fix. As step 1, we should monitor the logs.", "We shipped the fix. As step 1, we should monitor the logs."),
            ("We shipped the fix. As expected, latency dropped.", "We shipped the fix. As expected, latency dropped."),
            ("Done. For now, let's leave it alone.", "Done. For now, let's leave it alone."),
            ("Let's wait until Monday. With the new release out, things will settle.", "Let's wait until Monday. With the new release out, things will settle."),
            ("I've already got the forms filled out, I think. Uh set a reminder for Monday.", "I've already got the forms filled out, I think. Set a reminder for Monday."),
            ("I think leaving it as is fine. Um what do you think?", "I think leaving it as is fine. What do you think?"),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want, "{said}");
        }
    }

    #[test]
    fn mixed_decimal_digits_and_words() {
        let (d, c) = bare_env();
        for (said, expected) in [
            ("It took five point 2 five seconds.", "It took 5.25 seconds."),
            ("It took 5 point 0 five seconds.", "It took 5.05 seconds."),
            ("It took 5 point two five seconds.", "It took 5.25 seconds."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), expected);
        }
    }

    #[test]
    fn opus_v_without_a_minor_version_is_opus_5() {
        let (d, mut c) = bare_env();
        for digits in [false, true] {
            c.small_numbers_as_digits = digits;
            assert_eq!(
                clean("Are you using Opus V or Opus 5.5 as a reviewer?", &d, &Snippets::default(), &c),
                "Are you using Opus 5 or Opus 5.5 as a reviewer?"
            );
        }
    }

    #[test]
    fn jeffs_fable_v_two_sentence_comes_out_as_fable_5_2() {
        // Jeff, 2026-12-09: the speech model heard "Fable 5.2" as "Fable V two"
        let (d, mut c) = bare_env();
        c.small_numbers_as_digits = true;
        let said = "But if there is any functional question, just leave it as it is today and continue rather than stopping to ask me. Also, I want you to use the cheapest model and effort available to get the to get each security item mitigated. But if you need to use Fable V two, you have permission to do so during this audit. Don't wait and ask me.";
        let want = "But if there is any functional question, just leave it as it is today and continue rather than stopping to ask me. Also, I want you to use the cheapest model and effort available to get the to get each security item mitigated. But if you need to use Fable 5.2, you have permission to do so during this audit. Don't wait and ask me.";
        assert_eq!(clean(said, &d, &Snippets::default(), &c), want);
    }

    /// Jeff's dictation, 2026-12-11: paused mid-word ("reduct reduced") where the cut-off consonant
    /// diverged by one letter from the finished word.
    #[test]
    fn jeffs_reduct_reduced_sentence_comes_out_right() {
        let (d, c) = bare_env();
        assert_eq!(
            clean("I want a tighter cut, at least two hundred words reduct reduced.", &d, &Snippets::default(), &c),
            "I want a tighter cut, at least 200 words reduced."
        );
        assert_eq!(
            clean("Yeah, this is a good first draft. Thank you. I want a tighter cut, at least 200 words reduct reduced.", &d, &Snippets::default(), &c),
            "Yeah, this is a good first draft. Thank you. I want a tighter cut, at least 200 words reduced."
        );
    }

    #[test]
    fn shared_stem_false_starts_drop_while_real_word_pairs_stay() {
        let (d, c) = bare_env();
        for (said, want) in [
            ("At least 200 words reduct, reduced.", "At least 200 words reduced."),
            ("Reduct reduced the size.", "Reduced the size."),
            ("Let me descrip describe it.", "Let me describe it."),
        ] {
            assert_eq!(clean(said, &d, &Snippets::default(), &c), want, "{said}");
        }
        for keep in [
            "The parser parsed the input.",
            "The loader loaded the file.",
            "Use preset presentations here.",
            "Ask Derek dereferenced it.",
            "It's a messy message.",
            "That's not rev relevant.",
        ] {
            assert_eq!(clean(keep, &d, &Snippets::default(), &c), keep, "{keep}");
        }
    }

    #[test]
    fn non_ascii_tokens_after_time_prepositions_do_not_panic() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        for s in ["Selling at €5.", "Capped at £5.", "Stop at — now.", "Wait until …", "By 🎉."] {
            assert!(!clean(s, &d, &none, &c).is_empty(), "{s}");
        }
    }

    #[test]
    fn unpunctuated_scratch_and_abbreviation_questions_and_boundaries() {
        let (d, c) = bare_env();
        let none = Snippets::default();
        assert!(super::scratches_itself("Scratch that", &c));
        assert!(super::scratches_itself("Um, delete that", &c));
        assert!(super::scratches_itself("Send it Monday. Scratch that", &c));
        assert_eq!(clean("Can you call Dr. Smith.", &d, &none, &c), "Can you call Dr. Smith?");
        assert_eq!(clean("Is the meeting at 5 p.m. today.", &d, &none, &c), "Is the meeting at 5 p.m. today?");
        assert_eq!(clean("It cost five million. Two days later.", &d, &none, &c), "It cost 5 million. Two days later.");
        assert_eq!(clean("Use that symbol. Dot.", &d, &none, &c), "Use that symbol. Dot.");
        assert_eq!(clean("He was very literal. Dot.", &d, &none, &c), "He was very literal. Dot.");
        assert_eq!(clean("Fix bugs (e.g. login crashes).", &d, &none, &c), "Fix bugs (e.g. login crashes).");
        assert_eq!(clean("Due on eleven twenty-two twenty. Twenty-six people came.", &d, &none, &c), "Due on 11 22 20. 26 people came.");
        assert_eq!(clean("Due on eleven (twenty-two).", &d, &none, &c), "Due on 11 (twenty-two).");
        assert_eq!(clean("I saw Jim, sorry, I’m late.", &d, &none, &c), "I saw Jim, sorry, I’m late.");
    }
}
