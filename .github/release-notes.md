## Fixes

- **"a new line" stays words.** After "a", "an" or "the", "new line" and "new paragraph" are text, not breaks. Replayed through cleanup: "Add a new line item for the HAWB." and "Start the new paragraph with the date."
- **No ",." after a filler.** "I think, um. Yes." now comes out "I think. Yes."
- **One-word AI corrections are kept.** "Ship it today, sorry, Friday." rewritten to "Ship it Friday." was thrown away because the last three words differed; the check now covers only the words after the last correction word.
- **Fix-last learns capital fixes.** Correcting "murmur" to "Murmur" adds the term, so it's capitalized from then on. Common words are left alone.
- **Two-word dictionary terms match in any case.** "showah co" now becomes "Showah Co" without a spoken form.
- **Speakers come back after an error.** An error mid-dictation no longer leaves the output muted.
