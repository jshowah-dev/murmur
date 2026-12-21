//! Spoken lists: "Number one, … Number two, …" becomes a numbered list and "Bullet, … Bullet, …" a
//! bulleted one. Runs on tidied text, before snippet placeholders are restored. Prose is left alone
//! unless it counts from one in order, each count opening a clause. Commas alone never make a list:
//! "Task list, as of today, according to Sam, is outdated." (removed 2026-12-21).

#[derive(Clone, Copy, PartialEq)]
enum Cue {
    /// "Number 1," or "Step 1."
    Counted(&'static str),
    /// "Bullet," / "Bullet point," / "Next bullet,"
    Bullet,
    /// "One, … Two, … Three, …". Needs three: "One, it's cheap. Two, it's fast." reads fine as prose.
    Bare,
}

const NUMBERS: &[&str] = &["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];

/// A full stop after these never ends a sentence.
const TITLES: &[&str] = &["mr", "mrs", "ms", "dr", "prof", "st", "vs", "eg", "ie", "e.g", "i.e"];
/// After these, or initials like "p.m.", it does when a capital follows.
const SHORTENED: &[&str] = &["etc", "inc", "ltd", "co", "corp", "jr", "sr"];

struct Token<'a> {
    at: usize,
    s: &'a str,
    /// Starts the text, a line or a clause.
    opens: bool,
}

/// Where a cue's words sit in the text.
struct Mark {
    from: usize,
    to: usize,
}

fn bare(tok: &str) -> String {
    tok.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

fn capital(tok: &str) -> bool {
    tok.starts_with(char::is_uppercase)
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out: Vec<Token> = Vec::new();
    for s in text.split_whitespace() {
        let at = s.as_ptr() as usize - text.as_ptr() as usize;
        let opens = out.last().is_none_or(|p| p.s.ends_with([',', '.', ':', ';', '!', '?']) || text[p.at + p.s.len()..at].contains('\n'));
        out.push(Token { at, s, opens });
    }
    out
}

fn is_number(tok: &str, n: usize) -> bool {
    let b = bare(tok);
    b == n.to_string() || NUMBERS.get(n - 1).is_some_and(|w| *w == b)
}

/// A word that leads into the next item, however it's punctuated: "Finally, number 2".
fn joins(tok: &str) -> bool {
    matches!(bare(tok).as_str(), "and" | "then" | "finally")
}

/// How many words the cue for item `n` takes at `i`, if it's there.
fn cue_at(toks: &[Token], i: usize, cue: Cue, n: usize) -> Option<usize> {
    let word = |k: usize, w: &str| toks.get(k).is_some_and(|t| t.s.eq_ignore_ascii_case(w));
    let len = match cue {
        Cue::Counted(w) => (word(i, w) && is_number(toks.get(i + 1)?.s, n)).then_some(2)?,
        Cue::Bare => is_number(toks[i].s, n).then_some(1)?,
        Cue::Bullet => {
            let k = i + usize::from(word(i, "next"));
            let point = word(k, "bullet") && toks.get(k + 1).is_some_and(|t| bare(t.s) == "point");
            (bare(toks.get(k)?.s) == "bullet").then_some(k - i + 1 + usize::from(point))?
        }
    };
    let joined = n > 1 && i > 0 && joins(toks[i - 1].s);
    let paused = toks[i + len - 1].s.ends_with([',', '.', ':', ';']);
    let next = toks.get(i + len..)?;
    if next.is_empty() {
        return None;
    }
    // said without a pause, the model still writes "Number 1 Buy Milk Number 2 Call Sam". One
    // capital isn't enough: "Number 1 Priority is speed."
    let titled = cue != Cue::Bare && capital(toks[i].s) && capital(next[0].s) && next.iter().take(3).filter(|t| capital(t.s)).count() > 1;
    ((paused && (toks[i].opens || joined)) || (!paused && titled)).then_some(len)
}

fn has_words(s: &str) -> bool {
    s.chars().any(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
}

/// "p.m", "u.s", "ph.d": the full stop after it is its own. Not "ui.rs" or "x.co".
pub fn initials(stem: &str) -> bool {
    stem == "ph.d" || stem.contains('.') && stem.split('.').all(|p| p.chars().count() == 1 && p.chars().all(char::is_alphabetic))
}

/// The word before a full stop, when the full stop is part of it: "Dr.", "etc.", "p.m."
pub fn shortened(tok: &str) -> Option<String> {
    let stem = tok.strip_suffix('.')?.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    (initials(&stem) || TITLES.contains(&stem.as_str()) || SHORTENED.contains(&stem.as_str())).then_some(stem)
}

fn ends_sentence(tok: &str, next: Option<&str>) -> bool {
    match shortened(tok) {
        Some(stem) => next.is_none_or(|n| !TITLES.contains(&stem.as_str()) && capital(n)),
        None => tok.ends_with(['.', '!', '?']),
    }
}

/// More than one sentence: a mark that ends one, with more after it.
fn several_sentences(s: &str) -> bool {
    let toks: Vec<&str> = s.split_whitespace().collect();
    toks.windows(2).any(|w| ends_sentence(w[0], Some(w[1])))
}

/// The words between two cues, without the "and" that led into the next one.
fn before_cue(s: &str) -> &str {
    let mut s = s.trim();
    while let Some((head, last)) = s.rsplit_once(char::is_whitespace) {
        if !joins(last) {
            break;
        }
        s = head.trim_end();
    }
    s
}

pub fn capitalise(s: &str, files: bool) -> String {
    if files && crate::code_names::opens_with_file(s) {
        return s.to_string();
    }
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// One item on one line. A single sentence loses its full stop; several keep theirs.
fn item(s: &str, files: bool) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_end_matches([',', ';', ' ']);
    let s = if several_sentences(s) || s.ends_with("..") || s.split_whitespace().next_back().is_some_and(|t| shortened(t).is_some()) { s } else { s.strip_suffix('.').unwrap_or(s) };
    capitalise(s, files)
}

/// `text` split after its first sentence.
fn first_sentence(text: &str) -> (&str, &str) {
    let toks = tokens(text);
    let end = (0..toks.len()).find(|&i| ends_sentence(toks[i].s, toks.get(i + 1).map(|t| t.s))).map_or(text.len(), |i| toks[i].at + toks[i].s.len());
    text.split_at(end)
}

/// The text before the list: what introduces it ends in a colon.
fn intro(s: &str) -> String {
    let s = s.trim_end_matches(' ');
    if s.is_empty() || s.ends_with('\n') {
        return s.to_string();
    }
    let s = s.trim_end_matches([',', '.', ';']);
    let colon = if s.ends_with([':', '!', '?']) { "" } else { ":" };
    format!("{s}{colon}\n")
}

fn assemble(before: &str, items: &[String], numbered: bool, after: &str, rest: &str) -> String {
    let lines: Vec<String> = items.iter().enumerate().map(|(i, t)| if numbered { format!("{}. {t}", i + 1) } else { format!("- {t}") }).collect();
    let after = after.trim();
    let gap = if after.is_empty() { "" } else { "\n\n" };
    format!("{}{}{gap}{after}{rest}", intro(before), lines.join("\n"))
}

fn cued(text: &str, toks: &[Token], cue: Cue, files: bool) -> Option<String> {
    let mut marks: Vec<Mark> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match cue_at(toks, i, cue, marks.len() + 1) {
            Some(len) => {
                let last = &toks[i + len - 1];
                marks.push(Mark { from: toks[i].at, to: last.at + last.s.len() });
                i += len;
            }
            None => i += 1,
        }
    }
    if marks.len() < if cue == Cue::Bare { 3 } else { 2 } {
        return None;
    }
    let mut said: Vec<&str> = marks.windows(2).map(|w| before_cue(&text[w[0].to..w[1].from])).collect();
    // The last item ends at a line break, or at its first sentence when the others were one
    // sentence each: what follows is about the list, not in it ("Let me know what you think.").
    let tail = text[marks.last()?.to..].trim_start_matches(' ');
    let (body, rest) = tail.split_at(tail.find('\n').unwrap_or(tail.len()));
    let (last, after) = if said.iter().any(|s| several_sentences(s)) { (body, "") } else { first_sentence(body) };
    said.push(last);
    // an item is one line: a paragraph inside one means this isn't a list
    if !said.iter().all(|s| has_words(s) && !s.trim().contains('\n')) {
        return None;
    }
    let items: Vec<String> = said.into_iter().map(|s| item(s, files)).collect();
    Some(assemble(&text[..marks[0].from], &items, cue != Cue::Bullet, after, rest))
}

/// `files`: an item may open with a lowercase file name.
pub fn format(text: &str, files: bool) -> String {
    let toks = tokens(text);
    [Cue::Counted("number"), Cue::Counted("step"), Cue::Bullet, Cue::Bare]
        .into_iter()
        .find_map(|cue| cued(text, &toks, cue, files))
        .unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    fn format(text: &str) -> String {
        super::format(text, false)
    }

    fn unchanged(text: &str) {
        assert_eq!(format(text), text);
    }

    // The inputs are what Parakeet wrote for spoken lists (2026-12-21), punctuation and all.
    #[test]
    fn numbered_however_the_model_punctuates_it() {
        let want = "Here are the priorities for this week:\n1. Fix the login bug\n2. Ship the pricing page\n3. Call the bank";
        assert_eq!(format("Here are the priorities for this week. Number 1, fix the login bug. Number 2, ship the pricing page. Number 3, call the bank."), want);
        assert_eq!(format("Here are the priorities for this week. Number 1: Fix the login bug. Number 2: Ship the pricing page. Number 3: Call the bank."), want);
        assert_eq!(format("Number 1 Buy Milk Number 2 Call Sam Number 3 Book the Flight."), "1. Buy Milk\n2. Call Sam\n3. Book the Flight");
        assert_eq!(format("Step 1. Open the settings. Step 2. Choose a microphone. Step 3. Press save."), "1. Open the settings\n2. Choose a microphone\n3. Press save");
        assert_eq!(format("Number one, the invoice, and number two, the contract."), "1. The invoice\n2. The contract");
    }

    #[test]
    fn counting_without_a_word_for_it_takes_three() {
        assert_eq!(
            format("Three things. One, the build is broken. Two, the tests are slow. Three, nobody owns the deploy."),
            "Three things:\n1. The build is broken\n2. The tests are slow\n3. Nobody owns the deploy"
        );
        unchanged("There are two reasons. One, it's just what they're used to. Two, they were slower to adopt it.");
        unchanged("One, two, three, testing.");
        unchanged("Pick 1, 2, or 3.");
    }

    #[test]
    fn bullets() {
        assert_eq!(
            format("Bullet point, review the landing page, bullet point, send Austin the deck, bullet point, prep for Monday."),
            "- Review the landing page\n- Send Austin the deck\n- Prep for Monday"
        );
        assert_eq!(format("Things to pack, bullet, passport, bullet, charger, next bullet, headphones."), "Things to pack:\n- Passport\n- Charger\n- Headphones");
        unchanged("Also give me bullet points of how this will be beneficial.");
        unchanged("Bullet point three is wrong, and bullet point four is late.");
    }

    #[test]
    fn commas_alone_are_not_a_list() {
        unchanged("Shopping list, milk, eggs, coffee, and bread.");
        unchanged("Task list, as of today, according to Sam, is outdated.");
    }

    #[test]
    fn a_shortened_word_does_not_end_the_item() {
        for (said, want) in [
            ("Number 1, review the doc. Number 2, call Dr. Smith about the contract.", "1. Review the doc\n2. Call Dr. Smith about the contract"),
            ("Number 1, check the logs. Number 2, compare iOS vs. Android performance.", "1. Check the logs\n2. Compare iOS vs. Android performance"),
            ("Number 1, check the logs. Number 2, fix bugs, e.g. login crashes.", "1. Check the logs\n2. Fix bugs, e.g. login crashes"),
            ("Number 1, bring chairs, cups, etc. Number 2, bring tables.", "1. Bring chairs, cups, etc.\n2. Bring tables"),
            ("Number 1, meet at 5 p.m. Number 2, go home.", "1. Meet at 5 p.m.\n2. Go home"),
            ("Number 1, go home. Number 2, meet at 5 p.m. Let me know.", "1. Go home\n2. Meet at 5 p.m.\n\nLet me know."),
            ("Number 1, call Acme Inc. Number 2, call Beta Ltd.", "1. Call Acme Inc.\n2. Call Beta Ltd."),
        ] {
            assert_eq!(format(said), want);
        }
    }

    #[test]
    fn a_count_inside_a_sentence_is_not_an_item() {
        unchanged("Step 1. It took all morning. Later that day we looked at Step 2. That one was easy.");
        unchanged("Step 1, as I mentioned, is done. We still need to finish Step 2, though.");
        unchanged("Number 1, I think we should wait. Also check Number 2, Jeff.");
        unchanged("Number 1 Priority is speed. Number 2 Priority is cost.");
        unchanged("Step 1. Do this.\n\nBy the way, remember.\n\nStep 2. Do that.");
        assert_eq!(format("Number 1, check the build. Finally, number 2, ship it."), "1. Check the build\n2. Ship it");
    }

    #[test]
    fn what_follows_the_list_is_not_in_it() {
        assert_eq!(
            format("Number 1, search is broken. Number 2, login is slow. Let me know what you think."),
            "1. Search is broken\n2. Login is slow\n\nLet me know what you think."
        );
        assert_eq!(format("Number 1, search. Number 2, login.\n\nThanks,\nJeff"), "1. Search\n2. Login\n\nThanks,\nJeff");
        assert_eq!(format("Number 1, search.\nNumber 2, login."), "1. Search\n2. Login");
        // items of several sentences: the last may have several too
        assert_eq!(
            format("Number 1. Login is slow. It takes 10 seconds. Number 2. Search is broken. It finds nothing."),
            "1. Login is slow. It takes 10 seconds.\n2. Search is broken. It finds nothing."
        );
    }

    #[test]
    fn talk_of_numbers_stays_prose() {
        unchanged("My number one priority is speed and number two is cost.");
        unchanged("Number one is speed, number two is cost.");
        unchanged("So that's step one. Step two would be builds in VS Code.");
        unchanged("Number 2, then number 1.");
        unchanged("One, a handoff with those. Two optional follow-ups.");
        unchanged("First, open the settings. Second, choose a microphone. Third, press save.");
        unchanged("Number 1.");
        unchanged("");
        unchanged("\n");
    }

    #[test]
    fn an_item_can_be_a_snippet() {
        assert_eq!(format("Number 1, \u{E000}. Number 2, call Zoë."), "1. \u{E000}\n2. Call Zoë");
    }
}
