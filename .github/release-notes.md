## Fixes

- **No capital after a pause mid-sentence.** After a long pause, the model could start the rest of the sentence with a capital ("because the Spring is squeaking again"). The split check from 0.5.38 now also runs when the words after a pause start with a capital, and lowercases them when the model hears one sentence across the pause. Names and "I" keep their capital. Replayed: "I was going to call the guy who fixed our garage door last spring because the … spring is squeaking again." (a 2 s pause after "because the").
