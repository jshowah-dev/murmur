//! File names spelled the way the text on screen spells them: "todo list dot tsx" gets
//! "TodoList.tsx" when that's in the window. Only names said with their extension: respelling
//! other identifiers turned "one at a time" into `one_at_a_time` (removed 2026-12-21).

/// Most names kept from one window.
const MAX: usize = 500;

const EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "rb", "go", "java", "kt", "swift", "c", "h", "cpp", "hpp", "cc", "cs", "php", "sql", "html",
    "css", "scss", "json", "jsonl", "yaml", "yml", "toml", "xml", "md", "mdx", "txt", "csv", "sh", "bash", "zsh", "ps1", "bat", "vue", "svelte", "astro",
    "graphql", "proto", "gradle", "prisma", "lock", "log", "ini", "conf", "plist", "ipynb", "lua", "dart", "scala", "tf", "pdf", "png", "jpg", "jpeg",
    "svg", "gif", "webp", "wav", "mp3", "mp4", "docx", "xlsx", "pptx",
];

/// Words said before a file name far more often than they're part of one: "test main.rs" is
/// `main.rs` when both that and `test_main.rs` are on screen.
const LEADS: &[&str] = &["test", "open", "edit", "check", "run", "fix", "see", "read", "update", "move", "delete", "rename", "use", "the", "a", "in", "and"];

/// The words a name is written with: "user_profile.rs" → user, profile, rs.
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

fn is_extension(s: &str) -> bool {
    EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(s))
}

/// The file name `tok` is or starts with. Apps run neighbouring labels together, so
/// "user_profile.rs2m" and "user_profile.rsModified" count up to the extension.
fn file_in(tok: &str) -> Option<&str> {
    let (stem, ext) = tok.rsplit_once('.')?;
    if stem.len() < 2 || !stem.contains(|c: char| c.is_alphabetic()) {
        return None;
    }
    if is_extension(ext) {
        return Some(tok);
    }
    let lower = ext.find(|c: char| !c.is_ascii_lowercase())?;
    (is_extension(&ext[..lower]) && ext[lower..].starts_with(|c: char| c.is_ascii_digit() || c.is_ascii_uppercase())).then(|| &tok[..stem.len() + 1 + lower])
}

fn word(tok: &str) -> &str {
    tok.trim_end_matches(|c: char| !c.is_alphanumeric())
}

fn is_file(tok: &str) -> bool {
    file_in(tok) == Some(tok)
}

/// True when `text` opens with a file name, which keeps its lowercase first letter in a sentence.
pub fn opens_with_file(text: &str) -> bool {
    text.split_whitespace().next().is_some_and(|t| is_file(word(t)))
}

/// True when `toks` open with a file name: "main.rs", "main dot rs", or one of `names` said in
/// several words. Anything else in front of a name is the sentence it's in: "the main.rs file".
pub fn says_file(toks: &[String], names: &[String]) -> bool {
    let mut toks = toks;
    while toks.get(1).is_some_and(|t| t.eq_ignore_ascii_case("slash")) {
        toks = toks.get(2..).unwrap_or_default();
    }
    let Some(first) = toks.first() else { return false };
    if is_file(word(first)) {
        return true;
    }
    if LEADS.contains(&key(first).as_str()) {
        return false;
    }
    let mut said = String::new();
    for (k, t) in toks.iter().take(8).enumerate() {
        let dotted = k > 0 && toks[k - 1].eq_ignore_ascii_case("dot") && is_extension(word(t));
        if dotted && k == 2 {
            return true;
        }
        if !t.eq_ignore_ascii_case("dot") {
            said.push_str(&key(t));
        }
        if (dotted || is_file(word(t))) && names.iter().any(|n| key(n) == said) {
            return true;
        }
        if word(t) != t {
            return false;
        }
    }
    false
}

/// The letters and digits alone, which is all that speaking a name keeps of it.
fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The file names in `text`, each once, the last ones first: a window's newest text is at the end.
pub fn find(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tok in text.rsplit(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))) {
        let tok = tok.trim_matches(['.', '-']);
        if let Some(name) = file_in(tok).filter(|n| n.is_ascii() && n.len() <= 60 && seen.insert(*n)) {
            out.push(name.to_string());
            if out.len() == MAX {
                break;
            }
        }
    }
    out
}

/// `text` with the file names it speaks spelled as in `names`.
pub fn apply(text: &str, names: &[String]) -> String {
    if names.is_empty() {
        return text.to_string();
    }
    let mut spelled: std::collections::HashMap<String, (usize, Option<&str>)> = std::collections::HashMap::new();
    for n in names {
        // `user_profile.rs` beats `userprofile.rs`: it shows the words that were said. `TodoList.tsx`
        // and `todo_list.tsx` both on screen: no telling which was meant
        let words = parts(n);
        let best = spelled.entry(key(n)).or_insert((words, Some(n)));
        if words > best.0 {
            *best = (words, Some(n));
        } else if words == best.0 && best.1 != Some(n) {
            // "Cleanup.rs is long" is `cleanup.rs` at the start of a sentence
            best.1 = best
                .1
                .filter(|b| {
                    let (mut bc, mut nc) = (b.chars(), n.chars());
                    match (bc.next(), nc.next()) {
                        (Some(x), Some(y)) => x.eq_ignore_ascii_case(&y) && bc.as_str() == nc.as_str(),
                        _ => false,
                    }
                })
                .map(|b| if b.starts_with(|c: char| c.is_ascii_lowercase()) { b } else { n });
        }
    }
    let toks: Vec<(usize, &str)> = text.split_whitespace().map(|s| (s.as_ptr() as usize - text.as_ptr() as usize, s)).collect();
    // where a name can begin in a token: past an opening quote or bracket, and past the folders
    let begins = |i: usize| {
        let t = word(toks[i].1);
        let lead = t.find(|c: char| c.is_alphanumeric() || c == '_').unwrap_or(t.len());
        t.rfind(['/', '\\']).map_or(lead, |slash| slash + 1)
    };
    // the end of the name said from token `i`, and its spelling
    let said = |i: usize| -> Option<(usize, &str)> {
        let mut joined = String::new();
        let mut hit = None;
        for k in i..toks.len().min(i + 8) {
            // a name isn't said across a pause or a line
            if k > i && (!toks[k].1.starts_with(char::is_alphanumeric) || word(toks[k - 1].1) != toks[k - 1].1 || text[toks[k - 1].0..toks[k].0].contains('\n')) {
                break;
            }
            let t = if k == i { &word(toks[k].1)[begins(k)..] } else { word(toks[k].1) };
            joined.push_str(&key(t));
            if let Some((_, Some(name))) = spelled.get(&joined).filter(|_| t.contains('.')) {
                hit = Some((k, *name));
            }
        }
        hit
    };
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < toks.len() {
        if let Some((k, name)) = said(i) {
            let only_leads = LEADS.contains(&key(toks[i].1).as_str()) && (i + 1..=k).any(|j| said(j).is_some());
            if !only_leads {
                out.push_str(&text[copied..toks[i].0 + begins(i)]);
                out.push_str(name);
                copied = toks[k].0 + word(toks[k].1).len();
                i = k;
            }
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_files_only_and_the_newest_first() {
        let screen = "src/config.rs:12 pub small_numbers_as_digits: bool // see TodoList.tsx, parseDate(), self.cfg, showah.co and v0.5.47. Follow-ups e.g. later.";
        assert_eq!(find(screen), ["TodoList.tsx", "config.rs"]);
        assert_eq!(find("README.MD UserProfile.svelte mp3.mp3"), ["mp3.mp3", "UserProfile.svelte", "README.MD"]);
        let noisy = (0..MAX + 20).map(|i| format!("f{i}.rs ")).collect::<String>() + "target_file.rs";
        assert_eq!(find(&noisy)[0], "target_file.rs", "the cap drops the oldest");
    }

    #[test]
    fn labels_run_together_with_a_name_are_cut_off() {
        assert_eq!(find("user_profile.rs2m\u{FFFC}lib.rsModified script.ps1 main.rsx"), ["script.ps1", "lib.rs", "user_profile.rs"]);
    }

    #[test]
    fn files_take_the_spelling_on_screen() {
        let n = find("TodoList.tsx cleanup.rs");
        for (said, want) in [
            ("Open to do list.tsx, then clean up.rs.", "Open TodoList.tsx, then cleanup.rs."),
            ("Cleanup.rs is long.", "cleanup.rs is long."),
            ("Open src/todo list.tsx.", "Open src/TodoList.tsx."),
            ("Check (clean up.rs) and \"todo list.tsx\" next.", "Check (cleanup.rs) and \"TodoList.tsx\" next."),
            ("Then clean up the to do list.", "Then clean up the to do list."),
            ("Clean up. Rs", "Clean up. Rs"),
        ] {
            assert_eq!(apply(said, &n), want);
        }
        assert_eq!(apply("See _layout.tsx.", &find("_layout.tsx")), "See _layout.tsx.");
    }

    #[test]
    fn ordinary_words_are_never_respelled() {
        let n = find("one_at_a_time keep_on_top is_empty parseDate OpenInEditor test_main.rs main.rs");
        for same in ["Fix them one at a time.", "Always keep on top of this.", "This field is empty.", "Fix the test. Parse date strings.", "I want to open in editor.", "Please test main.rs."] {
            assert_eq!(apply(same, &n), same);
        }
    }

    #[test]
    fn the_spelling_that_shows_the_words_wins_and_a_tie_leaves_them() {
        for screen in ["userprofile.rs Userprofile.rs user_profile.rs", "user_profile.rs Userprofile.rs userprofile.rs"] {
            assert_eq!(apply("Open user profile.rs", &find(screen)), "Open user_profile.rs");
        }
        assert_eq!(apply("Open user profile.rs", &find("user_profile.rs user-profile.rs")), "Open user profile.rs");
        for screen in ["Cleanup.rs cleanup.rs", "cleanup.rs Cleanup.rs"] {
            assert_eq!(apply("Open clean up.rs", &find(screen)), "Open cleanup.rs");
        }
    }

    #[test]
    fn nothing_on_screen_or_nothing_said() {
        assert_eq!(apply("Fix it.\n", &[]), "Fix it.\n");
        assert_eq!(apply(" \n", &find("a_b.rs")), " \n");
        assert_eq!(apply("(See é the / file.)", &find("a_b.rs")), "(See é the / file.)");
        assert_eq!(apply("open file", &["élan.rs".into(), "Élan.rs".into(), String::new()]), "open file");
    }

    #[test]
    fn a_file_name_is_known_by_its_extension() {
        assert!(opens_with_file("main.rs is long"));
        for not in ["showah.co is live", "u.s.a. won", "ph.d. students", "mr.smith called", "hello.world is", ""] {
            assert!(!opens_with_file(not), "{not}");
        }
        let toks = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let names = ["user_profile.rs".to_string()];
        for yes in ["main.rs", "main dot rs needs", "src slash main dot rs", "user profile dot rs needs", "user profile.rs."] {
            assert!(says_file(&toks(yes), &names), "{yes}");
        }
        for no in ["dot rs", "okay, main.rs", "showah.co yesterday.", "the main.rs file", "the dot rs", "look at user profile dot rs", "todo list dot rs", "src slash"] {
            assert!(!says_file(&toks(no), &names), "{no}");
        }
    }
}
