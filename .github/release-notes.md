
## Fixes

- **The microphone notice on a Mac points to the right place.** It said to check Windows privacy settings; it now names System Settings › Privacy & Security › Microphone.
- **A snippets.toml that's briefly locked is read again.** A save caught mid-write, or a scanner holding the file, used to leave your edit unloaded until the next save. The next dictation now tries again, as the dictionary already does.

## Under the hood

- **Edit no longer asks the app in front about its window.** The lookups a dictation uses to format its text were also run for an edit, which never used them.
- **A settings window that quits early is cleaned up.** Murmur waits for it even when it couldn't hand the window its request.
