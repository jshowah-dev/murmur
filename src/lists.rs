//! Spoken lists: "Number one, … Number two, …" becomes a numbered list and "Bullet, … Bullet, …" a
//! bulleted one, as does a named list of short items ("Shopping list, milk, eggs, and bread").
//! Runs on tidied text, before snippet placeholders are restored. Prose is left alone unless it
//! counts from one in order, with a pause or a capital where the speech model puts one.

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

/// What a list can be called for its commas alone to make it one.
const NAMED: &[&str] = &["shopping", "grocery", "packing", "to do", "todo", "to-do", "task", "reading", "guest", "wish"];

/// Openers of a sentence that only mentions the list: "Shopping list. We need milk, eggs, bread."
const NOT_AN_ITEM: &[&str] = &["i", "we", "you", "it", "he", "she", "they", "there", "that", "this", "is", "i'm", "we're", "it's", "please"];

const ITEM_MAX_WORDS: usize = 6;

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
    // said without a pause, the model still writes "Number 1 Buy Milk Number 2 Call Sam"
    let titled = cue != Cue::Bare && capital(toks[i].s);
    let joined = n > 1 && i > 0 && matches!(bare(toks[i - 1].s).as_str(), "and" | "then" | "finally");
    let paused = toks[i + len - 1].s.ends_with([',', '.', ':', ';']);
    let next = toks.get(i + len)?;
    ((toks[i].opens || titled || joined) && (paused || (titled && capital(next.s)))).then_some(len)
}

fn has_words(s: &str) -> bool {
    s.chars().any(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
}

fn ends_sentence(tok: &str) -> bool {
    tok.ends_with(['.', '!', '?'])
}

/// More than one sentence: a mark that ends one, with more after it.
fn several_sentences(s: &str) -> bool {
    let toks: Vec<&str> = s.split_whitespace().collect();
    toks.iter().rev().skip(1).any(|t| ends_sentence(t))
}

/// The words between two cues, without the "and" that led into the next one.
fn before_cue(s: &str) -> &str {
    let mut s = s.trim();
    while let Some((head, last)) = s.rsplit_once(char::is_whitespace) {
        if !matches!(last.to_lowercase().as_str(), "and" | "then" | "finally") {
            break;
        }
        s = head.trim_end();
    }
    s
}

fn capitalise(s: &str) -> String {
    if crate::code_names::opens_with_file(s) {
        return s.to_string();
    }
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// One item on one line. A single sentence loses its full stop; several keep theirs.
fn item(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_end_matches([',', ';', ' ']);
    let s = if several_sentences(s) || s.ends_with("..") { s } else { s.strip_suffix('.').unwrap_or(s) };
    capitalise(s)
}

/// `text` split after its first sentence.
fn first_sentence(text: &str) -> (&str, &str) {
    let end = tokens(text).iter().find(|t| ends_sentence(t.s)).map_or(text.len(), |t| t.at + t.s.len());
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

fn cued(text: &str, toks: &[Token], cue: Cue) -> Option<String> {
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
    if !said.iter().all(|s| has_words(s)) {
        return None;
    }
    let items: Vec<String> = said.into_iter().map(item).collect();
    Some(assemble(&text[..marks[0].from], &items, cue != Cue::Bullet, after, rest))
}

/// "Shopping list, milk, eggs, and bread." at the start of a dictation.
fn named(text: &str, toks: &[Token]) -> Option<String> {
    let k = toks.iter().take(4).position(|t| bare(t.s) == "list")?;
    let head = &toks[k];
    let name = toks[..k].iter().map(|t| t.s.to_lowercase()).collect::<Vec<_>>().join(" ");
    let name = name.strip_prefix("my ").unwrap_or(&name);
    if !NAMED.contains(&name) || !head.s.ends_with([',', '.', ':']) {
        return None;
    }
    let end = head.at + head.s.len();
    let body = text[end..].trim_start_matches(' ');
    let (body, rest) = body.split_at(body.find('\n').unwrap_or(body.len()));
    let (body, after) = first_sentence(body);
    let mut said: Vec<&str> = body.split(',').map(str::trim).collect();
    if let Some(last) = said.last_mut() {
        *last = last.strip_prefix("and ").unwrap_or(last);
    }
    let short = |s: &&str| has_words(s) && s.split_whitespace().count() <= ITEM_MAX_WORDS;
    let prose = said.first().and_then(|s| s.split_whitespace().next()).is_some_and(|w| NOT_AN_ITEM.contains(&bare(w).as_str()));
    if said.len() < 3 || prose || !said.iter().all(short) {
        return None;
    }
    let items: Vec<String> = said.into_iter().map(item).collect();
    Some(assemble(&text[..end], &items, false, after, rest))
}

pub fn format(text: &str) -> String {
    let toks = tokens(text);
    [Cue::Counted("number"), Cue::Counted("step"), Cue::Bullet, Cue::Bare]
        .into_iter()
        .find_map(|cue| cued(text, &toks, cue))
        .or_else(|| named(text, &toks))
        .unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::format;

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
    fn a_named_list_needs_only_its_commas() {
        assert_eq!(format("Shopping list, milk, eggs, coffee, bananas, and washing up liquid."), "Shopping list:\n- Milk\n- Eggs\n- Coffee\n- Bananas\n- Washing up liquid");
        unchanged("Shopping list. We need milk, eggs, and coffee.");
        unchanged("Skills list, connectors, and startup size.");
        unchanged("Here's the radius prayer list so far.");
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
