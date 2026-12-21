This release makes the text formatting added in v0.5.48 more careful.

- **Code apps: file names only.** Say the extension ("user profile dot rs") and the name is spelled as it is on screen, including after a folder, in brackets or in quotes. Function and variable names are no longer respelled: it turned "one at a time" into `one_at_a_time` when that was on screen.
- **Lists** no longer break at "Dr.", "vs." or "p.m.", and "Step 2" in the middle of a sentence no longer starts an item. Commas alone ("shopping list, eggs, milk") no longer make a list.
- **Chat:** the final full stop is still dropped from a one-sentence message, but Murmur no longer adds one back when you carry on. Web pages that only mention Slack or Messenger in their title aren't treated as chat.
- **Saved history** stops at once when you turn it off, even if the file can't be deleted. Turning it off also clears the History window, so nothing you deleted is saved again if you turn it back on. The file is kept to its limit while Murmur runs.

Replayed through the full cleanup: "user profile dot rs" in T3 Code, with the name on screen in more than one spelling.
