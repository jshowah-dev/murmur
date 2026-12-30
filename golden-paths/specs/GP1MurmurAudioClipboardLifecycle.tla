-------------------- MODULE GP1MurmurAudioClipboardLifecycle --------------------
(*
 * Formal TLA+ state machine for Murmur's GP1 golden path:
 *   Hotkey -> Mic Capture -> Transcription -> Clipboard / Paste -> Restore / Quit
 *
 * Mirrors:
 *   - src/hotkey.rs        (push-to-talk, double-tap latch, Esc cancel)
 *   - src/app.rs           (mic handle open/close/reopen, dictation generation IDs, non-blocking release tail,
 *                           speaker mute/restore, error & quit cleanup)
 *   - src/audio.rs         (cpal capture stream, idle native-rate pre-roll gating, device-loss reopening)
 *   - src/audio_out/*.rs   (exact muted device/channel speaker mute & restore on macOS & Windows)
 *   - src/pipeline.rs      (generation-tagged Start / Stop / Edit / Abort / Error / Shutdown)
 *   - src/clipboard.rs     (atomic put() with non-clobbering write-error recovery, RAII Swapped guard,
 *                           delayed restore, finish())
 *   - src/inject/*.rs      (target window verification, Cmd+V / Ctrl+V + immediate restore on SendInput error,
 *                           and surrogate-safe Unicode typing fallback)
 *
 * Safety invariants proved exhaustively by TLC:
 *   1. MicClosedOnCancel              — on-demand mic handle always closes on hotkey cancel.
 *   2. MicClosedOnError               — on-demand mic handle always closes on pipeline error.
 *   3. OriginalNeverDictatedText      — overlapping/back-to-back pastes never save a prior dictation
 *                                       as the user's original clipboard.
 *   4. ClipboardRestoredOnQuit        — quitting always restores (or clears) pending/in-flight
 *                                       clipboard swaps so dictated text is never left behind.
 *   5. UserCopyNeverClobbered         — external user copies made after paste are never overwritten
 *                                       by a delayed restore or shutdown finish().
 *   6. SpeakerUnmutedWhenNotRecording — speaker output mute is always released when recording stops,
 *                                       cancels, errors, or quits.
 *)

EXTENDS Integers, FiniteSets

CONSTANTS
    MaxPastes,
    MaxUserCopies,
    AllowMicLeakOnCancel,
    AllowMicLeakOnError,
    AllowClipboardClobberOnOverlap,
    AllowClipboardLeakOnQuit,
    AllowOverwriteUserCopy,
    AllowSpeakerMuteLeak

UserValues == {"empty", "orig1", "orig2"}
DictationValues == {"dict1", "dict2"}
AllClipboardValues == UserValues \cup DictationValues
SavedValues == UserValues \cup DictationValues \cup {"none"}
Sessions == {"idle", "recording", "latched", "processing", "stopped"}
ClipPhases == {"clean", "in_flight", "waiting"}
EndReasons == {"none", "release", "cancel", "error", "quit"}

VARIABLES
    micAlwaysOn,
    session,
    micOpen,
    speakerMuted,
    lastEndReason,
    clipboard,
    clipCount,
    clipPhase,
    savedOrig,
    pendingCount,
    pasteCount,
    userCopyCount,
    userCopyClobbered

vars == <<
    micAlwaysOn, session, micOpen, speakerMuted, lastEndReason,
    clipboard, clipCount, clipPhase, savedOrig, pendingCount,
    pasteCount, userCopyCount, userCopyClobbered
>>

TypeOK ==
    /\ micAlwaysOn \in BOOLEAN
    /\ session \in Sessions
    /\ micOpen \in BOOLEAN
    /\ speakerMuted \in BOOLEAN
    /\ lastEndReason \in EndReasons
    /\ clipboard \in AllClipboardValues
    /\ clipCount \in Nat
    /\ clipPhase \in ClipPhases
    /\ savedOrig \in SavedValues
    /\ pendingCount \in Nat
    /\ pasteCount \in 0..MaxPastes
    /\ userCopyCount \in 0..MaxUserCopies
    /\ userCopyClobbered \in BOOLEAN

Init ==
    /\ micAlwaysOn \in BOOLEAN
    /\ session = "idle"
    /\ micOpen = micAlwaysOn
    /\ speakerMuted = FALSE
    /\ lastEndReason = "none"
    /\ clipboard \in {"empty", "orig1"}
    /\ clipCount = 0
    /\ clipPhase = "clean"
    /\ savedOrig = "none"
    /\ pendingCount = 0
    /\ pasteCount = 0
    /\ userCopyCount = 0
    /\ userCopyClobbered = FALSE

(* Helper: save original clipboard on put(), preserving original across overlapping/back-to-back pastes *)
NextSavedOriginal ==
    IF AllowClipboardClobberOnOverlap /\ clipPhase = "in_flight" THEN
        \* Models the race where put() left pending=None during the pre-Cmd+V sleep window,
        \* causing an overlapping paste to snapshot the previous dictation as original.
        clipboard
    ELSE IF clipPhase \in {"in_flight", "waiting"} /\ clipCount = pendingCount THEN
        savedOrig
    ELSE
        clipboard

(* Hotkey pressed: open mic if closed, mute speakers, begin recording *)
HotkeyDown ==
    /\ session = "idle"
    /\ session' = "recording"
    /\ micOpen' = TRUE
    /\ speakerMuted' = TRUE
    /\ lastEndReason' = "none"
    /\ UNCHANGED <<micAlwaysOn, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Double-tap hands-free latch while recording *)
HotkeyLatch ==
    /\ session = "recording"
    /\ session' = "latched"
    /\ UNCHANGED <<micAlwaysOn, micOpen, speakerMuted, lastEndReason, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Hotkey released (or latched tap-to-stop): close on-demand mic, unmute speaker, enter processing *)
HotkeyRelease ==
    /\ session \in {"recording", "latched"}
    /\ session' = "processing"
    /\ micOpen' = micAlwaysOn
    /\ speakerMuted' = FALSE
    /\ lastEndReason' = "release"
    /\ UNCHANGED <<micAlwaysOn, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Short tap, Esc, or Shift-chord cancels recording *)
HotkeyCancel ==
    /\ session \in {"recording", "latched"}
    /\ session' = "idle"
    /\ micOpen' = IF micAlwaysOn THEN micOpen ELSE (IF AllowMicLeakOnCancel THEN TRUE ELSE FALSE)
    /\ speakerMuted' = IF AllowSpeakerMuteLeak THEN speakerMuted ELSE FALSE
    /\ lastEndReason' = "cancel"
    /\ UNCHANGED <<micAlwaysOn, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Pipeline model load failure or panic mid-dictation/processing *)
PipelineError ==
    /\ session \in {"recording", "latched", "processing"}
    /\ session' = "idle"
    /\ micOpen' = IF micAlwaysOn THEN micOpen ELSE (IF AllowMicLeakOnError THEN TRUE ELSE FALSE)
    /\ speakerMuted' = IF AllowSpeakerMuteLeak THEN speakerMuted ELSE FALSE
    /\ lastEndReason' = "error"
    /\ UNCHANGED <<micAlwaysOn, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Audio device unplugged / invalidated: drop dead stream, reopen only if always-on or recording *)
MicStreamLost ==
    /\ session # "stopped"
    /\ micOpen = TRUE
    /\ micOpen' = (micAlwaysOn \/ session \in {"recording", "latched"})
    /\ UNCHANGED <<micAlwaysOn, session, speakerMuted, lastEndReason, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Pipeline finishes with empty/filler/scratch text: nothing written to clipboard *)
PipelineDoneNoPaste ==
    /\ session = "processing"
    /\ session' = "idle"
    /\ UNCHANGED <<micAlwaysOn, micOpen, speakerMuted, lastEndReason, clipboard, clipCount, clipPhase, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Pipeline finishes and puts dictated text on clipboard (in-flight until Cmd+V + restore_later) *)
PipelineDonePastePut(d) ==
    /\ session = "processing"
    /\ pasteCount < MaxPastes
    /\ session' = "idle"
    /\ savedOrig' = NextSavedOriginal
    /\ clipboard' = d
    /\ clipCount' = clipCount + 1
    /\ pendingCount' = clipCount + 1
    /\ clipPhase' = "in_flight"
    /\ pasteCount' = pasteCount + 1
    /\ UNCHANGED <<micAlwaysOn, micOpen, speakerMuted, lastEndReason, userCopyCount, userCopyClobbered>>

(* Tray PasteLast / fix_last / replace_last puts dictated text on clipboard (may overlap in-flight paste) *)
TrayPastePut(d) ==
    /\ session = "idle"
    /\ pasteCount < MaxPastes
    /\ savedOrig' = NextSavedOriginal
    /\ clipboard' = d
    /\ clipCount' = clipCount + 1
    /\ pendingCount' = clipCount + 1
    /\ clipPhase' = "in_flight"
    /\ pasteCount' = pasteCount + 1
    /\ UNCHANGED <<micAlwaysOn, session, micOpen, speakerMuted, lastEndReason, userCopyCount, userCopyClobbered>>

(* Cmd+V / Ctrl+V posted; caller hands Swapped guard to delayed restore timer *)
PasteArmRestore ==
    /\ session # "stopped"
    /\ clipPhase = "in_flight"
    /\ clipPhase' = "waiting"
    /\ UNCHANGED <<micAlwaysOn, session, micOpen, speakerMuted, lastEndReason, clipboard, clipCount, savedOrig, pendingCount, pasteCount, userCopyCount, userCopyClobbered>>

(* Focus changed or caller panicked before Cmd+V: RAII Drop restores original immediately *)
PasteAbortDrop ==
    /\ session # "stopped"
    /\ clipPhase = "in_flight"
    /\ IF clipCount = pendingCount THEN
           /\ clipboard' = savedOrig
           /\ clipCount' = clipCount + 1
           /\ UNCHANGED userCopyClobbered
       ELSE IF AllowOverwriteUserCopy THEN
           /\ clipboard' = savedOrig
           /\ clipCount' = clipCount + 1
           /\ userCopyClobbered' = TRUE
       ELSE
           /\ UNCHANGED <<clipboard, clipCount, userCopyClobbered>>
    /\ clipPhase' = "clean"
    /\ savedOrig' = "none"
    /\ UNCHANGED <<micAlwaysOn, session, micOpen, speakerMuted, lastEndReason, pendingCount, pasteCount, userCopyCount>>

(* Delayed restore timer fires after RESTORE_AFTER *)
RestoreTimerFire ==
    /\ session # "stopped"
    /\ clipPhase = "waiting"
    /\ IF clipCount = pendingCount THEN
           /\ clipboard' = savedOrig
           /\ clipCount' = clipCount + 1
           /\ UNCHANGED userCopyClobbered
       ELSE IF AllowOverwriteUserCopy THEN
           /\ clipboard' = savedOrig
           /\ clipCount' = clipCount + 1
           /\ userCopyClobbered' = TRUE
       ELSE
           /\ UNCHANGED <<clipboard, clipCount, userCopyClobbered>>
    /\ clipPhase' = "clean"
    /\ savedOrig' = "none"
    /\ UNCHANGED <<micAlwaysOn, session, micOpen, speakerMuted, lastEndReason, pendingCount, pasteCount, userCopyCount>>

(* External app / user copies something new to the clipboard *)
UserCopy(u) ==
    /\ session # "stopped"
    /\ userCopyCount < MaxUserCopies
    /\ clipboard' = u
    /\ clipCount' = clipCount + 1
    /\ userCopyCount' = userCopyCount + 1
    /\ UNCHANGED <<micAlwaysOn, session, micOpen, speakerMuted, lastEndReason, clipPhase, savedOrig, pendingCount, pasteCount, userCopyClobbered>>

(* Second paste's board.write() fails before touching the clipboard while a prior paste is pending:
   the prior paste's pending restore and original remain intact. *)
PasteWriteFailNoOp ==
    /\ session # "stopped"
    /\ clipPhase \in {"in_flight", "waiting"}
    /\ clipCount = pendingCount
    /\ UNCHANGED vars

(* App quits: drop mic, unmute speaker, and finish() restores any waiting or in-flight clipboard swap *)
AppQuit ==
    /\ session # "stopped"
    /\ session' = "stopped"
    /\ micOpen' = FALSE
    /\ speakerMuted' = IF AllowSpeakerMuteLeak THEN speakerMuted ELSE FALSE
    /\ lastEndReason' = "quit"
    /\ IF clipPhase \in {"in_flight", "waiting"} /\ ~AllowClipboardLeakOnQuit THEN
           /\ IF clipCount = pendingCount THEN
                  /\ clipboard' = savedOrig
                  /\ clipCount' = clipCount + 1
                  /\ UNCHANGED userCopyClobbered
              ELSE IF AllowOverwriteUserCopy THEN
                  /\ clipboard' = savedOrig
                  /\ clipCount' = clipCount + 1
                  /\ userCopyClobbered' = TRUE
              ELSE
                  /\ UNCHANGED <<clipboard, clipCount, userCopyClobbered>>
           /\ clipPhase' = "clean"
           /\ savedOrig' = "none"
       ELSE
           /\ UNCHANGED <<clipboard, clipCount, clipPhase, savedOrig, userCopyClobbered>>
    /\ UNCHANGED <<micAlwaysOn, pendingCount, pasteCount, userCopyCount>>

Next ==
    \/ HotkeyDown
    \/ HotkeyLatch
    \/ HotkeyRelease
    \/ HotkeyCancel
    \/ PipelineError
    \/ MicStreamLost
    \/ PipelineDoneNoPaste
    \/ \E d \in DictationValues : PipelineDonePastePut(d)
    \/ \E d \in DictationValues : TrayPastePut(d)
    \/ PasteArmRestore
    \/ PasteAbortDrop
    \/ PasteWriteFailNoOp
    \/ RestoreTimerFire
    \/ \E u \in UserValues : UserCopy(u)
    \/ AppQuit

Spec == Init /\ [][Next]_vars

(* ==================== Safety Invariants ==================== *)

MicClosedOnCancel ==
    (session = "idle" /\ ~micAlwaysOn /\ lastEndReason = "cancel") => ~micOpen

MicClosedOnError ==
    (session = "idle" /\ ~micAlwaysOn /\ lastEndReason = "error") => ~micOpen

OriginalNeverDictatedText ==
    savedOrig \notin DictationValues

ClipboardRestoredOnQuit ==
    (session = "stopped") => (clipPhase = "clean" /\ clipboard \in UserValues)

UserCopyNeverClobbered ==
    ~userCopyClobbered

SpeakerUnmutedWhenNotRecording ==
    (session \notin {"recording", "latched"}) => ~speakerMuted

=============================================================================
