//! Replays your own dictations (corpus.jsonl, kept when `keep_corpus` is on) through today's
//! cleanup rules with your dictionary, snippets and config:
//!   cargo test --release --test corpus_replay -- --ignored --nocapture
//! It reports how many fix-last corrections the rules now get right, and every dictation whose
//! text would come out differently from what was pasted. The AI rewrite and the names read off the
//! screen are not replayed.

use murmur_lib::{cleanup, config::Config, corpus, dictionary::Dictionary, snippets::{self, Snippets}};

#[test]
#[ignore = "reads your own corpus.jsonl"]
fn replay_corpus() {
    let p = corpus::path();
    let items = match corpus::load(&p) {
        Ok(items) => items,
        Err(e) => {
            eprintln!("{}: {e}; set keep_corpus = true in config.toml and dictate for a while", p.display());
            return;
        }
    };
    let cfg = Config::load_or_create().expect("config.toml");
    let dict = Dictionary::load_or_seed().expect("dictionary.toml");
    let snips = Snippets::load_stamped(&snippets::path()).map(|(s, _)| s).unwrap_or_default();
    let (mut fixes, mut right, mut changed) = (0, 0, 0);
    for item in &items {
        let now = cleanup::clean(&item.raw, &dict, &snips, &cfg, corpus::profile(item));
        if let Some(want) = &item.fixed {
            fixes += 1;
            if &now == want {
                right += 1;
            } else {
                eprintln!("WRONG\n  heard: {}\n  now:   {now}\n  want:  {want}", item.raw);
            }
        } else if now != item.cleaned {
            changed += 1;
            eprintln!("CHANGED\n  heard: {}\n  was:   {}\n  now:   {now}", item.raw, item.cleaned);
        }
    }
    eprintln!(
        "\n{} dictations, {fixes} corrected with fix-last ({:.1}%): {right} now right, {} still wrong; {changed} uncorrected would change",
        items.len(),
        100.0 * fixes as f64 / items.len().max(1) as f64,
        fixes - right
    );
}
