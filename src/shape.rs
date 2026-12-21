//! Shaping for the chat and code profiles. The AI rewrite can put back what it takes out, so
//! `after_rewrite` looks again.

use crate::context::Profile;

/// Words that end in a full stop of their own.
const DOTTED: &[&str] = &["etc", "inc", "ltd", "co", "corp", "jr", "sr", "vs"];

/// A one-sentence chat message without its full stop, the way people type them. Longer messages,
/// questions and lists are left as they are.
fn casual(text: &str) -> &str {
    let Some(short) = text.strip_suffix('.') else { return text };
    let last = short.rsplit(char::is_whitespace).next().unwrap_or(short);
    let dotted = last.contains('.') || DOTTED.contains(&last.to_lowercase().as_str());
    let one_sentence = !short.is_empty() && !short.contains('\n') && !short.split_whitespace().any(|t| t.ends_with(['.', '!', '?']));
    if dotted || !one_sentence { text } else { short }
}

pub fn apply(text: &str, profile: Profile, code_names: &[String]) -> String {
    match profile {
        Profile::Chat => casual(text).to_string(),
        Profile::Code => crate::code_names::apply(text, code_names),
        Profile::Email | Profile::Plain => text.to_string(),
    }
}

/// `text`, the AI's version of `before`, with the shaping it undid. Measured against `before`, so
/// a snippet that ends in a full stop or holds a file name stays as saved.
pub fn after_rewrite(before: &str, text: &str, profile: Profile) -> String {
    match profile {
        Profile::Chat if !before.ends_with('.') => casual(text).to_string(),
        Profile::Code => crate::code_names::apply(text, &crate::code_names::find(before)),
        _ => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_one_line_message_loses_its_full_stop() {
        assert_eq!(casual("Sounds good."), "Sounds good");
        for same in ["Are you there?", "Yes!", "Sounds good. See you at 3.", "Wait...", "It's at 5 p.m.", "Bring chairs, cups, etc.", "Hi\nthere.", "", "."] {
            assert_eq!(casual(same), same);
        }
    }

    #[test]
    fn the_ai_rewrite_cannot_undo_the_shaping_or_touch_a_snippet() {
        assert_eq!(after_rewrite("Check the QA bill", "Check the QA build.", Profile::Chat), "Check the QA build");
        assert_eq!(after_rewrite("Check the QA bill Sent from Murmur.", "Check the QA build Sent from Murmur.", Profile::Chat), "Check the QA build Sent from Murmur.");
        assert_eq!(after_rewrite("cleanup.rs needs a QA bill.", "Cleanup.rs needs a QA build.", Profile::Code), "cleanup.rs needs a QA build.");
        assert_eq!(after_rewrite("The QA bill.", "The QA build.", Profile::Plain), "The QA build.");
    }
}
