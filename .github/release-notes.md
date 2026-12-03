## Under the hood

- **The log keeps the previous run.** A log past 1 MB used to be emptied at startup, losing what happened just before (an update, say). It now starts over and keeps the old one as murmur.log.1.
