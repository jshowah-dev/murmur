//! Shaping for the chat and code profiles, applied to the finished text and again after the AI
//! rewrite, which can put back what these take out.

use crate::context::Profile;

/// Words that end in a full stop of their own.
const DOTTED: &[&str] = &["etc", "inc", "ltd", "jr", "sr", "vs"];

/// A one-sentence chat message without its full stop, the way people type them. Longer messages,
/// questions and lists are left as they are.
fn casual(text: &str) -> &str {
    let Some(short) = text.strip_suffix('.') else { return text };
    let last = short.rsplit(char::is_whitespace).next().unwrap_or(short);
    let dotted = last.contains('.') || DOTTED.contains(&last.to_lowercase().as_str());
    let one_sentence = !short.is_empty() && !short.contains('\n') && !short.split_whitespace().any(|t| t.ends_with(['.', '!', '?']));
    if dotted || !one_sentence { text } else { short }
}

/// `text` led by the full stop the previous dictation gave up, when this one carries on the same
/// chat message: "Sounds good" then "See you at 3" reads "Sounds good. See you at 3".
pub fn resume(before: Option<char>, dropped: Option<char>, text: String) -> String {
    let carries_on = dropped.is_some() && before == dropped && text.trim_start().starts_with(char::is_alphanumeric);
    if carries_on { format!(". {}", text.trim_start()) } else { text }
}

pub fn apply(text: &str, profile: Profile, code_names: &[String]) -> String {
    match profile {
        Profile::Chat => casual(text).to_string(),
        Profile::Code => crate::code_names::apply(text, code_names),
        Profile::Email | Profile::Plain => text.to_string(),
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
    fn a_second_dictation_gives_the_full_stop_back() {
        assert_eq!(resume(Some('d'), Some('d'), " See you at 3".into()), ". See you at 3");
        assert_eq!(resume(None, Some('d'), "See you at 3".into()), "See you at 3", "the message was sent");
        assert_eq!(resume(Some('d'), None, "see you".into()), "see you", "nothing was dropped");
        assert_eq!(resume(Some('x'), Some('d'), "See you".into()), "See you", "something was typed after it");
    }
}
