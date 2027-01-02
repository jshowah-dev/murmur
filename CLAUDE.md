# CLAUDE.md — murmur

@AGENTS.md

- A transcription or formatting fix is done only when Jeff's exact failing sentence, added as a test case first, comes out right through the full cleanup pipeline. Unit tests of the parser alone don't count, and the release notes say which sentence was replayed.
- **Landing never releases.** A release still needs a `v*` tag, and the release build runs the tests. Pull requests from forks (outside contributors) and Dependabot stay pull requests.
