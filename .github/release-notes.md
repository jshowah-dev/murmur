## Improvements & Fixes

- **Update progress stays visible while you dictate.** The menu also shows the download percentage, and About shows when an update is already running. If the download finishes mid-dictation, Murmur waits until your words land before restarting.
- **Cut-off false starts that diverge on the last letter are now dropped.** An uncommon stumble that shares the word's stem right before the finished word ("reduct reduced") is cleaned up automatically, and the local AI polish pass can also drop adjacent shared-stem false starts ("reduction reduced") without needing a spoken correction marker.

Replayed through the full cleanup pipeline: "Yeah, this is a good first draft. Thank you. I want a tighter cut, at least 200 words reduct reduced." (raw: "I want a tighter cut, at least two hundred words reduct reduced.")
