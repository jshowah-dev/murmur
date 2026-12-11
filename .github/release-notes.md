## Improvements & Fixes

- **Lower memory use during long dictations.** Murmur discards audio once it no longer needs it for speech detection. Live preview keeps only the latest eight seconds of audio, and the voice detector now unloads with the speech model after the configured idle period.
- **Faster dictionary and snippet editors.** Large lists take less time to check for duplicates as you type. Murmur also does less work to match words and phrases during dictation.
- **Less background work.** Murmur reuses microphone buffers and checks fewer keys while idle. On Windows, the voice meter now updates once per frame. On macOS, Murmur releases temporary interface objects after each frame.
