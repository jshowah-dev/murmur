//! Words the speech model mixes up that no dictionary swap can settle: "Claude" and "cloud"
//! are both real, so the words around one decide which was meant. With no clue either way the
//! model's word stays. A clue word should point one way only: "Claude Console" and "cloud
//! console" are both said, so "console" is no clue.

/// One pair: the two spellings, and the neighbouring words that point to each.
struct Pair {
    name: &'static str,
    word: &'static str,
    /// a word right after that means the name: "Claude Code"
    name_next: &'static [&'static str],
    /// a word right before that means the name: "ask Claude"
    name_prev: &'static [&'static str],
    /// a word right after that means the word: "cloud storage"
    word_next: &'static [&'static str],
    /// a word right before that means the word: "private cloud"
    word_prev: &'static [&'static str],
    /// a word two before, with "the" between, that means the word: "in the cloud". "The" alone
    /// is no clue: "the Claude API" is as likely as "the cloud API".
    word_prev_the: &'static [&'static str],
}

const PAIRS: &[Pair] = &[Pair {
    name: "Claude",
    word: "cloud",
    name_next: &[
        "code", "opus", "sonnet", "haiku", "fable", "max", "app", "apps", "website", "session", "sessions", "plugin", "plugins",
        "subagent", "subagents", "mcp", "said", "says", "wrote", "writes", "thinks", "thought", "suggested", "suggests", "knows",
        "answered", "replied", "found", "missed", "fixed", "built", "added", "broke", "changed", "reviewed", "remembered",
        "understands", "understood",
    ],
    name_prev: &[
        "ask", "asked", "asking", "tell", "told", "telling", "thanks", "thank", "hey", "hi", "let", "prompt", "prompted", "prompting",
        "anthropic", "anthropic's",
    ],
    word_next: &[
        "storage", "computing", "infrastructure", "environment", "environments", "function", "functions", "hosting", "native", "sync",
        "backup", "backups", "vm", "vms", "region", "regions", "model", "models", "bucket", "buckets", "drive", "photos", "network",
        "networks", "security", "migration", "cover", "nine",
    ],
    word_prev: &["private", "public", "hybrid", "dark", "rain", "storm", "white", "grey", "gray"],
    word_prev_the: &["in", "into", "to", "from", "on", "onto", "off", "above", "behind", "through"],
}, Pair {
    // "auto open" heard as "otto open" (Jeff, 2026-12-03): a feature verb after it means "auto"
    name: "Otto",
    word: "auto",
    name_next: &[],
    name_prev: &[],
    word_next: &[
        "open", "opens", "opened", "save", "saves", "saved", "update", "updates", "updated", "fill", "fills", "filled", "correct",
        "corrects", "corrected", "complete", "completes", "start", "starts", "started", "launch", "launches", "play", "plays", "detect",
        "detects", "renew", "renews", "format", "formats", "scroll", "reply", "replies", "dismiss", "dismisses", "close", "closes",
        "sync", "syncs", "refresh", "refreshes", "archive", "archives", "delete", "deletes", "pilot", "mode", "generate", "generated",
    ],
    word_prev: &[],
    word_prev_the: &[],
}];

const CURLY: char = '\u{2019}';

/// A token's word, lowercased, with curly apostrophes made straight and its punctuation off.
fn core(tok: &str) -> String {
    tok.replace(CURLY, "'").trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase()
}

/// True when the token ends a clause, closing quotes and brackets aside: `said."` and `so).`
fn ends_clause(tok: &str) -> bool {
    tok.trim_end_matches(['"', '\'', '\u{201D}', CURLY, ')', ']']).ends_with(['.', ',', '!', '?', ';', ':'])
}

/// True when `a` and `b` are the two sides of one pair, in any case: an edit between them is
/// a context call, never a swap to learn.
pub fn paired(a: &str, b: &str) -> bool {
    PAIRS.iter().any(|p| (a.eq_ignore_ascii_case(p.name) && b.eq_ignore_ascii_case(p.word)) || (a.eq_ignore_ascii_case(p.word) && b.eq_ignore_ascii_case(p.name)))
}

/// Two-word mishearings of compound names where both words are common/paired:
/// "Claude Flair" / "cloud flare" -> "Cloudflare".
fn join_compounds(tokens: &[&str]) -> Vec<String> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if i + 1 < tokens.len() {
            let a = tokens[i];
            let b = tokens[i + 1];
            if !ends_clause(a) && matches!(core(a).as_str(), "claude" | "cloud") && matches!(core(b).as_str(), "flair" | "flare") {
                let lead = &a[..a.find(char::is_alphanumeric).unwrap_or(a.len())];
                let b_end = b.char_indices().rev().find(|(_, c)| c.is_alphanumeric()).map_or(0, |(idx, c)| idx + c.len_utf8());
                let trail = &b[b_end..];
                out.push(format!("{lead}Cloudflare{trail}"));
                i += 2;
                continue;
            }
        }
        out.push(tokens[i].to_string());
        i += 1;
    }
    out
}

/// After a Claude model name, read "V" as five, with or without a minor version
/// ("Opus V" -> "Opus 5", "Fable V two" -> "Fable 5.2").
fn fix_model_versions(tokens: &[&str]) -> Vec<String> {
    const MODELS: &[&str] = &["fable", "opus", "sonnet", "haiku"];
    const DIGITS: &[&str] = &["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        out.push(token.to_string());
        i += 1;
        let Some(trail) = tokens.get(i).and_then(|v| v.strip_prefix('V')) else { continue };
        if !MODELS.contains(&core(token).as_str()) || ends_clause(token) || trail.chars().any(char::is_alphanumeric) {
            continue;
        }
        i += 1;
        if trail.is_empty() && i < tokens.len() {
            let d = core(tokens[i]);
            let digit = DIGITS.iter().position(|w| *w == d).or_else(|| d.parse::<usize>().ok().filter(|n| *n < 10));
            if let Some(n) = digit {
                let suffix = &tokens[i][tokens[i].rfind(char::is_alphanumeric).map_or(0, |p| p + 1)..];
                out.push(format!("5.{n}{suffix}"));
                i += 1;
                continue;
            }
        }
        out.push(format!("5{trail}"));
    }
    out
}

/// `text` with each pair word spelled the way its neighbours say it was meant.
pub fn apply(text: &str) -> String {
    let mut tokens: Vec<&str> = text.split(' ').collect();
    let versioned;
    if text.contains(" V") {
        versioned = fix_model_versions(&tokens);
        tokens = versioned.iter().map(String::as_str).collect();
    }
    let merged;
    if tokens.iter().any(|t| t.as_bytes().windows(3).any(|w| w.eq_ignore_ascii_case(b"fla"))) {
        merged = join_compounds(&tokens);
        tokens = merged.iter().map(String::as_str).collect();
    }
    let mut out = String::with_capacity(text.len());
    for (i, token) in tokens.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(decide(&tokens, i).as_deref().unwrap_or(token));
    }
    out
}

/// The rewritten token at `i`, or None to leave it.
fn decide(tokens: &[&str], i: usize) -> Option<String> {
    let tok = tokens[i];
    let start = tok.find(char::is_alphanumeric)?;
    let end = tok[start..].find(|c: char| !c.is_alphanumeric()).map_or(tok.len(), |n| start + n);
    let (lead, body, rest) = (&tok[..start], &tok[start..end], &tok[end..]);
    let pair = PAIRS.iter().find(|p| body.eq_ignore_ascii_case(p.name) || body.eq_ignore_ascii_case(p.word))?;
    // "cloud's" keeps its ending; anything else after it is punctuation
    let after = rest.strip_prefix(['\'', CURLY]).and_then(|r| r.strip_prefix(['s', 'S'])).unwrap_or(rest);
    if after.starts_with(char::is_alphanumeric) {
        return None;
    }
    // neighbours skip the empty tokens double spaces leave, and stop at the clause's edge:
    // "the cloud. Claude said" splits at the period
    let next = if after.is_empty() { tokens[i + 1..].iter().find(|t| !t.is_empty()).map(|t| core(t)) } else { None };
    let before: Vec<&str> = tokens[..i].iter().rev().filter(|t| !t.is_empty()).take(2).copied().collect();
    let prev = before.first().filter(|t| !ends_clause(t)).map(|t| core(t));
    let prev2 = if prev.as_deref() == Some("the") { before.get(1).filter(|t| !ends_clause(t)).map(|t| core(t)) } else { None };
    let is = |w: &Option<String>, list: &[&str]| w.as_deref().is_some_and(|w| list.contains(&w));
    // the word after is the stronger clue: "in the Claude app" has "in the" before it but is the name
    let name = if is(&next, pair.name_next) {
        true
    } else if is(&next, pair.word_next) {
        false
    } else if is(&prev, pair.name_prev) {
        true
    } else if is(&prev, pair.word_prev) || is(&prev2, pair.word_prev_the) {
        false
    } else {
        return None;
    };
    let spelled = if name { pair.name } else { pair.word };
    // already that word: its case stays, so "Google Cloud" is left as written
    if body.eq_ignore_ascii_case(spelled) {
        return None;
    }
    // a sentence start is capitalised later, by tidy()
    Some(format!("{lead}{spelled}{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_and_agent_clues_mean_claude() {
        assert_eq!(apply("open cloud code and run it"), "open Claude code and run it");
        assert_eq!(apply("ask cloud to fix it"), "ask Claude to fix it");
        assert_eq!(apply("cloud said the tests pass"), "Claude said the tests pass");
        assert_eq!(apply("switch to cloud opus"), "switch to Claude opus");
        assert_eq!(apply("log in to the cloud app"), "log in to the Claude app");
        assert_eq!(apply("start a cloud session"), "start a Claude session");
        assert_eq!(apply("run it in the cloud sessions"), "run it in the Claude sessions");
        assert_eq!(apply("I'm on cloud max"), "I'm on Claude max");
        assert_eq!(apply("install the cloud plugin"), "install the Claude plugin");
        assert_eq!(apply("cloud fixed the bug"), "Claude fixed the bug");
        assert_eq!(apply("let cloud handle it"), "let Claude handle it");
        assert_eq!(apply("I prompted cloud twice"), "I prompted Claude twice");
    }

    #[test]
    fn infrastructure_clues_mean_cloud() {
        assert_eq!(apply("it runs in the Claude"), "it runs in the cloud");
        assert_eq!(apply("move it to Claude storage"), "move it to cloud storage");
        assert_eq!(apply("a private Claude, mostly"), "a private cloud, mostly");
        assert_eq!(apply("a Claude model or a local model"), "a cloud model or a local model");
        assert_eq!(apply("Claude models cost more"), "cloud models cost more");
        assert_eq!(apply("upload to a Claude bucket"), "upload to a cloud bucket");
        assert_eq!(apply("a dark Claude overhead"), "a dark cloud overhead");
        assert_eq!(apply("light through the Claude"), "light through the cloud");
        assert_eq!(apply("Claude cover all day"), "cloud cover all day");
        assert_eq!(apply("pushed it to the Claude yesterday"), "pushed it to the cloud yesterday");
    }

    #[test]
    fn the_word_after_beats_the_word_before() {
        assert_eq!(apply("in the cloud app"), "in the Claude app");
        assert_eq!(apply("ask Claude storage"), "ask cloud storage");
        assert_eq!(apply("ask Claude model"), "ask cloud model");
    }

    #[test]
    fn words_said_of_both_are_no_clue() {
        for s in [
            "the Claude Console", "the cloud console",
            "Claude costs too much", "run Claude instances", "the cloud API is down", "AWS Claude via Bedrock", "I like cloud",
        ] {
            assert_eq!(apply(s), s);
        }
    }

    #[test]
    fn a_possessive_is_matched_but_is_no_clue_itself() {
        assert_eq!(apply("the cloud's down again"), "the cloud's down again");
        assert_eq!(apply("ask cloud's opinion"), "ask Claude's opinion");
        assert_eq!(apply("ask cloud\u{2019}s opinion"), "ask Claude\u{2019}s opinion");
        assert_eq!(apply("in the Claude's shadow"), "in the cloud's shadow");
    }

    #[test]
    fn the_right_word_keeps_its_case() {
        assert_eq!(apply("Google Cloud storage"), "Google Cloud storage");
        assert_eq!(apply("use a private Cloud"), "use a private Cloud");
    }

    #[test]
    fn punctuation_ends_the_clue() {
        assert_eq!(apply("in the cloud. Claude said so"), "in the cloud. Claude said so");
        assert_eq!(apply("it was Claude, code reviewed"), "it was Claude, code reviewed");
        assert_eq!(apply("he said \"in the.\" Claude storage"), "he said \"in the.\" cloud storage");
        assert_eq!(apply("(ask.) cloud is fine"), "(ask.) cloud is fine");
    }

    #[test]
    fn keeps_punctuation_around_the_word() {
        assert_eq!(apply("ask (cloud)"), "ask (Claude)");
        assert_eq!(apply("ask cloud."), "ask Claude.");
        assert_eq!(apply("ask 'cloud'"), "ask 'Claude'");
    }

    #[test]
    fn double_spaces_do_not_hide_a_clue() {
        assert_eq!(apply("ask  cloud"), "ask  Claude");
        assert_eq!(apply("cloud  code"), "Claude  code");
    }

    #[test]
    fn a_sentence_start_is_left_for_tidy_to_capitalise() {
        assert_eq!(apply("Claude storage is cheap"), "cloud storage is cheap");
    }

    #[test]
    fn other_words_are_left_alone() {
        assert_eq!(apply("cloudy with clouds over Claudette and Jean-Claude"), "cloudy with clouds over Claudette and Jean-Claude");
    }

    #[test]
    fn paired_is_either_way_round_in_any_case() {
        assert!(paired("Claude", "cloud"));
        assert!(paired("CLOUD", "claude"));
        assert!(!paired("cloud", "crowd"));
    }

    #[test]
    fn claude_flair_and_cloud_flare_become_cloudflare() {
        // Jeff's corpus: "I meant Claude Flair."
        assert_eq!(apply("I meant Claude Flair."), "I meant Cloudflare.");
        assert_eq!(apply("deploy it to cloud flare"), "deploy it to Cloudflare");
    }

    #[test]
    fn a_v_after_a_model_name_is_five() {
        assert_eq!(apply("use Fable V 2, please"), "use Fable 5.2, please");
        assert_eq!(apply("use Fable V two."), "use Fable 5.2.");
        assert_eq!(apply("Opus V 1 is out"), "Opus 5.1 is out");
        assert_eq!(apply("Fable V is fast"), "Fable 5 is fast");
        assert_eq!(apply("Sonnet V, or Haiku V?"), "Sonnet 5, or Haiku 5?");
        assert_eq!(apply("Opus V"), "Opus 5");
        assert_eq!(apply("Opus V2 and Henry V"), "Opus V2 and Henry V");
        assert_eq!(apply("the V 2 chip"), "the V 2 chip");
        assert_eq!(apply("Fable, V 2"), "Fable, V 2");
    }
}
