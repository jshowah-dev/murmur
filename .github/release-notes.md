## Fixes

- **"Everyone" no longer comes out as "every 1".** After "every", "any", "some" or "no", a lone 1 the speech model wrote as a digit is now "everyone", "anyone", "someone" or "no one" ("every one of them" keeps its space; "every 1 hour" keeps the digit).
- **"Auto open" no longer comes out as "otto open".** Before a feature word such as open, save, update or fill, "otto" is written "auto"; Otto the name is left alone.
- **A stumble the model spells as nonsense is dropped.** Two short made-up words that sound like the start of the next word ("the dach sh dictionary") are a false start, and go.

Replayed through the full cleanup pipeline: "I guess I can just do the corrections and get those in the dach sh dictionary." and "With this new version, otto open it for every 1 under all circumstances, but allow them to dismiss it. And prompt them again after 30 days if they have not added the app as a shortcut."

## New

- **An accuracy record of your own speech, if you want one.** With `keep_corpus = true`, each dictation's heard and pasted text, and every fix you make with Shift and the key, goes into `corpus.jsonl` beside your settings. It never leaves your computer, and a replay test measures how often the pasted text was wrong and whether a change fixes your real mistakes.
