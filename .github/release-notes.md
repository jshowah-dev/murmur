## Improvements & Fixes

- Murmur now writes “Opus 5” when the speech model returns “Opus V”. The same fix applies to Sonnet, Haiku and Fable.
- Mixed spoken and written decimal digits stay together. “It took five point 2 five seconds.” becomes “It took 5.25 seconds.”
- Filler-only dictations leave the clipboard and selected text alone. Live captions keep the first visible word when it fits exactly.
- Screen-name matching is faster. Murmur avoids copying the whole dictionary, the final chunk’s audio tail and, on Mac, the full text of large documents during name lookup.
- Settings edits preserve unrelated lines when comments contain brackets or hotkey names are quoted.
- Setup detects incomplete speech models and can restore a missing voice detector separately. Murmur checks cached downloads before reuse and reads installer details from the matching release asset.

Replayed “Are you using Opus V or Opus 5.5 as a reviewer?” through the full cleanup pipeline and verified it produces “Are you using Opus 5 or Opus 5.5 as a reviewer?”
