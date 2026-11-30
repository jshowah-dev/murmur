
## Faster

- **Dictation keeps its speed while the Mac is busy.** Murmur's speech recognition now outranks other apps' background work, so a build or a render running beside it no longer slows your text down. Six seconds of speech beside ten busy processes: 290 ms before, 181 ms now.
- **The key release is noticed sooner.** Murmur checks the key every 5 ms while you dictate, down from 30, and starts on your words the moment it comes up.

## Under the hood

- **The log says why a slow dictation was slow.** Each recognition pass records the processor time, the waiting and the memory work it took, and each dictation records how long you had stopped speaking before you let go of the key.
