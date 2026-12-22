# Murmur

Offline push-to-talk dictation for Windows and macOS. Hold a key, speak, let go — the text is typed wherever your cursor is. Speech recognition runs entirely on your machine; nothing you say leaves it.

![Hold a key, speak, let go: the words are typed into Notepad](assets/demo.gif)

## Features

- **Live preview** (off by default) — turn on `live_preview` and your words appear just below the cursor as you speak, so you can see they're being heard. What's pasted when you let go is unchanged.
- **Push-to-talk** — hold Right Ctrl (Right Option on a Mac; configurable), speak, release. Works in any app that accepts typing.
- **Hands-free** — double-tap the key to keep recording without holding it. Tap again to finish, Esc to cancel. Stops on its own after 5 minutes.
- **Spoken commands** — say "new line" or "new paragraph", or punctuation: "comma", "semicolon", "full stop", "question mark", "exclamation point". Punctuation is automatic too; say it only to force a mark. "Add a comma" and "literal comma" keep the word.
- **Spoken lists** — say "number one … number two …", or "bullet point …" and get one item per line.
- **Fits the app** — lays out emails, drops the final full stop from a one-line chat message, and spells file names the way the text on screen does.
- **Filler removal** — drops "um", "uh", "er" and friends.
- **Custom dictionary** — teach it names and jargon, with phonetic matching for near-misses.
- **Fix last** — hold Shift with the key to edit the last dictation; Murmur learns your corrections into the dictionary.
- **Snippets** — say a trigger phrase and a saved block of text is pasted instead.
- **History** — search, expand, copy or delete the last 25 dictations, including the original recognition text. Optionally keep up to 5,000 after Murmur quits, and let Claude or another AI app on your computer read them.
- **Settings** — choose and test a microphone, adjust cleanup, and change recording limits from the menu.
- **Quiet while you talk** — mutes your speakers while the key is held.
- **Fast, local model** — NVIDIA Parakeet TDT 0.6B v2 (int8) via [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), CPU only.

## Install

### System requirements

| | Windows | macOS |
|---|---|---|
| System | Windows 10 or 11, 64-bit (x64) | macOS 13 or later |
| Processor | 64-bit (x64). No GPU needed | Apple Silicon (M1 or newer) |
| Memory | About 1.2 GB for the speech model while it's loaded, and about 300 MB more with the live preview on | About 1.2 GB for the speech model while it's loaded, and about 300 MB more with the live preview on |
| Disk | About 840 MB: the app (36 MB), the speech model (661 MB) and the live preview's model (137 MB). 1.2 GB free for the one-time model download | About 840 MB, mostly the speech models. 1.2 GB free for the one-time model download |

Recognition runs on your processor, so speed depends on it. On a 4-core 2.8 GHz Intel Xeon, 10 seconds of speech took 1.7 s to transcribe with 4 threads. Murmur transcribes long dictations in chunks while you're still talking, so the wait after you let go stays short. It uses one thread per core, up to 8 (see [`threads`](#configuration)): on that 4-core machine, 8 threads took twice as long. Murmur frees the model's memory after 15 idle minutes (`idle_unload_minutes`).

### Windows

Requires Windows 10 or 11 (x64). No GPU needed.

1. Download `murmur-vX.Y.Z-setup.exe` from [Releases](../../releases) and run it. It installs for your user only (no admin prompt), adds Murmur to the Start menu and, if you leave the box ticked, starts it with Windows. Prefer no installer? Download `murmur-vX.Y.Z-windows-x64.zip` instead and unzip it anywhere, keeping the DLLs next to `murmur.exe`.
2. Murmur isn't code-signed yet, so Windows SmartScreen may say "Windows protected your PC". Click **More info → Run anyway**.
3. On first launch Murmur downloads the speech model (about 460 MB, one time) to `%LOCALAPPDATA%\Murmur\models`, then shows a short "you're ready" screen.

To start Murmur with Windows, tick **Start with Windows** in the tray menu.

### macOS

Requires macOS 13 or later on Apple Silicon (M1 or newer). The Mac build is signed and notarized by Apple.

1. Download `murmur-vX.Y.Z-macos-arm64.dmg` from [Releases](../../releases), open it and drag **Murmur** onto **Applications**.
2. Open Murmur. macOS asks once to confirm it was downloaded from the internet; click **Open**.
3. Murmur asks to be allowed under **Accessibility**, which it needs to paste. Its setup card takes you to the right place in System Settings and moves on once you've allowed it. macOS asks for the microphone the first time you dictate.
4. Murmur downloads the speech model (about 460 MB, one time) to `~/Library/Application Support/Murmur/models`, then shows a short "you're ready" screen.

Murmur lives in the menu bar, with a small pill above the Dock. To start it when you log in, tick **Open at Login** in its menu.

### Uninstall

**Windows:** Settings → Apps → Murmur → Uninstall. It asks whether to also delete the speech model and your settings, dictionary, snippets and saved history; both default to keeping them. If you used the zip, quit Murmur, untick **Start with Windows** first, then delete the folder.

**macOS:** untick **Open at Login**, quit Murmur, and drag it from Applications to the Trash. Your settings and the model are in `~/Library/Application Support/Murmur`; delete that folder to remove them too. Remove Murmur from **System Settings → Privacy & Security → Accessibility** as well.

## Updating

Murmur checks for a new version a minute after it starts and then every hour, and **About Murmur** checks when you open it unless an update is already underway. When there is one, Murmur shows a notification and adds **Update to vX.Y.Z…** to its menu. Click either: Murmur downloads the new version, checks it against the release's published checksum, installs it and restarts. If the Dictionary & Snippets window is open, Murmur asks you to close it first, then choose **Update** again.

If the installer transfer stalls, Murmur reconnects once and resumes where the server supports it. You can dictate while an update downloads. The progress indicator stays beside the pill, and the menu shows the percentage. If the download finishes while you’re speaking, Murmur waits for the dictation to finish before restarting.

**Windows:** this updates the copy the installer put in place, and keeps your start-with-Windows choice. Zip users see **Get vX.Y.Z…** instead, which opens [Releases](../../releases): quit Murmur (tray icon → Quit), unzip the new zip over the old folder, replacing the files, and start `murmur.exe`.

**macOS:** this updates the copy in Applications; a copy run from anywhere else sees **Get vX.Y.Z…**, which opens [Releases](../../releases). Murmur keeps its Accessibility and microphone permissions across updates. The one exception is updating from 0.5.0 or earlier, which were signed differently: when Murmur asks after restarting, open **System Settings → Privacy & Security → Accessibility**, select Murmur, remove it with **−**, then allow it again. Switching it off and on isn't enough.

To update by hand, download the new `murmur-vX.Y.Z-setup.exe` from [Releases](../../releases) and run it, or on a Mac quit Murmur, drag Murmur from the new DMG onto Applications and open it.

Your settings, dictionary, snippets and the model are kept (`%APPDATA%\Murmur` and `%LOCALAPPDATA%\Murmur\models` on Windows, `~/Library/Application Support/Murmur` on a Mac), so nothing is downloaded again.

## Usage

The default key is **Right Ctrl** on Windows and **Right Option** on a Mac.

- **Dictate:** hold the key, speak, release. The text appears at the cursor. Press Esc before releasing to discard the recording. On macOS, Esc detection may need Input Monitoring permission.
- **Hands-free:** double-tap the key. Tap once more to paste, or press Esc to discard. The timer warns you 15 seconds before automatic paste.
- **Fix the last dictation:** hold **Shift** and press the key. Press modifiers at the start of the chord. After 150 ms, Shift and Control no longer change the action.
- **Edit by voice (Mac):** select some text, hold **Control** with the key and say what to do: "make this more professional", "shorter", "turn this into bullet points". The selection is rewritten by a local AI model and replaced. Needs [Ollama](https://ollama.com) with `ollama pull gemma3:4b` (the model named by `rewrite_model`); nothing leaves your computer, and Cmd+Z undoes it. Not available when your push-to-talk key is a Control key.

Murmur lives in the system tray on Windows (teal microphone; grey when paused) and in the menu bar on a Mac. Right-click the tray icon, click the menu bar icon, or right-click the pill for:

| Menu item | What it does |
|---|---|
| Pause / Resume | Stop listening for the hotkey |
| Fix last dictation (Shift + push-to-talk key) | Edit the last dictation |
| Paste last dictation | Insert the latest formatted entry at the current cursor |
| History… | Search the selected version, switch between Original and Formatted, expand rows, click text to copy it, or delete entries |
| Settings… | Adjust dictation, microphone, caption and timing preferences |
| Live captions / Mute while recording | Toggle either option immediately |
| Dictionary… | Add, edit, delete and test dictionary terms |
| Snippets… | Add, edit, delete and test snippets |
| Push-to-talk key: (your key)… | Pick another key or chord by pressing it |
| Open config folder | Open the folder with your settings, dictionary and snippets |
| Start with Windows / Open at Login | Start Murmur when you sign in (on/off) |
| Update to vX.Y.Z… | Shown when a new version is out: download and install it (see [Updating](#updating)) |
| Help | Open this README in your browser |
| About Murmur | Version, update check, what Murmur has learned, and licences |
| Quit | Exit Murmur |

## Recovering text and making corrections

If you switch applications after releasing the key, Murmur checks the foreground destination before pasting. It checks the window on Windows and the application on macOS. Switching fields or tabs within the same app can still redirect a paste. Choose **Paste last dictation** in the intended field to recover a result.

**Fix Last** and the spoken command **Scratch that** only attempt Undo on a recent paste when the previous text is still immediately before the cursor and the app reports no selection. Some editors do not expose this information. In that case Fix Last copies the correction and Scratch That skips Undo. Check the destination before using either command, as identical text can occur more than once.

History holds the last 25 dictations in memory and is gone when Murmur quits, unless you [keep it](#keeping-history). Original shows what the recognizer heard, including words removed by cleanup or a voice editing instruction. Formatted shows the final result. Clearing History does not delete separately enabled corpus or debug logs.

## Configuration

Open **Settings** from the Murmur menu. Dictation pauses while the window is open. In **Audio**, choose **System default** or a specific microphone and click **Test microphone** to see the level. No test audio is saved. If a chosen mic is disconnected, reconnect it or select another device. **Save changes** applies the settings immediately.

Settings live in `config.toml` in the config folder (`%APPDATA%\Murmur` on Windows, `~/Library/Application Support/Murmur` on a Mac), created with defaults on first run. Restart Murmur after editing it.

| Key | Default | Meaning |
|---|---|---|
| `ptt_key` | `"RControl"` (Windows), `"RAlt"` (Mac) | Push-to-talk key: `RControl`, `LControl`, `RAlt`, `LAlt`, `RShift`, `CapsLock`, `ScrollLock`, `Pause`, or `F1`–`F24`. On a Mac, Alt is Option, and `ROption`, `LOption`, `RCommand` and `LCommand` work too. Easier: **Push-to-talk key** in the menu |
| `model_dir` | `%LOCALAPPDATA%\Murmur\models\…` (Windows), `%HOME%/Library/Application Support/Murmur/models/…` (Mac) | Speech model folder. Only the default location is downloaded automatically |
| `threads` | One per core, up to 8 | CPU threads for recognition. Leave it out to follow your processor; more threads than cores is slower. `threads = 8`, which versions up to 0.5.0 wrote into every `config.toml`, counts as left out |
| `min_silence_ms` | `500` | Silence that ends a speech segment |
| `fillers` | `["um", "uh", "er", "hmm", "mm"]` | Words removed from the output |
| `spoken_commands` | `true` | Turn "new line" / "new paragraph" into line breaks and spoken punctuation ("comma", "full stop", …) into marks |
| `drop_stutters` | `true` | Drop a word said twice ("the the") or cut off and restarted ("pro professional", "need to d do"), and a phrase started again ("will you will you"). Words doubled on purpose ("had had", "very very") stay |
| `self_corrections` | `true` | Keep the second item when you correct yourself: "Tuesday, no, Wednesday" becomes "Wednesday", "at 3, I mean 4" becomes "at 4" |
| `[symbols]` | slash, backslash, dot, dash, hyphen, underscore, colon, at sign, open paren, close paren, percent | Spoken words that become symbols: "jeff at sign showah dot co" becomes "jeff@showah.co". Say "literal dot" to keep the word. A `[symbols]` table you write replaces the whole list; an empty one keeps every symbol a word |
| `format_by_context` | `true` | Shape the text for the app it lands in: [email](#email-formatting), [chat and code](#chat-and-code-formatting). `false` = the same output everywhere |
| `spoken_lists` | `true` | Put the items of a [spoken list](#spoken-lists) on their own lines |
| `screen_words` | `true` | Spell names the way the field you're typing in already spells them (a reply that names "Vanaja" gets "Vanaja", not "Benaja"). The field's text is read as you press the key, used for that dictation only, and never saved or logged. `false` = never read |
| `rewrite` | `false` | Let a local AI model untangle a spoken self-correction the rules can't ("ship it today, sorry, ship it Friday after QA signs off"). Only a dictation where a word like "sorry", "actually" or "no wait" opens a clause waits for it; everything else is pasted at once. A strict diff validator blocks paraphrasing, hallucinations, and answering prompts; anything rejected or past 2.5 s keeps the rules' text. Needs [Ollama](https://ollama.com) with `ollama pull gemma3:4b` (about 3 GB of memory while loaded, freed after 5 idle minutes). Nothing leaves your computer |
| `rewrite_url` | `"http://localhost:11434/v1"` | The OpenAI-style server the rewrite talks to |
| `rewrite_model` | `"gemma3:4b"` | The model it asks for |
| `small_numbers_as_digits` | `false` | Write small numbers (2–9) as digits and "one" as `1` in labels, units, and numeric lists ("step 1", "1 year", "1 and 2"), while keeping "one" spelled out as a pronoun or prose determiner ("one continuous sentence", "this one", "one of the 2"). `false` = keep single-word numbers under 10 as words |
| `keep_corpus` | `false` | Keep every dictation's heard and pasted text, plus your Shift-key fixes, in `corpus.jsonl` beside `config.toml`, to measure accuracy on your own speech (`cargo test --release --test corpus_replay -- --ignored --nocapture` replays it). The text stays on your computer; delete the file to clear it |
| `keep_history` | `false` | Keep up to 5,000 dictations in `history.jsonl` beside `config.toml` so [History survives a restart](#keeping-history). Turning it off deletes the file |
| `email_apps` | Outlook and Thunderbird on Windows; Mail, Outlook and Thunderbird on a Mac | Programs treated as email: exe names on Windows, bundle ids on a Mac (`com.apple.mail`). One list serves both; each system ignores the other's |
| `email_titles` | `["Gmail", "Outlook", "Proton Mail", "Yahoo Mail"]` | Window-title text treated as email, in browsers only |
| `chat_apps`, `chat_titles` | Slack, Teams, Discord, WhatsApp and others | Programs and browser-tab titles treated as chat, written like `email_apps` and `email_titles` |
| `code_apps` | Common editors and terminals | Programs treated as code, written like `email_apps` |
| `microphone` | `""` | System default, or the device ID saved by Settings → Audio |
| `mic_always_on` | `true` | Keep the mic open between dictations so the first word isn't clipped; closes after `idle_unload_minutes` |
| `mute_output` | `true` | Mute the speakers while the key is held |
| `hands_free_max_minutes` | `5` | Hands-free recordings stop and paste after this long |
| `idle_unload_minutes` | `15` | Idle minutes before the model is unloaded and the mic closes, to free memory. `0` = never |
| `live_preview` | `false` | Show your words below the cursor while you speak, from a small speech model (about 140 MB, downloaded in the background the first time). Above the pill when the app doesn't report a cursor. What's pasted is unchanged. `false` = no preview and no download |
| `message_bubbles` | `false` | Say Murmur's messages ("Didn't catch that", an update) in a bubble at the cursor or under the pill. `false` = as notifications; the dot still flies to the cursor when you let go |
| `debug_log` | `false` | Also log dictated text. Leave off for privacy |

### Email formatting

When you dictate into an email app, Murmur puts a greeting and a sign-off on their own lines. Say "hi Sarah thanks for the update I'll send notes by Friday thanks Jeff" and you get:

```
Hi Sarah,

Thanks for the update. I'll send notes by Friday.

Thanks,
Jeff
```

Everywhere else the same words are pasted as one paragraph. Only the very start and the very end of a dictation are looked at, so an email dictated in several goes works.

Murmur recognises Outlook and Thunderbird (and Mail on a Mac) by program, and Gmail, Outlook, Proton Mail and Yahoo Mail in Chrome, Edge, Firefox, Brave, Opera, Vivaldi, Arc and Safari by the tab title. Add your own with `email_apps` and `email_titles`, or turn the feature off with `format_by_context = false`.

Limits: the greeting and sign-off are recognised from the punctuation the speech model writes, so a greeting it leaves unpunctuated ("Hi Sarah can you…") is pasted as usual. Any field in a webmail tab is treated as email, including its search box, as is any browser tab whose title contains one of the `email_titles`. "Thanks, Sarah." at the end is laid out as a sign-off even when you were thanking Sarah.

### Chat and code formatting

In a chat app, a one-sentence message loses its final full stop ("On my way"). Question marks, exclamation points and longer messages are unchanged. Browser tabs count when one of the `chat_titles` is a part of the tab's title on its own ("general - Acme - Slack").

In an editor, a terminal or T3 Code, Murmur spells a file name the way the text on screen does: with `user_profile.rs` in view, "user profile dot rs" is written `user_profile.rs`. Say the extension; other names are left as you said them. File names also keep a lowercase first letter at the start of a sentence. This needs `screen_words`, and an app that lets Murmur read its text; not all editors and terminals do.

Turn both off, along with email formatting, with `format_by_context = false`.

### Spoken lists

| Say | Get |
|---|---|
| "Here are the priorities. Number one, fix the login bug. Number two, ship the pricing page." | `1.` and `2.`, under "Here are the priorities:" |
| "Step one, … step two, …" | `1.`, `2.` |
| "Bullet point, … bullet point, …" | `- ` items |
| "One, … two, … three, …" | `1.`, `2.`, `3.` (needs at least three) |

"First, second, third" stays a sentence, and so does a run of commas ("shopping list, eggs, milk, bread"). Something you say after the last item can end up inside it, so dictate it separately if it does. Turn lists off with `spoken_lists = false`.

### Keeping history

Tick **Settings → General → Keep history after Murmur quits**. From then on, dictations are saved as plain text in `history.jsonl` in the config folder, up to 5,000. Entries you delete in History are removed from the file, and turning the setting off deletes it and clears the History window.

### Let Claude read your dictations

With history kept, Murmur can act as a local, read-only [MCP](https://modelcontextprotocol.io) server, so you can ask Claude "what did I dictate about the deploy yesterday?". In **Settings → General**, click **Copy Claude Code command** and paste it in a terminal. For another app, set its MCP server command to Murmur's program with the argument `--mcp`:

```bash
claude mcp add --scope user murmur -- "/Applications/Murmur.app/Contents/MacOS/murmur" --mcp
```

The server offers `recent_dictations` and `search_dictations`, opens no network port and can't change anything. Murmur sends nothing itself, but an AI app sends what it reads to its own provider. Reconnect the server after Murmur updates.

### Dictionary

The dictionary maps what you say to what should be written. Open it from the tray with **Dictionary…**: pick a term to edit it, **+ New term** to add one, and type or dictate into the test box to see what the dictionary does to a phrase. Changes apply to the next dictation once you save; dictation keeps working while the editor is open. Fix-last adds entries automatically.

- **Written as:** the text Murmur writes.
- **Heard as:** what the speech model tends to hear instead, e.g. `cooper netties` for Kubernetes.
- **Also match sound-alikes:** also catch words that sound like the term. On by default.

The terms live in `dictionary.toml` in the config folder (the editor's **Open dictionary file** link opens it). You can edit the file by hand; saving from the editor removes comments from it.

```toml
[[term]]
written = "Kubernetes"
spoken = ["cooper netties"]
phonetic = true   # also match words that sound alike (default)
```

### Snippets

Say a trigger phrase anywhere in a dictation and a saved block of text is pasted instead, exactly as written. Open them from the tray with **Snippets…**: pick one to edit it, **+ New snippet** to add one (**Say** is the trigger, **Paste** is the text), and type or dictate into the test box to see what the snippets do to a phrase. Triggers match whole words, ignoring case and punctuation. Changes apply to the next dictation once you save; dictation keeps working while the window is open.

Snippets live in `snippets.toml` in the config folder, which you can also edit by hand:

```toml
[[snippet]]
trigger = "my signature"
text = """
Best,
Your Name"""
```

## Troubleshooting

**Nothing happens when I hold the key.** Check the tray or menu bar icon: grey means Murmur is paused, so choose **Resume**. If another app already uses the key, pick a different one with **Push-to-talk key…** in the menu. On a Mac, modifier keys (Option, Command, Control) work as they are, but an F-key or Caps Lock also needs Murmur allowed under **System Settings → Privacy & Security → Input Monitoring**.

**"Can't open the microphone".** Open **Settings → Audio** in Murmur, refresh the device list and test the selected microphone. On Windows, check **Settings → Privacy & security → Microphone** and make sure **Let desktop apps access your microphone** is on. On a Mac, allow Murmur under **System Settings → Privacy & Security → Microphone**. Choose **System default** to follow device changes automatically.

**"Didn't catch that".** Murmur heard no words. Check the selected input and its signal level in **Settings → Audio** and make sure the microphone isn’t muted. Speak right after pressing the key, and keep holding it until you've finished.

**The text doesn't appear.** Murmur pastes by putting the text on the clipboard and pressing Ctrl+V (Cmd+V on a Mac) for you, then putting your clipboard back.
- On a Mac, pasting needs the **Accessibility** permission. Without it the text is left on the clipboard, so paste it yourself. After updating from 0.5.0 or earlier, remove Murmur from the Accessibility list and allow it again (see [Updating](#updating)).
- On Windows, Murmur can't type into programs running as administrator. Run the program normally, or copy the text from **History…** and paste it yourself.

**Background noise gets typed.** Murmur transcribes whatever the microphone picks up, including a TV or other people talking. A headset or a microphone close to your mouth helps most.

**Dictation is slow.** Recognition runs on your CPU, one thread per core up to 8. If you set `threads` in `config.toml`, keep it at or below your processor's core count, or remove it, and restart Murmur. The first dictation after a long break also takes a moment longer while the model reloads (see `idle_unload_minutes`).

**The speech model won't download.** Murmur needs about 1.2 GB free on the drive with your user folder while it downloads and unpacks the model. Choose **Retry** on the setup screen: an interrupted download picks up where it left off.

**"Murmur couldn't read config.toml"** (or `dictionary.toml`, `snippets.toml`). A file edited by hand has a mistake in it. Click the notice to open the file at fault; it names the line. Until it's fixed, Murmur carries on with defaults or your previous terms and snippets.

**Something else.** `murmur.log` in the config folder (**Open config folder** in the menu) records what Murmur did, but not what you said. Attach it when you [open an issue](../../issues).

## Privacy

- Audio is processed in memory and never saved or sent anywhere.
- Murmur goes online only to download the speech model and the live preview's model (once each, from the [sherpa-onnx releases](https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models)), to check this repository for a new version, and to download an update you choose to install.
- History is only in memory unless you turn on `keep_history`, which saves it as text on your computer. An AI app you connect to it sends what it reads to its own provider.
- `murmur.log` in the config folder records events, not what you said, unless you turn on `debug_log`.
- To recognise an email, chat or code app, Murmur reads the name and window title of the program you are dictating into. They are used for that one check and never stored or logged.

## Build from source

### Windows

Requires the Rust stable toolchain with the MSVC target (`x86_64-pc-windows-msvc`) and the Visual Studio C++ build tools.

```bash
cargo build --release
```

The sherpa-onnx prebuilt libraries are downloaded during the build. `target/release/` then holds `murmur.exe` plus the four DLLs it needs. The C runtime is linked statically (see `.cargo/config.toml`), so no Visual C++ redistributable is required.

To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`) and run, from the repo root after `cargo build --release`:

```bash
ISCC.exe /DAppVersion=X.Y.Z installer\murmur.iss
```

### macOS

Requires the Rust stable toolchain and the Xcode Command Line Tools (`xcode-select --install`), on Apple Silicon.

```bash
./scripts/macos/bundle.sh
```

This builds `target/release/Murmur.app`, with the sherpa-onnx dylibs inside it. macOS ties Murmur's Accessibility and microphone permissions to its signature, so with no signing identity every rebuild counts as a new app. To keep the permissions across rebuilds, make a self-signed code-signing certificate named "Murmur Dev" in Keychain Access (**Certificate Assistant → Create a Certificate**, type Code Signing); `bundle.sh` uses it, or set `MURMUR_SIGN_IDENTITY`. `./scripts/macos/dmg.sh` then packs the app into a DMG. For a release, set `MURMUR_SIGN_IDENTITY` to a "Developer ID Application" identity (that turns on the hardened runtime) for both scripts, and `MURMUR_NOTARY_PROFILE` to a `xcrun notarytool store-credentials` profile for `dmg.sh`, which then signs, notarizes and staples the DMG.

### Tests

```bash
cargo test --release
```

On Windows, if the ONNX tests crash, copy `target/release/*.dll` into `target/release/deps/` (Windows otherwise loads an older `onnxruntime.dll` from System32). The speech integration test is skipped unless the model is installed.

## Credits and licences

Murmur is released under the [MIT License](LICENSE).

It builds on:

- **[Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2)** by NVIDIA, licensed under [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/). Murmur uses the int8 ONNX conversion published by the sherpa-onnx project. The model is downloaded on first run and is not distributed with Murmur.
- **[sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)** by k2-fsa (Apache-2.0), which bundles [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT).
- **[Silero VAD](https://github.com/snakers4/silero-vad)** (MIT), for voice activity detection.
- **[Parakeet TDT-CTC 110M](https://huggingface.co/nvidia/parakeet-tdt_ctc-110m)** by NVIDIA, licensed under [CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/), for the live preview. Murmur uses the int8 ONNX conversion published by the sherpa-onnx project, downloaded on first run and not distributed with Murmur.
- **[Ollama](https://ollama.com)** (MIT), optional, which runs the local model for the AI correction pass and edit by voice. You install it yourself; Murmur talks to it on your own computer.
- **[Gemma 3 4B](https://ollama.com/library/gemma3)** by Google, licensed under the [Gemma Terms of Use](https://ai.google.dev/gemma/terms), the default `rewrite_model`. You pull it with Ollama; it is not distributed with Murmur.

The [website](https://jshowah-dev.github.io/murmur/) uses the Fraunces, Hanken Grotesk and JetBrains Mono typefaces, licensed under the [SIL Open Font License 1.1](site/fonts/); they are served from this repository.
