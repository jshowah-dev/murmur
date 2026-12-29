Reliability, idle efficiency, and a 33% smaller macOS app bundle.

- **Idle battery & responsiveness:** Murmur no longer resamples mic audio or repaints the resting pill when idle, switches the event loop to event-driven waits, and overlaps the 100 ms key-release tail with caret lookup.
- **Cleanup & browser fixes:** non-ASCII currency/punctuation after time prepositions no longer panics cleanup, unpunctuated "Scratch that" and browser/Electron fields work reliably via macOS text-marker fallback, and back-to-back dictations can no longer cross-wire.
- **Audio, clipboard & multi-monitor safety:** macOS speaker muting restores linked stereo channels cleanly, Windows keeps exact-endpoint unmute and preserves autostart across silent updates, clipboard writes are marked transient on macOS and preserve pending restores on write errors, and overlays scale dynamically across monitors.
- **Smaller bundle:** dropped unused `sherpa-onnx-cxx-api` libraries and stripped release dylibs (macOS app bundle 51 MB -> 34 MB), with `Murmur.app` notarized and stapled before DMG packaging.
