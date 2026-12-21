//! File names and identifiers spelled the way the code on screen spells them: "todo list dot tsx"
//! gets "TodoList.tsx" when that's in the window, "the parse date function" gets "parseDate".

/// Most names kept from one window.
const MAX: usize = 500;

/// A two-word identifier is often just two words ("the file name is wrong"), so it's taken for
/// one only beside a word like these.
const KINDS: &[&str] = &[
    "function", "method", "class", "struct", "enum", "trait", "interface", "component", "hook", "variable", "constant", "field", "property", "prop",
    "parameter", "param", "argument", "type", "table", "column", "setting", "flag", "key", "module", "file", "folder", "endpoint", "test",
];

/// "parseDate" → parse, Date; "MAX_LOG_BYTES" → MAX, LOG, BYTES; "HTTPServer" → HTTP, Server.
fn parts(name: &str) -> usize {
    let c: Vec<char> = name.chars().collect();
    let starts = |i: usize| {
        c[i].is_alphanumeric()
            && (i == 0
                || !c[i - 1].is_alphanumeric()
                || (c[i].is_uppercase() && (c[i - 1].is_lowercase() || c.get(i + 1).is_some_and(|n| n.is_lowercase()))))
    };
    (0..c.len()).filter(|&i| starts(i)).count()
}

fn is_file(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        stem.len() >= 2 && stem.chars().any(char::is_alphabetic) && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.starts_with(|c: char| c.is_ascii_lowercase())
    })
}

/// True when `text` opens with a file name, which keeps its lowercase first letter in a sentence.
pub fn opens_with_file(text: &str) -> bool {
    text.split_whitespace().next().is_some_and(|t| is_file(t.trim_end_matches(|c: char| !c.is_alphanumeric())))
}

/// The letters and digits alone, which is all that speaking a name keeps of it.
fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The file names and multi-word identifiers in `text`, each once.
pub fn find(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tok in text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))) {
        let tok = tok.trim_matches(['.', '-']);
        let name = tok.is_ascii() && tok.len() <= 60 && tok.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        if name && (is_file(tok) || (!tok.contains(['.', '-']) && parts(tok) >= 2)) && seen.insert(tok) {
            out.push(tok.to_string());
            if out.len() == MAX {
                break;
            }
        }
    }
    out
}

/// `text` with the names it speaks spelled as in `names`.
pub fn apply(text: &str, names: &[String]) -> String {
    if names.is_empty() {
        return text.to_string();
    }
    let mut spelled: std::collections::HashMap<String, (usize, Option<&str>)> = std::collections::HashMap::new();
    for n in names {
        // `user_profile.rs` beats `userprofile.rs`: it shows the words that were said. `parse_date`
        // and `parseDate` both on screen: no telling which was meant
        let words = parts(n);
        let best = spelled.entry(key(n)).or_insert((words, Some(n)));
        if words > best.0 {
            *best = (words, Some(n));
        } else if words == best.0 && best.1 != Some(n) {
            best.1 = None;
        }
    }
    let toks: Vec<(usize, &str)> = text.split_whitespace().map(|s| (s.as_ptr() as usize - text.as_ptr() as usize, s)).collect();
    let core = |i: usize| toks[i].1.trim_end_matches(|c: char| !c.is_alphanumeric());
    let kind = |i: Option<usize>| i.and_then(|i| toks.get(i)).is_some_and(|(_, t)| KINDS.contains(&key(t).as_str()));
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < toks.len() {
        let mut joined = String::new();
        let mut hit = None;
        for k in i..toks.len().min(i + 8) {
            // a name isn't said across a pause, a line or a bracket
            if !toks[k].1.starts_with(char::is_alphanumeric) || (k > i && (core(k - 1) != toks[k - 1].1 || text[toks[k - 1].0..toks[k].0].contains('\n'))) {
                break;
            }
            joined.push_str(&key(core(k)));
            if let Some((_, Some(name))) = spelled.get(&joined) {
                let sure = if is_file(name) { core(k).contains('.') } else { parts(name) >= 3 || kind(i.checked_sub(1)) || kind(Some(k + 1)) };
                if sure {
                    hit = Some((k, *name));
                }
            }
        }
        if let Some((k, name)) = hit {
            out.push_str(&text[copied..toks[i].0]);
            out.push_str(name);
            copied = toks[k].0 + core(k).len();
            i = k;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(s: &str) -> Vec<String> {
        find(s)
    }

    #[test]
    fn finds_files_and_identifiers_not_prose() {
        let screen = "src/config.rs:12 pub small_numbers_as_digits: bool // see TodoList.tsx, parseDate() and v0.5.47. Follow-ups e.g. later. HTTPServer id";
        assert_eq!(names(screen), ["config.rs", "small_numbers_as_digits", "TodoList.tsx", "parseDate", "HTTPServer"]);
    }

    #[test]
    fn files_take_the_spelling_on_screen() {
        let n = names("TodoList.tsx cleanup.rs");
        assert_eq!(apply("Open to do list.tsx, then clean up.rs.", &n), "Open TodoList.tsx, then cleanup.rs.");
        assert_eq!(apply("Cleanup.rs is long.", &n), "cleanup.rs is long.");
        assert_eq!(apply("Then clean up the to do list.", &n), "Then clean up the to do list.");
    }

    #[test]
    fn long_identifiers_are_unmistakable_and_short_ones_need_a_kind() {
        let n = names("small_numbers_as_digits parseDate fileName");
        assert_eq!(apply("Turn on small numbers as digits.", &n), "Turn on small_numbers_as_digits.");
        assert_eq!(apply("Fix the parse date function.", &n), "Fix the parseDate function.");
        assert_eq!(apply("The file name is wrong.", &n), "The file name is wrong.");
        assert_eq!(apply("Rename the field file name", &n), "Rename the field fileName");
        assert_eq!(apply("Small numbers. As digits.", &n), "Small numbers. As digits.");
    }

    #[test]
    fn two_spellings_on_screen_leave_the_words() {
        let n = names("parse_date parseDate");
        assert_eq!(apply("Fix the parse date function.", &n), "Fix the parse date function.");
        for screen in ["userprofile.rs Userprofile.rs user_profile.rs", "user_profile.rs Userprofile.rs userprofile.rs"] {
            assert_eq!(apply("Open user profile.rs", &names(screen)), "Open user_profile.rs", "the one that shows the words");
        }
    }

    #[test]
    fn nothing_on_screen_or_nothing_said() {
        assert_eq!(apply("Fix it.\n", &[]), "Fix it.\n");
        assert_eq!(apply(" \n", &names("parseDate")), " \n");
        assert_eq!(apply("(See é the file.)", &names("a_b_c")), "(See é the file.)");
    }
}
