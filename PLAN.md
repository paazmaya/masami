# Implementation Plan: masami

## 1. Project overview

masami is a lightweight, cross-platform, local-first desktop application that records microphone audio, transcribes speech locally using [TinyASR](https://huggingface.co/TelegramMessenger/TinyASR), and saves the transcription to a configurable folder. It operates primarily through a system tray icon and has no main application window.

**Design principles:** lightweight (minimal dependencies, vanilla TypeScript, native Rust processing); local-first (the app never uploads audio or transcripts); minimal interface (tray and a settings window that also provides recording controls); cross-platform (consistent behaviour across macOS, Windows, and Linux); accessible (keyboard and screen-reader operation, properly labelled controls, and WCAG 2.2 AA contrast); internationalised (English source strings with Finnish, French, and Brazilian Portuguese support); privacy-focused (temporary audio is deleted unless needed for a pending recovery, with no telemetry and redacted local logs).

### 1.1 Out of scope for version 1

The following are explicitly out of scope for the initial release, so that scope creep does not delay the core flow:

- Microphone selection UI (the OS default device is used).
- Pause and resume within a recording.
- Live streaming partial transcriptions during recording (TinyASR supports streaming; the `TranscriptionEngine` abstraction keeps this open for v2).
- Automatic spoken-language identification (TinyASR's `tinylid` makes this feasible later).
- Transcript editing, speaker diarisation, and export formats beyond TXT and Markdown.
- Reusing models from shared Hugging Face Hub caches (planned for v2; see section 21).
- In-app auto-update (a signed updater is a candidate for v2; see sections 16 and 21).
- Telemetry or crash reporting to remote services. Crash diagnostics are written to local log files only.
- Global hotkeys for start/stop.

## 2. Technology stack

| Component | Technology |
|---|---|
| Desktop framework | Tauri v2 |
| Frontend | Vanilla TypeScript with Vite |
| Styling | Native CSS |
| JavaScript runtime | Node.js 26 (Active LTS) |
| Package manager | npm |
| Backend | Rust stable |
| Rust dependency management | Cargo |
| Speech recognition | TinyASR native Rust runtime |
| Audio capture | cpal |
| Audio resampling | rubato |
| Audio storage | WAV (PCM) |
| Model downloads | reqwest with rustls (certificate validation, pinned URLs) |
| Hashing | sha2 (SHA-256) |
| Configuration | JSON (serde, serde_json) |
| Platform directories | directories crate |
| Localisation | JSON dictionaries |
| Settings persistence | Rust filesystem APIs with atomic replacement |
| File and folder dialogs | Tauri dialog plugin |
| System tray | Tauri tray API |
| Notifications | Tauri notification plugin |
| Single instance | tauri-plugin-single-instance |
| Logging | Rust tracing with rotation and redaction |
| Linting and formatting | oxlint, oxfmt, clippy, rustfmt |
| Test runners and coverage | cargo-nextest, cargo-llvm-cov, Vitest with V8 coverage |
| Dependency auditing | cargo-audit / cargo-deny, npm audit |
| Code quality reporting | SonarCloud (coverage uploaded from CI) |
| CI | GitHub Actions (macOS, Windows, Linux) |

Use TypeScript rather than JavaScript. The development overhead is minimal with Vite, and TypeScript provides compile-time checks for settings objects, Tauri command parameters, application states, localisation keys, and filename template variables. No frontend framework is necessary.

Rust crates must compile with `#![forbid(unsafe_code)]` by default; `unsafe` is permitted only inside the TinyASR FFI module, if the C API route is used, and each `unsafe` block carries a safety comment.

The library is available at https://crates.io/crates/tinyasr

## 3. Application architecture

### 3.1 High-level architecture

The application consists of four components.

**Tauri frontend** — responsible for the settings dialog, presenting Rust validation and filename completion results, localisation, colour theme, and displaying application information. The frontend has no filesystem or microphone access; all such operations are mediated by Rust commands. All dynamic content is rendered with `textContent` or framework-equivalent escaping; `innerHTML` must not be used with data derived from settings, filenames, or model metadata.

**Rust application controller** — responsible for the system tray, application lifecycle, recording state machine, configuration persistence, file management, and communication between components. Tray and window controls dispatch to the same controller. The single-instance plugin routes a second launch to the existing instance and opens or focuses its window.

**Audio subsystem** — responsible for microphone access and permission probing, audio capture, sample conversion, resampling, temporary audio storage, and cleanup.

**Transcription subsystem** — responsible for verified TinyASR model management and local speech recognition. The `TranscriptionEngine` trait isolates TinyASR from the tray, audio capture, settings, and output code. The storage layer publishes complete files without replacing existing files (section 7.3) and journals finalised recordings for restart recovery (section 8.4).

### 3.2 Processing flow

1. On first run, open Settings on **Speech/Models** and guide the user to download a pack and choose a recognition language (section 6.1). Neither opening Settings nor completing a download starts the microphone.
2. When the user selects **Start Listening**, the controller snapshots the saved recognition language, model revision, filename template, destination, output format, and audio-retention setting. Before opening the microphone, it verifies and loads a compatible installed model and checks the destination. Missing prerequisites open the relevant settings with an explanation; the user must select Start again after fixing them.
3. Acquire the microphone in `Starting`. Once capture is active, enter `Recording`; deliver samples through a bounded channel to a worker writing a private WAV. Changes in Settings affect the next recording, not this one.
4. **Stop Listening** releases the microphone and enters `Stopping`. Flush samples, finalise and persist the WAV, and write a durable recovery record before starting inference.
5. In `Processing`, run inference locally. Publish the transcript first. If **Save audio recordings** is enabled, save a copy of the intermediate WAV in the same folder with the same base name. The setting is off by default. Publish neither before validation. No speech is reported explicitly rather than treated as a successful empty transcript.
6. Clear the recovery record and delete the private WAV after the result is settled. Show the outcome in the recording status area, including the saved transcript location on success, regardless of the notification setting.

```mermaid
flowchart TD
    accTitle: Record and transcribe
    accDescr: Setup and preflight precede microphone capture. Stopping finalises a private WAV for local inference. Exporting that WAV is optional.
    start["User selects Start Listening"] --> preflight{"Model and destination ready?"}
    preflight -->|No| settings["Show the relevant Settings and next action"]
    settings -->|User selects Start again| start
    preflight -->|Yes| record["Open microphone and record to a private WAV"]
    record -->|Stop or duration cap| finalise["Release microphone; flush WAV and commit recovery record"]
    finalise --> infer["Transcribe locally"]
    infer --> speech{"Speech detected?"}
    speech -->|No| result["Clean up private WAV and show outcome"]
    speech -->|Yes| transcript["Validate and publish transcript"]
    transcript --> retain{"Save audio recordings on?"}
    retain -->|No, default| result
    retain -->|Yes| audio["Save a copy of the WAV beside the transcript"]
    audio --> result
```

## 4. Application states

Use a strongly typed state machine in Rust:

```rust
enum AppState {
    Idle,
    Starting,
    Recording,
    Stopping,
    PreparingModel,
    Processing,
    RecoveryPending,
    Error,
}
```

### 4.1 State definitions

| State | Meaning | Icon colour | Tray menu behaviour |
|---|---|---|---|
| Idle | Not recording; setup readiness is tracked separately | Blue | Start Listening or Finish Speech Setup |
| Starting | Audio stream initialising | Violet | “Starting…” disabled |
| Recording | Microphone recording active | Red | Stop Listening enabled |
| Stopping | Capture ended; WAV and recovery record being finalised | Yellow | “Stopping…” disabled |
| PreparingModel | Selected installed model being verified or loaded for the job | Yellow | “Preparing model…” disabled |
| Processing | Transcription in progress | Yellow | “Processing…” disabled |
| RecoveryPending | An interrupted job awaits a decision | Blue | Resume or Discard Recording opens the recovery dialog |
| Error | Error occurred; not recording | Blue | Show the relevant recovery action; keep the error visible |

### 4.2 Implementation rule

The tray icon colour must be derived exclusively from the application state. Do not change the icon independently from individual components.

```rust
fn icon_color(state: AppState) -> IconColor {
    match state {
        AppState::Recording => IconColor::Red,
        AppState::Stopping | AppState::PreparingModel | AppState::Processing => IconColor::Yellow,
        AppState::Starting => IconColor::Violet,
        AppState::Idle | AppState::RecoveryPending | AppState::Error => IconColor::Blue,
    }
}
```

Error handling must stop recording if necessary, release microphone resources, return to a non-recording state, set the icon to blue, record diagnostic information, and display a native notification when appropriate. An error must never leave the application displaying the red recording icon when recording has stopped.

Only an explicit retry or acknowledgement clears an error; opening or closing Settings does not. Associate worker results and events with a job ID so late results cannot change the state of a later job. Model library downloads have their own per-pack state and do not change microphone or recording state.

| Trigger | Transition and outcome |
|---|---|
| Start with setup incomplete or destination unavailable | Stay `Idle`; open the relevant settings with the next action. Do not open the microphone. |
| Start with prerequisites present | `Idle` → `PreparingModel` → `Starting` → `Recording`. Any verification, load, or capture failure releases resources and enters `Error`. |
| Stop or reach the duration cap | `Recording` → `Stopping` → `Processing` after the WAV and recovery record are durable. Tell the user if the cap stopped recording. |
| Device loss or capture/storage failure | Process usable audio on device loss with an explicit incomplete-recording warning. On buffer overflow or spool write failure, enter `Error`; do not present incomplete output as a normal success. |
| Inference and output finish | A saved transcript or a no-speech result returns to `Idle`. Report optional WAV failure separately. A failed live job enters `Error`; a resumed job that cannot finish returns to `RecoveryPending` with a reason. |
| Restart with an interrupted job | Enter `RecoveryPending`; open the recovery dialog. Resume runs `PreparingModel` → `Processing` without capture. Discard clears the pending job; Later leaves it pending. |

```mermaid
stateDiagram-v2
    accTitle: Recording and recovery states
    accDescr: Live recording and restart recovery share model preparation and processing, but recovery never enters a microphone state.
    [*] --> Idle: No pending recording
    [*] --> RecoveryPending: Interrupted job found
    Idle --> Idle: Setup or destination not ready
    Idle --> PreparingModel: Start with prerequisites present
    PreparingModel --> Starting: Live recording
    Starting --> Recording: Capture active
    Recording --> Stopping: Stop, duration cap, or usable audio after device loss
    Stopping --> Processing: WAV and recovery record committed
    RecoveryPending --> PreparingModel: Restart transcription
    RecoveryPending --> RecoveryPending: Later
    RecoveryPending --> Idle: Discard recording
    PreparingModel --> Processing: Resume from saved WAV
    PreparingModel --> RecoveryPending: Recovery model unavailable
    Processing --> RecoveryPending: Resumed job fails
    Processing --> Idle: Transcript saved or no speech
    PreparingModel --> Error: Live model fails verification or loading
    Starting --> Error: Capture fails to start
    Recording --> Error: Capture or spool fails
    Stopping --> Error: Cannot finalise the WAV or journal
    Processing --> Error: Live job fails
    Error --> Idle: Explicit acknowledgement or retry
```

## 5. System tray

Use Tauri’s `TrayIconBuilder` rather than the v1 `SystemTray` API. After onboarding, ordinary launch is tray-only where supported. First run, unfinished onboarding, pending recovery, and launch without a supported tray open the settings window automatically.

### 5.1 Tray menu

**Idle:** Start Listening (or Finish Speech Setup) / Settings / Quit masami
**Recording:** Stop Listening / Settings / Quit masami
**Processing:** Processing… (disabled) / Settings / Quit masami
**PreparingModel:** Preparing model… (disabled) / Settings / Quit masami
**Starting or Stopping:** transitional entry (disabled) / Settings / Quit masami
**RecoveryPending:** Resume or Discard Recording / Settings / Quit masami
**Error:** Review Error / Settings / Quit masami

### 5.2 Behaviour

Settings opens or focuses the window containing the same Start/Stop controls and a plain-text status area outside the tab panels. The area reports whether the microphone is active and shows the last outcome or actionable error; neither colour nor native notifications are required to understand it.

Quit while idle cancels unfinished downloads and exits. During startup, cancel capture initialisation and release the device. During recording, stop capture and finalise the WAV; during finalisation or processing, allow work to finish within a bounded shutdown budget. If that budget expires after the WAV and recovery record are durable, stop processing and leave the job for the next launch. If no recoverable WAV could be finalised, report the failure when possible. A forced OS exit may skip graceful shutdown entirely; restart recovery relies on data already persisted, not on exit handlers.

```mermaid
flowchart TD
    accTitle: Graceful quit
    accDescr: Quit cancels idle downloads or microphone startup. Active recording work gets a bounded time to finish and may be recovered on next launch.
    quit["User selects Quit"] --> current{"Current phase?"}
    current -->|Idle| downloads["Cancel unfinished downloads"]
    current -->|Preparing model or starting capture| startup["Cancel startup and release device if acquired"]
    current -->|Recording| stop["Stop capture and finalise WAV"]
    current -->|Finalising or processing| budget["Allow work within shutdown budget"]
    stop --> budget
    budget --> finished{"Job settled before timeout?"}
    finished -->|Yes| closeApp["Exit"]
    finished -->|No| durable{"Durable WAV and recovery record?"}
    durable -->|Yes| preserve["Leave job for next launch"]
    durable -->|No| warn["Report unrecoverable recording if possible"]
    current -->|Recovery pending| preserve
    downloads --> closeApp
    startup --> closeApp
    preserve --> closeApp
    warn --> closeApp
```

Quit while idle cancels unfinished downloads and exits. During startup, cancel capture initialisation and release the device. During recording, stop capture and finalise the WAV; during finalisation or processing, allow work to finish within a bounded shutdown budget. If that budget expires after the WAV and recovery record are durable, stop processing and leave the job for the next launch. If no recoverable WAV could be finalised, report the failure when possible. A forced OS exit may skip graceful shutdown entirely; restart recovery relies on data already persisted, not on exit handlers.

```mermaid
flowchart TD
    accTitle: Graceful quit
    accDescr: Quit cancels idle downloads or microphone startup. Active recording work gets a bounded time to finish and may be recovered on next launch.
    quit["User selects Quit"] --> current{"Current phase?"}
    current -->|Idle| downloads["Cancel unfinished downloads"]
    current -->|Preparing model or starting capture| startup["Cancel startup and release device if acquired"]
    current -->|Recording| stop["Stop capture and finalise WAV"]
    current -->|Finalising or processing| budget["Allow work within shutdown budget"]
    stop --> budget
    budget --> finished{"Job settled before timeout?"}
    finished -->|Yes| closeApp["Exit"]
    finished -->|No| durable{"Durable WAV and recovery record?"}
    durable -->|Yes| preserve["Leave job for next launch"]
    durable -->|No| warn["Report unrecoverable recording if possible"]
    current -->|Recovery pending| preserve
    downloads --> closeApp
    startup --> closeApp
    preserve --> closeApp
    warn --> closeApp
```

On macOS and Windows, clicking the tray icon (left-click) opens the settings window, giving users a discoverable alternative to the context menu. On Linux, only the context menu is relied upon.

Tray icons are coloured state indicators and do not adapt to light or dark menu bars like macOS template images; this is a deliberate, documented trade-off so that the state colour remains readable. Icons are provided at 1x and 2x resolutions for DPI correctness on Windows and Linux.

### 5.3 Platform considerations

On Linux, always attach a menu to the tray icon and do not rely on left-click behaviour. Open the settings window when no compatible tray is detected. Because tray creation does not prove the icon is visible, provide an **Open masami** launcher with a `--show-settings` route that works for both a fresh and a running instance. Test on GNOME with and without the AppIndicator extension and on KDE Plasma under Wayland.

## 6. Settings dialog

The settings window contains exactly three tabs in this order: **Configuration**, **Speech/Models**, and **About**. Suggested initial size: 560 × 600 logical pixels, resizable, with reflow and scrolling rather than clipped content. Sort user-facing option lists, model and language listings, search results, and licence/link lists alphabetically by displayed label in the current app locale. Where specified, group by availability or search match first, then sort within each group. Use stable IDs to break ties.

### 6.1 First-run onboarding

On the first launch for a user profile, open **Speech/Models** and show a large, persistent tooltip-style callout anchored to the recognition language control. Text: **“Download at least one language pack and choose the default language for your recordings.”** Let the user choose any supported pack. The callout points to the model list and the language dropdown; it does not grab focus, disappear on blur, or use ARIA tooltip semantics for persistent onboarding content. Move initial focus to the Speech settings heading and make the instructions available to screen readers.

Show download size, progress, cancel, and retry in the model row. After at least one pack verifies, enable all recognition languages it provides; the user still explicitly chooses their default. There is no automatic language selection, download, or recording. Onboarding is complete when the chosen available language is saved. Users may close the window before completing the steps; unfinished setup reopens on the next launch and **Finish Speech Setup** remains available. After completion, a later missing model opens actionable Speech settings on demand rather than replaying the welcome callout.

```mermaid
flowchart TD
    accTitle: First-run speech setup
    accDescr: The user downloads a pack and explicitly saves an available recognition language. The microphone waits for a separate Start action.
    launch["First launch or unfinished setup"] --> speechSettings["Open Speech/Models settings and show onboarding callout"]
    speechSettings --> installed{"Verified pack already available?"}
    installed -->|No| choosePack["User chooses a pack to download"]
    choosePack --> verified{"Download verified?"}
    verified -->|Failed or cancelled| choosePack
    verified -->|Yes| available["Enable languages supplied by installed packs"]
    installed -->|Yes| available
    available --> language["User chooses a default recognition language"]
    language --> saved["Save the choice and mark setup complete"]
    speechSettings -->|Window closed before completion| later["Reopen unfinished setup on next launch"]
    saved --> start["Wait for the user to select Start Listening"]
```

### 6.2 App settings tab

| Setting | Control | Default |
|---|---|---|
| Transcription format | Dropdown | Plain text (.txt) |
| Filename template | Text input with autocomplete | `{date}_{time}_{language}` |
| Target folder | Folder picker | `masami-transcriptions` in the OS Documents folder |
| Save audio recordings | Checkbox | Off |
| Notify on completion | Checkbox | Off |
| Application language | Dropdown | OS locale, if supported |
| Colour theme | Dropdown | OS |

**Transcription format:** Plain text (.txt) and Markdown (.md). The TXT file contains the plain transcript. The Markdown file adds a small metadata header (date, duration, recognition language) above the transcript. The file extension is determined by the selected format and must not be included in the filename template.

**Application language:** Changes menus, labels, and notifications only. The label and help text must explicitly distinguish it from the **Default recognition language** on the Speech settings tab.

**Save audio recordings:** Off by default. Turn it on to keep a copy of the WAV used for transcription in the same target folder as the transcript. For example, `meeting.txt` and `meeting.wav` appear side by side. Turning it off does not remove exported WAVs from earlier recordings or disable the private WAV used for interrupted-job recovery (section 8.3).

**Target folder:** Resolve the actual Documents directory using platform APIs, including when it has been redirected. Create the default target on first use. Before autosaving a selected folder, reject destinations that cannot be represented losslessly in settings or are known to lack the required filesystem guarantees (sections 7.3 and 16). Leave the previous choice unchanged and tell the user to choose another folder. If a saved or default destination fails these checks or becomes unavailable, block recording and offer an explicit fix. Keep the saved choice until the user chooses another folder or **Use default folder**; never silently redirect output. Show the effective destination near the filename preview and note that folders managed by sync services may upload saved files independently of masami.

### 6.3 Speech/Models settings tab

**Default recognition language** is the first control, above the model list. Its help text says that it tells TinyASR what language the user will speak and does not change menus or labels. The dropdown contains every language and script variant in the supported pack catalog, once per recognition language ID. List available languages first, alphabetically, then unavailable languages alphabetically as disabled options under a labelled **Pack not downloaded or unavailable** group. Use a labelled native select with a **Choose a recognition language** placeholder before the first choice. Show which packs provide an unavailable language in the searchable model list, not only in disabled options. If the chosen language loses all verified compatible packs, preserve and show the choice with a reason and a link to the relevant model rows; never silently switch languages.

Below the dropdown, list each supported TinyASR pack once, showing:

- Pack name and the languages it covers, with their language codes (for example `en-ru-uk`: English `en`, Russian `ru`, Ukrainian `uk`).
- Version: the pinned revision identifier the pack was verified against.
- Download size, and on-disk size once downloaded.
- State: Not downloaded, Downloading (with per-pack progress), Downloaded, In use, Update available, or Failed (with a reason and retry where applicable).

**Search:** Match language names and codes across all packs (for example “fin”, “fi”, or “Finnish”). List matching packs first and dim non-matching packs below them without disabling their controls or reducing contrast below WCAG AA. Label the groups and show the number of matches. Immediately below the search box, place an autosaved **Show only matching items** checkbox, off by default. When checked with a non-empty search, omit non-matching rows from the visible list and keyboard navigation. Preserve alphabetical order within each group. An empty query lists all packs regardless of the checkbox.

```mermaid
flowchart TD
    accTitle: Search and filter model packs
    accDescr: An empty search shows all packs. A non-empty search puts matches first and either dims or hides non-matches.
    change["Search text or filter changes"] --> query{"Search empty?"}
    query -->|Yes| allPacks["Show every pack alphabetically"]
    query -->|No| matches["Match language names and codes; show match count"]
    matches --> filter{"Show only matching items on?"}
    filter -->|No, default| grouped["Show matches first, then dimmed non-matches; sort each group"]
    filter -->|Yes| filtered["Show matches alphabetically; omit non-matches from keyboard navigation"]
```

**Actions:** Each row offers Download, Update (when a newer compatible pin ships with the app), and Delete. A pack acquired for an active recording or transcription cannot be deleted or replaced; state why in the row. Deleting a pack removes only its cached files. If it makes the selected language unavailable, block recording and offer download or another explicit language choice. Never download automatically.

**Download lifecycle:** Multiple packs can download at the same time up to a fixed concurrency limit. Each pack has one shared download job, with progress, cancellation, retry, and errors. Check available disk space before starting and handle write errors that occur after the check. Use pinned URLs and SHA-256 verification before making a pack available. Announce meaningful milestones rather than every progress tick.

**Retention:** Installing a newer version of masami never deletes previously downloaded models; the model cache is version-independent and survives upgrades.

### 6.4 Accessibility and autosave feedback

Use labelled native controls and keyboard-operable tabs with visible focus. Keep tab order logical, restore focus when dialogs close, and support high-contrast/forced-colours modes. Show a check icon and **Saved** beside the changed setting for three seconds after Rust confirms persistence. Announce the save politely; the icon is decorative. While saving, display **Saving…** if the write is not immediate. If a save fails, keep the last saved value authoritative and show an inline error with Retry. Neither failure nor invalid input shows **Saved**. Section 13 defines persistence behaviour.

## 7. Filename template system

Support literal text and the six allowlisted `{name}` tokens below. Do not support format modifiers, nested expressions, or brace escapes.

**Crate choice:** [`strfmt`](https://docs.rs/strfmt/latest/strfmt/fn.strfmt.html) can substitute named variables at runtime, but also accepts formatting modifiers. [`TinyTemplate`](https://docs.rs/tinytemplate/latest/tinytemplate/syntax/index.html) adds context paths, conditionals, and loops. Neither removes the need to parse incomplete tokens for autocomplete or to enforce filename rules. For v1, use one small Rust parser and variable catalog for inspection, validation, and rendering rather than adding a rendering crate and validating a second grammar.

### 7.1 Supported variables

| Variable | Description | Example |
|---|---|---|
| `{date}` | Recording start date | 2026-12-31 |
| `{time}` | Recording start time | 143025 |
| `{datetime}` | Date and time | 2026-12-31_143025 |
| `{language}` | Recognition language ID from the model catalog | en |
| `{timestamp}` | Unix timestamp in seconds | 1798720225 |
| `{uuid}` | Unique recording identifier | 3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34 |

All filename variables must be resolved from the same recording metadata object. The timestamp is generated when recording starts. `{time}` and `{datetime}` use the local UTC offset captured with that timestamp, so recovery produces the same names even after a timezone or daylight-saving change.

**Worked example:** A recording starts at `2026-12-31T14:30:25+02:00` with recognition language `en`, even though the app interface is in Finnish. The default template produces `2026-12-31_143025_en`. If `2026-12-31_143025_en.txt` already exists and the next candidate is free, save `2026-12-31_143025_en_2.txt`. With **Save audio recordings** on, its companion is `2026-12-31_143025_en_2.wav` in the same directory. With it off, publish only the transcript.

### 7.2 Default template and collision handling

Default template: `{date}_{time}_{language}`. If a candidate filename is occupied, try `_2`, `_3`, and so on. Treat either requested output's name being occupied as a collision when choosing the base. When audio is retained, it shares the transcript's base name. Once the transcript is published, a concurrent conflict on the WAV is reported as an audio save failure rather than overwriting a file or choosing a different WAV base.

### 7.3 Sanitisation and path safety

**Native paths:** Use `String`/`&str` for templates and generated names. Keep paths returned by the Rust folder picker or filesystem in `PathBuf`/`&Path`, and keep existing filename components in `OsString`/`&OsStr`. Convert a generated name to a native path component only after validating it. Do not assume an existing path is UTF-8 or normalise it as part of conversion. A lossy conversion is allowed for display only; never use it to persist a path, compare filesystem identity, or perform I/O.

Validation must reject unknown variables, unmatched braces, empty templates, path separators, invalid filesystem characters, and reserved filenames. In addition, the Rust backend must:

- Reject any template containing `/`, `\`, `..`, null bytes, or control characters before resolution.
- Recompute and validate the fully rendered filename in Rust; never accept a filename from the frontend as a write path. Apply portable filename rules on all platforms: reject `.` and `..`, Windows-illegal characters such as `:`, trailing dots or spaces on the rendered base, and reserved device names such as `CON`, `NUL`, `COM1`, and `LPT1`, even with an extension or different case.
- Reserve space for the extension and collision suffix when checking the rendered base against the supported component limit; check the actual final candidate and full path again before writing. Account for bytes on Unix and UTF-16 code units on Windows where those limits apply. If the name or path is too long, tell the user to shorten the template or choose a different folder; do not silently truncate names or overwrite files.
- Resolve the user-selected directory to a trusted directory handle. Perform staging, publication, and cleanup relative to that handle, using validated single-component names and refusing untrusted symlink or reparse-point traversal. String canonicalisation and a second path check are not security boundaries. Document supported filesystem semantics and refuse writes when the required guarantees are unavailable.
- Exclusively create a unique staging file in the destination, write and flush it, then publish it with an atomic **no-replace** operation verified for the OS and filesystem. Sync the directory where supported. Use the filesystem's collision result as authoritative, including case and Unicode-equivalence collisions. Never create an empty final-name placeholder or rename over an existing output.
- Publish the transcript first. If the optional WAV cannot be published, keep the complete transcript and report partial success. Two separate files are not a single atomic commit. Journal publication attempts so an interrupted job does not silently publish a duplicate (section 8.4).

```mermaid
flowchart TD
    accTitle: Safe transcript and WAV publication
    accDescr: Publish a complete transcript without overwriting files, then save the intermediate WAV beside it only if requested.
    resolve["Resolve and validate name; open trusted destination directory"] --> choose["Choose a base name available for requested outputs"]
    choose --> stage["Stage and flush transcript; journal the attempt"]
    stage --> publish{"Publish transcript without replacing?"}
    publish -->|Name collision| suffix["Try the next numbered suffix"]
    suffix --> choose
    publish -->|Other failure| error["Report transcript save failure"]
    publish -->|Success| retain{"Save audio recordings on?"}
    retain -->|No, default| saved["Report saved transcript"]
    retain -->|Yes| audio["Stage, flush, and journal a copy of the intermediate WAV"]
    audio --> wav{"Publish WAV with same base name and no replacement?"}
    wav -->|Yes| savedBoth["Report saved transcript and WAV"]
    wav -->|No| partial["Keep transcript; report WAV save failure"]
```

### 7.4 Autocomplete

On input or caret changes, the vanilla TypeScript combobox calls the read-only Rust command `inspect_filename_template` with the draft text and caret offset (section 15). Rust returns the matching variable IDs and replacement range when the caret is in a template token, including an incomplete token. Rust is the only source of token parsing and matches. The frontend localises labels and handles keyboard, pointer, and insertion behaviour.

Support arrow-key navigation, Enter or click to select, Escape to close, and Tab to move to the next control. Replace only the returned token range, preserving surrounding text. Coalesce rapid input updates and ignore a response if the draft or caret has changed. A current response may update validation and preview after dismissal, but must not reopen suggestions. Expose suggestion state using the accessible combobox pattern; no frontend autocomplete library is needed.

```mermaid
flowchart TD
    accTitle: Insert a filename variable
    accDescr: Rust inspects the draft and caret. The frontend displays matching variables and inserts the selected token into the returned range.
    draft["Edit the draft or move the caret"] --> inspect["Call the Rust inspection command through Tauri"]
    inspect --> suggest["Show current suggestions, validation, and preview"]
    suggest -->|Keep typing| draft
    suggest -->|Arrow keys| suggest
    suggest -->|Enter or click a suggestion| insert["Insert selected variable at the cursor"]
    suggest -->|Escape| dismiss["Close suggestions without inserting"]
    suggest -->|Tab| next["Move focus to the next control"]
    insert --> inspect
```

### 7.5 Documentation and preview

Display the Rust catalog of available variables directly below the input, translated into the app language. Use inspection results for validation and a live preview from example metadata and the saved output format. Indicate that collisions may add a suffix; previewing never probes the destination. Autosave only valid templates; while an edit is invalid, explain why and show that the last saved template still applies. Rust revalidates on save and at publication; preview is not authorisation to write a file.

## 8. Audio recording

### 8.1 Capture and permission handling

Use `cpal` for capture. Enumerate available microphones, select the OS default input device, and capture audio samples. The initial version does not require microphone selection in settings.

Distinguish “no device enumerated”, “permission denied at OS level”, and “device present but capture fails” when the OS exposes enough information. Otherwise show a combined device/permission diagnostic with steps for both. On macOS, the hardened runtime requires the `com.apple.security.device.audio-input` entitlement. On Windows, the OS privacy toggle can hide devices from enumeration. On Linux, sandboxed environments can block device access independently of the app. Re-check microphone access when the user retries Start Listening.

Handle device loss during recording (unplug, Bluetooth disconnect, OS privacy toggle): stop capture, transcribe what was collected if it forms usable audio, and show an actionable warning in the window. If nothing usable was captured, say so and do not produce a transcript.

```mermaid
flowchart TD
    accTitle: Microphone access and device loss
    accDescr: Check microphone access when starting. If the device is lost mid-recording, process usable audio with a warning.
    start["Start or retry after model and destination preflight"] --> access{"Default microphone accessible?"}
    access -->|No| error["Show actionable device or permission guidance"]
    error -->|User retries| start
    access -->|Yes| record["Capture audio"]
    record -->|Device lost| stop["Stop capture and release microphone"]
    stop --> usable{"Usable audio captured?"}
    usable -->|Yes| process["Transcribe captured audio and warn that the recording is incomplete"]
    usable -->|No| noOutput["Report that no usable audio was captured"]
```

### 8.2 Internal audio format

Use PCM, mono, 16-bit signed integer, 16,000 Hz. Capture at the device’s supported rate and resample to the inference rate. Avoid expensive processing inside the real-time audio callback; transfer samples through a bounded channel to a worker thread.

Use a bounded non-blocking channel. If an overflow would lose samples, signal the controller to stop and fail the recording rather than blocking the real-time callback or publishing a normal-looking incomplete transcript. Log aggregate overflow counts for diagnosis.

```mermaid
flowchart TD
    accTitle: Audio capture and backpressure
    accDescr: The real-time callback sends samples without blocking. A worker converts samples and writes the private WAV. Overflow stops the recording.
    mic["OS default microphone"] --> callback["Capture at the device rate"]
    callback --> queue{"Room in the bounded channel?"}
    queue -->|Yes| worker["Worker converts and resamples to 16 kHz mono PCM"]
    worker --> spool["Write samples to the private WAV"]
    queue -->|No| fail["Signal overflow; stop and fail the recording"]
```

### 8.3 Private WAV and optional audio export

Write each recording to a private application-local data directory that survives reboot and is not an OS temporary directory subject to sweeping. Finalise the PCM WAV header and flush the file before recording a durable, atomic recovery entry; inference cannot begin before both are committed. Use 0600 files and 0700 directories on Unix, and user-only ACLs on Windows. **Save audio recordings** is off by default. When enabled, publish a copy of that intermediate WAV as `<resolved-filename>.wav` in the same target directory as the transcript. When off, never export a WAV. The private working copy is independent of this setting and may remain after an interruption until recovery is resolved; explain this in Settings.

Use disk-backed capture and test free-space exhaustion during writing. Four hours of 16 kHz, 16-bit mono PCM is about 440 MiB before decoding; WAV size is not a bound on peak inference memory. Use four hours as a design ceiling, not a release promise. Set the shipped duration cap from measured memory and latency on baseline hardware (section 17), enforce it with a monotonic timer, and inform the user when it stops the recording.

### 8.4 Interrupted transcription recovery

- Persist one recovery entry per active job: recording ID, WAV identity and format, original recording metadata and settings snapshot, and output publication state. Keep recovery metadata private. Validate the journal and WAV; derive spool paths from validated recording IDs, never from a path supplied by the webview.
- On launch, reconcile the journal before deleting orphans. Remove incomplete capture spools with no valid recovery entry and report that the recording could not be recovered when detected. Keep a finalised pending WAV even when audio export was off. Do not resume inference or activate the microphone automatically.
- If a job is pending, open a dialog identifying the recording by time and language, with **Restart transcription**, **Discard recording**, and **Later**. Restart reads the saved WAV from the beginning and uses the original job settings. If the model or destination is no longer usable, leave the job pending and offer explicit remedies, such as installing a supported pinned pack for the same language or approving a new destination. Discard removes the private WAV and journal, not already published outputs. Later preserves the job and makes the dialog reachable again. Allow only one unresolved recording in v1; explain why Start requires resolving it first.
- Journal each output's candidate name and staged file identity before publication. On restart, reconcile a published output by matching identity, not just a filename. If the transcript is already published, never transcribe again merely because cleanup was interrupted; finish any pending optional WAV publication or cleanup. If publication cannot be safely determined, explain the ambiguity and require a user decision before writing again.
- Delete the private WAV after successful completion, no speech, explicit discard, or a terminal failure of an uninterrupted job. A resumed job that fails stays pending for another explicit decision. Report cleanup failures and retry at the next launch without treating a completed job as pending. Do not impose an age-based deletion policy on a valid pending recording.

```mermaid
flowchart TD
    accTitle: Recover an interrupted transcription
    accDescr: On launch, reconcile the journal before cleanup. A pending job requires an explicit recovery choice; restarting never opens the microphone.
    launch["Launch after interruption"] --> journal{"Valid recovery record and WAV?"}
    journal -->|No| orphan["Clean up incomplete spools; report lost recording when detected"]
    journal -->|Yes| status{"Transcript publication status?"}
    status -->|Already published| finish["Finish pending optional WAV publication or cleanup; do not transcribe again"]
    status -->|Uncertain| decision["Explain ambiguity and require a decision before writing again"]
    status -->|Not published| prompt{"Recovery dialog: user choice?"}
    prompt -->|Later| hold["Keep job pending"]
    prompt -->|Discard recording| discard["Delete private WAV and journal; keep any published files"]
    prompt -->|Restart transcription| check{"Model and destination usable?"}
    check -->|No| fix["Keep job pending and show what to fix"]
    check -->|Yes| resume["Start inference from the saved WAV, not the microphone"]
    resume --> outcome{"Job settled successfully?"}
    outcome -->|Yes| finish
    outcome -->|No| fix
```

**Private recovery entry example:** This is the recording from section 7.1, after the transcript has been staged but before publication is confirmed. Store the journal as versioned JSON so it can be validated and migrated independently of settings. The WAV stays a binary file; the journal does not embed audio or transcript text.

```json
{
  "schemaVersion": 1,
  "jobId": "3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34",
  "startedAt": "2026-12-31T14:30:25+02:00",
  "durationMs": 42000,
  "recognitionLanguage": "en",
  "model": { "packId": "en-ru-uk", "revision": "fixture-revision-1" },
  "wav": {
    "fileIdentity": "fixture-wav-id",
    "encoding": "pcmS16Le",
    "sampleRateHz": 16000,
    "channels": 1,
    "bitsPerSample": 16
  },
  "output": {
    "targetDirectory": "/home/example/Documents/masami-transcriptions",
    "directoryIdentity": "fixture-directory-id",
    "transcriptionFormat": "txt",
    "filenameTemplate": "{date}_{time}_{language}",
    "saveAudio": true
  },
  "publication": {
    "transcript": {
      "state": "publishing",
      "candidateName": "2026-12-31_143025_en_2.txt",
      "stagedFileIdentity": "fixture-staged-transcript-id"
    },
    "audio": { "state": "pending" }
  }
}
```

The path, model revision, and file identities above are synthetic. File identities represent opaque, platform-specific evidence, not names the frontend can send or the backend can trust without checking. Derive the private WAV path from `jobId`. On the next launch, reopen the saved native path and verify it still identifies the authorised directory before reconciling a `publishing` entry against the candidate's actual identity. If the directory was replaced, is unavailable, or cannot be verified, keep the job pending and ask the user to restore access or explicitly approve a destination; do not silently resolve the current Documents folder again. A matching path or filename alone never proves identity or publication. If publication remains uncertain, require a decision before writing again. The recovery dialog receives a summary, not this journal. Recovery does not depend on automatic app launch after a reboot.

## 9. TinyASR integration

### 9.1 Runtime and licensing

Use the native Rust implementation from [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr). Prefer direct integration as a Rust crate dependency; the library also ships a C API (`libtinyasr.a` with headers under `include/`) as a fallback if the crate route proves unsuitable. Do not reimplement TinyASR using Candle.

TinyASR is a multithreaded Rust library of quantised INT4 Zipformer models: 38 language packs covering 75 languages and script variants, each roughly 30–38 MiB downloaded and on the order of 50–120 MiB of RAM once loaded. It includes punctuation and capitalisation, word timestamps, Silero VAD–based silence filtering, and a second decoding pass over the finished recording for higher accuracy, which matches masami’s transcribe-after-stop flow. Pin the exact revision used and record it in the About tab.

**Licensing:** TinyASR was originally released under GPL-3.0-or-later and relicensed to Apache-2.0 on 29 December 2026, covering both the runtime code and the model files; the separate app-store licence exception was removed in the same change. Third-party components retain their own licences: Silero VAD is MIT, and the models were trained primarily on YODAS v3 (CC BY 3.0), which requires attribution. Because the relicence is recent, verify the licence of the pinned revision at integration time and record the result. Apache-2.0 removes the GPL source-availability obligations, but attribution and licence notices for TinyASR, Silero VAD, and the training-data sources must still ship in the About tab and in every distribution package.

Keep the `TranscriptionEngine` abstraction so an alternative backend can be substituted if a future licence change or platform requirement makes that necessary.

### 9.2 Model management and integrity verification

Store explicitly downloaded models in the platform-specific application data directory, for example `~/Library/Application Support/masami/models/` on macOS. Reuse compatible cached models without internet access.

**Language pack selection:** Persist the user's explicit recognition language ID, independently of the app locale. Build the dropdown and language-to-pack mapping from the pinned catalog. When multiple installed compatible packs cover the same language, use a deterministic catalog priority with a stable pack-ID tiebreaker. Acquire the selected revision for the job so changes to Settings or the model library cannot alter in-flight recognition. Do not fall back to another language.

**Model library:** Manage packs in **Speech/Models** (section 6.3). The app ships the authoritative catalog of supported language IDs, display names, compatible revisions, sizes, URLs, and hashes. A cached revision remains on disk across upgrades; show when it needs an update before use. Do not source pins or URLs from a mutable remote manifest.

**Integrity verification:** Pin artifact sizes, SHA-256 hashes, and HTTPS URLs in the app. Use TLS with standard certificate validation and restrict redirects to approved HTTPS hosts. Stage each download privately, enforce the expected size, and publish only after verification. Re-verify the exact bytes the engine will consume before loading a cached artifact; a pathname checked and then reopened is not sufficient. Reject mismatches and expose an actionable retry. Never accept a model path or URL from the frontend.

An explicit Start can proceed only after the chosen model is verified and ready. Progress shows in Settings; downloads are user-initiated and independently cancellable, and never grant permission to start recording.

```mermaid
flowchart TD
    accTitle: Download and verify a language pack
    accDescr: A user-requested download becomes available only after size and hash verification. The engine rechecks the exact bytes before loading.
    request["User selects Download or Update"] --> capacity{"Enough disk space?"}
    capacity -->|No| error["Show actionable error and Retry"]
    capacity -->|Yes| download["Download from the pinned HTTPS source into private staging"]
    download -->|Cancelled| cancel["Discard the staged download"]
    download -->|Network or write failure| error
    download -->|Complete| verify{"Size and SHA-256 match the pins?"}
    verify -->|No| error
    verify -->|Yes| cache["Publish verified pack to cache and update language availability"]
    cache -->|Job needs this pack| load{"Exact bytes match before loading?"}
    load -->|No| error
    load -->|Yes| engine["Load the requested model"]
    error -->|User retries download| request
```

### 9.3 Background processing

Inference must run outside the UI thread. Use a dedicated worker managed by the Rust backend that loads the model, accepts audio input, performs recognition, returns transcription results, reports errors, and releases resources when appropriate. Keep loaded models cached while the application is running. Transcription of a completed recording uses TinyASR’s full-context second pass for best accuracy; streaming mode is not used in v1.

## 10. Localisation

The application uses `en-US` as its source language. Supported locales: `en-US`, `fi-FI`, `fr-FR`, `pt-BR`.

On first launch, read the operating system’s preferred locales, find the first supported locale, and use it; otherwise use `en-US`. The user can override the **Application language** in **Configuration**. Once persisted, update the window's language metadata, labels, alphabetical ordering, and tray labels without a restart or focus loss. App language changes never change the recognition language, and changing the recognition language never changes the app locale.

```mermaid
flowchart TD
    accTitle: Resolve the app language
    accDescr: The app uses an explicit interface language when set, otherwise it follows the supported OS preference or falls back to English.
    setting["Read saved App language"] --> automatic{"Set to OS automatic?"}
    automatic -->|No| update["Apply interface locale and refresh labels and ordering"]
    automatic -->|Yes| os{"Any supported OS preference?"}
    os -->|Yes| matched["Use the first supported locale"]
    os -->|No| fallback["Use en-US"]
    matched --> update
    fallback --> update
```

Use a small custom localisation module with typed keys in `src/locales/`. Do not introduce a large internationalisation framework. For dates and other locale-sensitive display values, use the browser’s `Intl` APIs. Filename variables must remain stable and independent of interface language.

CI must fail when any locale is missing a key that exists in `en-US`, so translations cannot silently regress; a pseudo-localisation build is used in manual testing to expose hardcoded strings.

## 11. Colour themes

Support three theme modes: Light, Dark, and OS. Default: OS. The interface must be monochrome; use only shades of grey for backgrounds, text, borders, buttons, inputs, tabs, and focus indicators. All text and control combinations must meet WCAG AA contrast in both themes, and focus indicators must be clearly visible. The tray icon is the only element that changes colour according to application state.

Use CSS variables for light and dark palettes and `prefers-color-scheme` media queries for OS mode. Theme changes must take effect immediately.

## 12. About tab

The **About** tab contains the app name, version from application metadata, and a short description. Include the app licence, TinyASR pinned revision and runtime and model licences, Silero VAD and training-data attribution, all required third-party notices, and links to the project repository and upstream resources. Make licence text and notices available offline. Open approved HTTPS links in the system browser instead of navigating the app webview.

## 13. Configuration persistence

Store settings in the platform-specific application configuration directory as JSON:

```json
{
  "schemaVersion": 1,
  "transcriptionFormat": "txt",
  "filenameTemplate": "{date}_{time}_{language}",
  "targetFolder": null,
  "saveAudio": false,
  "notifyOnCompletion": false,
  "appLanguage": "auto",
  "theme": "os",
  "recognitionLanguage": null,
  "showOnlyMatchingModels": false
}
```

`targetFolder: null` means the default output directory under Documents. `appLanguage: "auto"` means automatic OS locale detection for the interface only. `recognitionLanguage: null` means speech setup is not complete. Store the first-run completion marker in private app state, set after the user's language choice is saved and a compatible pack is ready. The model search query is not a setting.

**Path persistence:** In v1, store native paths in settings and in the recovery journal as JSON strings only when conversion to a Unicode string and back preserves the original native representation (`OsStr`) exactly. Check this before committing a selection or using the resolved default, and reject a path that cannot round-trip with an actionable error. Do not use `to_string_lossy()` for persistence. Reconstruct a `PathBuf` on load; each recovery entry stores the resolved destination for its own job, even when the settings value is `null`.

**Autosave:** Persist each validated setting change independently; there is no Save or Cancel button. Apply discrete controls immediately. Debounce valid filename-template edits briefly and flush a pending valid change on blur or window close. Rust serialises per-field patches so overlapping saves cannot revert other settings. Confirm only the persisted value for the latest edit; stale responses must not change the UI or show **Saved** for a newer edit. Failed writes retain the previous committed value and surface the error.

```mermaid
flowchart TD
    accTitle: Autosave a setting
    accDescr: Only valid edits are submitted. Saved appears beside a field for three seconds once the latest edit is durably committed.
    edit["User changes a setting"] --> valid{"Edit valid?"}
    valid -->|No| invalid["Explain the issue; keep last saved value"]
    valid -->|Yes| patch["Send field patch; debounce filename typing"]
    patch --> persist["Rust serialises the patch and atomically replaces the config"]
    persist --> latest{"Response for latest edit to this field?"}
    latest -->|No| stale["Do not change this field's feedback"]
    latest -->|Yes| result{"Write succeeded?"}
    result -->|Yes| saved["Show check icon and Saved for three seconds"]
    result -->|No| failed["Keep last committed value; show inline error and Retry"]
```

**Persistence:** Write a unique temporary file in the config directory, flush it, atomically replace the config, and sync the directory where supported. Maintain a last known-good backup with the same private permissions (0600 on Unix and user-only access on Windows). Validate and migrate settings on load. If the primary is missing or invalid, recover the backup and tell the user; if neither is usable, report the reset rather than silently presenting fresh defaults. If a saved destination is unavailable, keep it and surface the problem as in section 6.2. Use `serde` and `serde_json` in Rust.

```mermaid
flowchart TD
    accTitle: Load or recover configuration
    accDescr: Try the main configuration, then the last known-good backup. Tell the user about a recovery or reset and never silently redirect output.
    load["Load and validate primary configuration"] --> primary{"Valid or migratable?"}
    primary -->|Yes| useConfig["Use the loaded settings"]
    primary -->|No| backup{"Valid last known-good backup?"}
    backup -->|Yes| restore["Restore the backup and notify the user"]
    backup -->|No| defaults["Use defaults and report a reset if prior settings existed"]
    restore --> useConfig
    defaults --> useConfig
    useConfig --> destination{"Saved destination unavailable?"}
    destination -->|Yes| warn["Keep saved choice and show an action to fix it"]
    destination -->|No| ready["Settings are ready"]
```

## 14. Project structure

```
masami/
├── package.json
├── package-lock.json
├── tsconfig.json
├── vite.config.ts
├── .oxlintrc.json
├── index.html
├── README.md
│
├── src/
│   ├── main.ts
│   ├── styles/
│   │   ├── base.css
│   │   ├── themes.css
│   │   └── settings.css
│   ├── components/
│   │   ├── settings.ts
│   │   ├── app-settings.ts
│   │   ├── speech-settings.ts
│   │   ├── about.ts
│   │   └── filename-autocomplete.ts
│   ├── services/
│   │   ├── tauri.ts
│   │   ├── settings.ts
│   │   └── localisation.ts
│   ├── locales/
│   │   ├── en-US.json
│   │   ├── fi-FI.json
│   │   ├── fr-FR.json
│   │   └── pt-BR.json
│   └── types/
│       ├── settings.ts
│       └── state.ts
│
├── src-tauri/
│   ├── Cargo.toml
│   ├── Cargo.lock
│   ├── rust-toolchain.toml
│   ├── deny.toml
│   ├── tauri.conf.json
│   ├── capabilities/
│   │   └── settings-window.json
│   ├── icons/
│   │   ├── tray-blue.png
│   │   ├── tray-red.png
│   │   ├── tray-yellow.png
│   │   └── tray-violet.png
│   ├── src/
│   │   ├── main.rs
│   │   ├── lib.rs
│   │   ├── app_state.rs
│   │   ├── tray.rs
│   │   ├── commands.rs
│   │   ├── settings.rs
│   │   ├── localisation.rs
│   │   ├── filenames.rs
│   │   ├── storage.rs
│   │   ├── recovery.rs
│   │   ├── audio/
│   │   │   ├── mod.rs
│   │   │   ├── capture.rs
│   │   │   ├── permission.rs
│   │   │   ├── resample.rs
│   │   │   └── wav.rs
│   │   └── transcription/
│   │       ├── mod.rs
│   │       ├── engine.rs
│   │       ├── models.rs
│   │       └── tinyasr.rs
│   └── tests/
│       ├── output_safety.rs
│       ├── model_integrity.rs
│       └── recovery.rs
│
├── tests/
│   ├── filename-template.test.ts
│   ├── localisation-completeness.test.ts
│   └── speech-settings.test.ts
│
├── .github/
│   └── workflows/
│       └── ci.yml
│
└── docs/
    ├── architecture.md
    ├── configuration.md
    ├── localisation.md
    └── development.md
```

Rust unit and integration tests live inside `src-tauri/` following Cargo conventions (`#[cfg(test)]` modules and `src-tauri/tests/`).

## 15. Tauri commands, events, and capabilities

### Commands

Expose a minimal backend API:

- `get_settings`
- `update_settings`
- `inspect_filename_template`
- `get_app_info`
- `get_app_state`
- `get_model_status`
- `list_models`
- `download_model`
- `cancel_model_download`
- `delete_model`
- `select_target_folder`
- `start_recording`
- `stop_recording`
- `resolve_recovery`
- `open_about_link`

`get_app_state` returns startup readiness, current state, last outcome, and a pending recovery summary if applicable. `list_models` returns the full catalog; `get_model_status` uses the same per-pack data shape. Download and update use the same command with a pack ID; Rust selects the pin. Cancellation identifies both the pack and the active download. `update_settings` accepts a typed single-field patch; select an output directory through the native picker or explicitly restore the default, never by submitting a raw path. Recording commands request state transitions, not direct device access. Recovery accepts `jobId` and `action` (`restart`, `discard`, or `later`), not WAV or output paths. About links are identified by a fixed ID, not an arbitrary URL.

### Data conventions

Use JSON-compatible Rust DTOs at the Tauri boundary, with `camelCase` fields and enum values. Use discriminated objects for outcomes and stable error codes with only the context the UI needs to localise the message. Use RFC 3339 timestamps with the captured UTC offset for recording start times, integer milliseconds for durations, and integer bytes for sizes. Keep the catalog's recognition language IDs separate from interface locales. A `jobId` is the recording UUID and survives recovery; identify worker attempts internally so a late result from an abandoned attempt cannot affect the same job after retry. A `downloadId` identifies one download attempt.

`schemaVersion` identifies a persisted file format, not a live update. Settings, app state, and models each have their own increasing revision within a running backend. Revisions are not compared across topics or launches. Paths returned for display (such as a result in `get_app_state`) are read-only strings for the authorised window; they are not path arguments. Do not put transcript text, audio, private spool paths, or native file identities into events. Model responses expose catalogue IDs and display metadata, not download URLs or cache paths.

**Inspecting a template draft.** `inspect_filename_template` accepts the draft and caret in UTF-16 code units, matching the browser input's `selectionStart`. The following JSON uses a supplementary Unicode character before `{da}` to demonstrate why these offsets are not Rust UTF-8 byte positions:

```json
{
  "template": "\ud83c\udfa4_{da}_notes",
  "caretUtf16": 6
}
```

```json
{
  "variableIds": ["date", "datetime", "language", "time", "timestamp", "uuid"],
  "issues": [{ "code": "unknownVariable", "variableId": "da" }],
  "preview": null,
  "completion": {
    "replaceStartUtf16": 3,
    "replaceEndUtf16": 7,
    "suggestions": ["date", "datetime"]
  }
}
```

The replacement range is start-inclusive and end-exclusive; selecting `date` replaces `{da}` with `{date}` and leaves `_notes` untouched. `completion` is `null` outside a completable token. Reject out-of-range offsets or offsets that split a surrogate pair. Return issues for an invalid draft without suppressing valid suggestions. The handler reads the current output format from app state and does not access the filesystem or write settings.

**Autosaving a recognition language.** `update_settings` receives:

```json
{
  "patch": { "field": "recognitionLanguage", "value": "en" }
}
```

After the write succeeds, the command returns the same committed change that `settings-changed` emits:

```json
{
  "settingsRevision": 7,
  "change": { "field": "recognitionLanguage", "value": "en" }
}
```

`get_settings` returns `{ settingsRevision, settings }`, where `settings` is the complete set of values from section 13, excluding the disk-only `schemaVersion`. An unavailable language is rejected with a localisable error such as `{ "code": "recognitionLanguageUnavailable", "languageId": "en" }`; it does not advance the revision or show **Saved**. Only the invoking edit's successful response drives that field's **Saved** feedback; the event keeps other views in sync.

**Model status while a download is running.** `get_model_status` returns a revision and one pack; `list_models` returns that revision and a `packs` array of the same row shape. These sizes and the pin are fixture values, not distribution metadata.

```json
{
  "modelsRevision": 12,
  "pack": {
    "packId": "en-ru-uk",
    "languages": [
      { "id": "en", "name": "English" },
      { "id": "ru", "name": "Russian" },
      { "id": "uk", "name": "Ukrainian" }
    ],
    "pinnedRevision": "fixture-revision-1",
    "installedRevision": null,
    "downloadSizeBytes": 35651584,
    "onDiskBytes": 0,
    "status": "downloading",
    "available": false,
    "download": {
      "downloadId": "8a2b199c-8274-403d-9ea6-a7c09e2ba267",
      "receivedBytes": 6291456,
      "totalBytes": 35651584
    }
  }
}
```

`available` means a compatible verified model can be used; it can still be true while downloading an update. `download` is `null` when there is no active attempt. Transfer completion alone does not make a newly downloaded pack available; verification must succeed first.

### Capabilities

Explicitly allowlist app commands in the settings window's capability; verify that an unprivileged webview cannot invoke them. The native Rust tray needs no webview capability. Call the dialog plugin from Rust only. Do not grant the webview direct dialog, filesystem, shell, HTTP, or unrestricted opener access. Validate settings, IDs, and state transitions in Rust regardless of frontend validation.

Enforce a strict Content Security Policy, use bundled resources only, block remote navigation in the webview, keep `withGlobalTauri` disabled, and disable devtools in release. Remote origins must not have access to the Tauri API.

### Events

| Event | Payload and meaning |
|---|---|
| `app-state-changed` | `appRevision`, `state`, `activeJobId` (nullable). Refresh the app snapshot for readiness, the last result, and recovery details. This event also covers changes to snapshot data that do not change `state`. |
| `settings-changed` | `settingsRevision` and one committed `change`, as shown above. |
| `transcription-completed` | `appRevision`, `jobId`, and `outcome`: `saved` with a separate WAV result, or `noSpeech` with no output. |
| `transcription-failed` | `appRevision`, `jobId`, and structured `error`. Use this when the job fails, not when only the optional WAV fails after the transcript is saved. |
| `model-download-progress` | `modelsRevision`, `packId`, `downloadId`, `receivedBytes`, and `totalBytes`. Ignore progress from superseded attempts. |
| `models-changed` | `modelsRevision` and `packId`. Refresh the row or catalog when the download lifecycle or a pack's availability changes. |

**Recovery snapshot.** After a forced quit before publication, `get_app_state` may return the following. `pendingRecovery` is `null` when no decision is needed; `activeJobId` remains `null` until the user elects to restart.

```json
{
  "appRevision": 1,
  "state": "recoveryPending",
  "activeJobId": null,
  "readiness": { "kind": "blocked", "reason": "recoveryPending" },
  "lastOutcome": null,
  "pendingRecovery": {
    "jobId": "3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34",
    "startedAt": "2026-12-31T14:30:25+02:00",
    "durationMs": 42000,
    "recognitionLanguage": "en"
  }
}
```

**Result event after restart.** This `transcription-completed` payload tells the UI that the transcript is available, even though an external file occupied the companion WAV name after transcript publication. Fetch `get_app_state` to display the saved transcript's location.

```json
{
  "appRevision": 5,
  "jobId": "3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34",
  "outcome": {
    "kind": "saved",
    "audio": { "kind": "failed", "error": { "code": "outputNameOccupied" } }
  }
}
```

The other saved-audio results are `{ "kind": "notRequested" }` and `{ "kind": "saved" }`. A no-speech outcome is `{ "kind": "noSpeech" }` with no audio result. The app snapshot's `lastOutcome` carries `jobId` and `outcome`; for `saved`, it also includes `transcriptDisplayPath` and includes `audioDisplayPath` only when the WAV was exported successfully. A failed job has an outcome of `failed` with the same structured error as its failure event.

The Rust backend is authoritative. Subscribe to scoped events before fetching initial snapshots. Reconcile against the latest revision per topic; refresh the relevant snapshot if events were missed or a patch cannot be applied safely. Ignore stale snapshots or events rather than replacing newer UI data.

### Logging and privacy

Write local logs with `tracing` using a documented size and age limit. Log error codes and recording IDs, not transcript text, audio, raw paths, or unsanitised upstream error strings. There is no remote logging or telemetry. Runtime network access is limited to requested model downloads; About links open outside the app at the user's request.

## 16. Platform-specific requirements

### 16.1 Settings webview on all platforms

[Tauri uses the platform webview](https://v2.tauri.app/concept/process-model/): WKWebView on macOS, WebView2 on Windows, and WebKitGTK on Linux. Rendering bundled HTML, CSS, and JavaScript is separate from both OS privacy consent and [Tauri capabilities](https://v2.tauri.app/security/capabilities/). Serve the production assets through Tauri's bundled app origin. Match the capability to the Settings window label, register custom commands for allowlisting with the Tauri app manifest, and grant only its required commands and event subscriptions (section 15). The webview never asks for microphone or filesystem access; those operations are native Rust responsibilities.

Smoke-test the actual release artifact, not just `tauri dev`: on a clean profile with prerequisites installed and the network disabled, open Settings, render every tab, read settings through IPC, and receive a state event. The window must work with microphone, folder, and notification access unavailable; only the feature that needs the access may be blocked. Report webview initialisation or Settings boot failures with an actionable diagnostic rather than leaving a blank window.

### 16.2 macOS

- **WebKit:** macOS provides [WKWebView](https://developer.apple.com/documentation/webkit/wkwebview); there is no separate WebKit install, privacy prompt, or app entitlement for displaying bundled Settings content. Do not add App Transport Security exceptions, broad `file://` access, or [Hardened Runtime exceptions](https://developer.apple.com/documentation/security/hardened-runtime) for this UI. If Settings is blank, check the packaged asset paths, Content Security Policy, webview startup, and Tauri capability before changing entitlements.
- **Microphone:** Include [`NSMicrophoneUsageDescription`](https://developer.apple.com/documentation/bundleresources/information-property-list/nsmicrophoneusagedescription) in the app bundle's `Info.plist` and [`com.apple.security.device.audio-input`](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.audio-input) in the signed entitlements. Use Tauri's `bundle.macOS.infoPlist` and `bundle.macOS.entitlements` to supply these files. Neither setting grants user consent: [check native audio authorisation and request it if undetermined](https://developer.apple.com/documentation/avfoundation/requesting-authorization-to-capture-and-save-media) on the first explicit Start, before opening the stream. On denial, point to **System Settings → Privacy & Security → Microphone** and recheck on Retry. Opening Settings or downloading a model must not request microphone access.
- **Files:** Add [`NSDocumentsFolderUsageDescription`](https://developer.apple.com/documentation/bundleresources/information-property-list/nsdocumentsfolderusagedescription) to explain why macOS may prompt when accessing the default Documents destination. Use the native folder picker for other destinations. Test both default and picked paths, including denied access and recovery after relaunch. If access is blocked, point to **Privacy & Security → Files & Folders** or offer another destination; never require Full Disk Access.
- **Distribution:** Run as a menu-bar app with no Dock icon. Use a stable bundle identifier. Support Apple Silicon and set the minimum macOS version from the tested requirements of WKWebView, `cpal`, and TinyASR. [Sign with Developer ID Application, enable Hardened Runtime, and notarise](https://v2.tauri.app/distribute/sign/macos/); staple the notarisation ticket and test Settings and privacy prompts from the distributed `.dmg`. V1 is a direct distribution, not a Mac App Store App Sandbox build.

### 16.3 Windows

- **Webview:** Use the [Evergreen WebView2 Runtime](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution), not the Edge browser as a prerequisite. Keep Tauri's lightweight [bootstrapper installer mode](https://v2.tauri.app/distribute/windows-installer/#webview2-installation-options) for missing runtimes; document that this repair or first install may need internet. Use `offlineInstaller` if offering a fully offline installer. Test installer behaviour with the runtime already present and with it missing; Settings must work offline after provisioning.
- **Microphone and files:** As a classic desktop app, use Windows' [microphone privacy settings](https://support.microsoft.com/en-us/windows/privacy/turn-on-app-permissions-for-your-microphone-in-windows), not a WebView2 capture prompt or a packaged-app microphone capability. On denial, guide the user to **Settings → Privacy & security → Microphone**, including **Let desktop apps access your microphone**. Resolve Documents through the Known Folder API. Test redirected Documents and long paths in the picker and publisher; report access and path failures rather than requiring elevation or changing the destination.
- **Distribution:** Run in the notification area without an unnecessary taskbar window. Test notifications from the installed package, not the development runner. Use the Tauri installer, sign with Authenticode where available, and document SmartScreen warnings for unsigned builds.

### 16.4 Linux

- **Webview and packaging:** Use the [Tauri Linux build prerequisites](https://v2.tauri.app/start/prerequisites/#linux), including WebKitGTK 4.1 development libraries and the Ayatana AppIndicator build dependency for tray support. Build the [AppImage](https://v2.tauri.app/distribute/appimage/#limitations) on the oldest supported base with WebKitGTK 4.1 to avoid raising the glibc requirement unintentionally. Test the packaged WebKitGTK runtime and document any host requirements on clean target distributions.
- **Microphone and files:** Include the [ALSA build dependency for `cpal`](https://github.com/RustAudio/cpal#linux-build-dependencies). Test native capture under supported PulseAudio and PipeWire sessions as a normal desktop user; do not require root or a browser microphone grant. On access failure, point to the session's input device, mute, or audio service settings. Resolve Documents through XDG user directories and respect user filesystem permissions.
- **Desktop integration:** Keep the **Open masami** launcher and window fallback (section 5.3). Test GNOME with and without AppIndicator and KDE Plasma under Wayland. Treat unavailable or blocked native notifications as non-fatal; Settings remains the authoritative status surface.

### 16.5 Filesystem compatibility and updates

**Supported filesystems:** Start with tested local filesystems (initial candidates: APFS, NTFS, and ext4). Publish the supported matrix, including relevant case-sensitivity and mount options. Test directory-relative no-replace publication and file-identity reconciliation across restart on each supported filesystem, including the filesystem that holds the recovery spool. Network shares, removable drives, and cloud-backed folders are separate compatibility cases, even when they look local. Do not claim support unless the required operations are verified; if the guarantees cannot be established at preflight or fail at write time, stop with an actionable error rather than falling back to a weaker write.

**Updates:** v1 has no in-app updater. Publish notarised and signed macOS builds, declare the Authenticode status for Windows builds, and publish checksums and provenance for Linux artifacts. Disclose any unsigned installer clearly before download. The Tauri signed updater plugin is a candidate for v2.

## 17. Testing strategy

### Unit tests

**Filename templates:** variable replacement, unknown variables, invalid characters, duplicate filenames, Unicode filenames, empty templates, timestamp consistency, and audio/transcription filename pairing. Use property-based tests (for example `proptest`) to fuzz the template engine against random inputs, including adversarial ones.

**Template editor:** Test completion on incomplete tokens, replacement in the middle of text after a supplementary Unicode character, and rejection of offsets that split a surrogate pair. Verify that stale Tauri responses cannot overwrite the current preview, reopen a dismissed suggestion list, or trigger autosave for an invalid draft.

**Settings:** defaults, configuration migration, atomic saving, and recovery from malformed configuration. Verify rapid edits to different fields cannot overwrite each other, an invalid template or failed write preserves the last committed value, and only the acknowledged latest edit receives **Saved**.

**Localisation:** all supported locales, fallback to English, missing translation keys, and runtime language switching.

**State machine:** `Idle` → `PreparingModel` → `Starting` → `Recording` → `Stopping` → `Processing` → `Idle`; `RecoveryPending` → model preparation and processing without capture; explicit error acknowledgement; repeated Start/Stop; stale worker events; and graceful shutdown timeout. Use a mock `TranscriptionEngine` for deterministic coverage.

**Data contracts:** Use synthetic fixtures based on sections 7.1, 8.4, and 15 to check Rust serialisation and TypeScript consumption. Test a rejected settings patch, late progress after a download retry, recovery without private paths in the DTO, and a saved transcript with failed WAV export.

### Security tests

**Output safety:** Exercise actual Rust file writes with invalid names, Windows reserved names with extensions, trailing dots or spaces, filename limits with collisions, case and Unicode-equivalence collisions, concurrent creation, symlink/reparse-point replacement, and an unavailable destination. Run against each supported filesystem. Assert no output outside the trusted directory, no overwrite, no partial final transcript, and an actionable error on unsupported filesystems.

**Model integrity:** corrupted model files, truncated downloads, hash mismatches, and substituted files. Assert that the application refuses to load the model and reports an actionable error. Assert that a downloaded file is never renamed into place before its hash verifies.

**Permission and filesystem failures:** unavailable microphone, permission denied at OS level, unwritable target directory, and read-only configuration directory. Assert a clean error path with the icon returning to blue.

**Webview boundary:** In a release build, verify that remote navigation and unlisted commands are blocked, that the webview has no direct device or filesystem access, and that invalid model IDs and arbitrary URLs or output paths are refused by Rust.

### Integration tests

**First run and autosave:** A clean profile opens Speech settings and shows onboarding. Offline or cancelled downloads never start the mic. A verified pack enables its languages, and an explicit saved language choice completes onboarding. Verify the two languages remain independent, availability groups sort correctly, **Saved** follows persistence, and interrupted or failed settings writes recover correctly.

**Model library:** Verify catalog accuracy, per-pack progress and cancellation, concurrent download isolation, and update and deletion guards. Verify alphabetical ordering within match groups, dimmed non-matches by default, and their removal when **Show only matching items** is on. Deleting the last compatible pack preserves the saved recognition language but blocks Start until fixed. Model files survive upgrades.

**Recording and publishing:** Use known English and Finnish fixtures with the real pinned engine. Cover offline inference, TXT and Markdown, both WAV export settings, no speech, device loss, queue overflow, low disk space, filename collisions, optional WAV publication failure, and unavailable destinations. Test an actual default microphone on each release platform.

**Native path round-trip:** Select a folder with a Unicode name and verify that the native path is preserved exactly across settings save, restart, and recovery. On platforms that allow non-Unicode paths, exercise the Rust validation with a native path that cannot round-trip; it must be rejected before recording, without replacing the prior setting. Verify that a redirected or unavailable default folder is never silently replaced.

**Recovery:** Force termination after the journal is committed, during inference, after transcript publication but before the journal is updated, and before cleanup. On next launch, verify the recovery choice, no automatic inference or mic capture, one complete transcript without duplicates, and correct private WAV cleanup with export both off and on. Also verify Later, Discard, unavailable model or destination, replacement of the original directory at the same path, and an incomplete recording without a valid journal.

### Platform testing

Test installed builds on macOS Apple Silicon, Windows 11, Ubuntu GNOME with and without AppIndicator, and KDE Plasma under Wayland. On each release OS, test recovery both after a forced process exit and after an OS reboot with a committed recovery entry. Verify that the first manual launch offers recovery without relying on autostart, and that explicitly restarting transcription publishes safely. Complete setup, recording, saving, and recovery using only the keyboard and without relying on colour or notifications. Verify screen-reader behaviour with VoiceOver, NVDA, and Orca, including tabs, disabled languages, combobox focus, save feedback, and recovery dialog focus. Test at 200% scaling and with OS high-contrast/forced-colours modes.

### CI gates

**Pull requests:** Keep one always-reporting, secretless Linux validation job. For code changes, check out once and set up Node and Rust once. Run `tsc --noEmit`, `oxlint`, `oxfmt --check`, `cargo fmt --check`, Clippy with warnings denied, `cargo deny check`, and `npm audit` there. Run Vitest once with V8 coverage and run the Rust suite once via `cargo llvm-cov nextest`; do not run a separate uninstrumented copy of the same suite to produce another check. Verified documentation-only changes skip app setup and tests within that job. Cancel superseded PR runs.

**Platform-specific work:** On PRs that can affect native builds or behaviour (including Rust, Tauri/IPC configuration, relevant dependency or CI changes, or packaging), add only focused macOS and Windows compile and native smoke checks. Do not repeat frontend checks, audits, or coverage collection in those jobs. Run the full supported-platform packaging and installed smoke matrix for releases.

**Cache and reuse:** Use lockfiles and pinned toolchains. Cache npm's download directory and Cargo registry/git dependencies with keys scoped by the lockfiles, OS, architecture, and relevant toolchain version. Reuse outputs in the same job as steps; transfer artifacts for downstream jobs rather than rebuilding. Upload the existing coverage reports to SonarCloud only from a trusted run for the same commit, without rerunning tests to upload them. If a release has identical web build inputs across targets, build the web bundle once and pass it to the native packaging jobs. Do not reuse coverage-instrumented binaries or outputs from untrusted PRs for release builds.

Prefer compatible **Chainguard-curated GitHub Actions** where available, starting with [Chainguard's hardened checkout](https://github.com/chainguard-actions/actions-checkout). Use the reviewed curated repository's full commit SHA (not its upstream SHA); choose an explicitly reviewed upstream alternative only where no compatible curated action exists. Pin every external action to a full SHA, grant jobs minimum token permissions, and disable checkout credential persistence unless a step needs it.

Signing and publishing run only in protected release workflows and never execute untrusted PR code. Package once per release target, sign where required, and publish the same artifacts that passed installation and offline recording/transcription smoke tests. Record accessibility, forced-exit, and reboot recovery results on all supported OSes. During feasibility, document the baseline machine per OS, fixture lengths and expected recognition results, the shipped maximum recording duration, and numerical peak-memory and stop-to-save latency budgets. Release only when measured results meet those budgets at the shipped duration cap.

```mermaid
flowchart TD
    accTitle: CI and release gates
    accDescr: One Linux job runs shared checks. Native checks run where needed, and downstream steps reuse coverage reports and release artifacts.
    pr["Pull request, including forks"] --> checks["One secretless Linux job; skip app checks for docs-only edits"]
    pr --> native{"Native build or behaviour affected?"}
    native -->|Yes| smoke["Focused macOS and Windows checks"]
    checks -->|Trusted run for the same commit| coverage["Upload existing reports without rerunning tests"]
    release["Protected release workflow"] --> package["Build and package once per target; sign where required"]
    package --> gates{"Installed smoke, recovery, accessibility, and performance gates pass?"}
    gates -->|No| block["Block release"]
    gates -->|Yes| publish["Publish the same tested artifacts"]
```

## 18. Implementation phases

```mermaid
flowchart TD
    accTitle: Implementation phases
    accDescr: Prove the engine and storage primitives first, then build recording and recovery before completing settings, platform behaviour, and release.
    foundation["1. Feasibility and foundation"] --> recording["2. End-to-end recording and recovery"]
    recording --> setup["3. First-run setup, settings, and model library"]
    setup --> output["4. Complete output and platform behaviour"]
    output --> release["5. Packaging and release"]
```

### Phase 1: Feasibility and foundation

Pin the TinyASR revision and separately verify the runtime and model licences; prove English and Finnish inference with legally distributable WAV fixtures on all supported platforms. Set the duration and performance budgets from section 17. Prototype the Tauri tray and fallback window with shared state, single-instance behaviour, minimal capabilities, and the CI matrix. Verify native path round-tripping, directory-relative no-replace publication, and file identity across restart before finalising the supported-filesystem matrix.

### Phase 2: End-to-end recording and recovery

With a verified local test pack and default TXT output, implement Start/Stop, bounded microphone capture, durable WAV finalisation, inference, safe publication, and cleanup. Build the recovery dialog and test forced termination at durable checkpoints. Accept when the offline slice works from both tray and window, existing files are undisturbed, no partial transcript is visible, and Restart uses the persisted WAV without opening the mic.

### Phase 3: First-run setup, settings, and model library

Implement the three tabs, onboarding callout, native language selector, catalog download and integrity workflow, and field-level autosave. Add model search, filtering, lifecycle actions, model retention across upgrades, locale and theme changes, and translations. Accept when a new user can download any supported pack, choose a language, see confirmed autosave, and record offline; changing App language must not change recognition.

### Phase 4: Complete output and platform behaviour

Add Markdown, optional WAV publication, the filename editor and preview, real-device edge cases, and actionable errors. Verify destination consent, recovery during interrupted publication, behaviour with a lost device or full disk, and the platform accessibility matrix.

### Phase 5: Packaging and release

Ship signed or explicitly labelled packages according to section 16. Include all licence notices and offline About content. Exercise clean install, first-run onboarding, upgrades, forced-exit recovery, and fully offline transcription from installed builds. Confirm Linux launcher access without a tray, and publish development and installation documentation.

## 19. Important implementation decisions

| Decision | Choice |
|---|---|
| Application name | masami |
| Desktop framework | Tauri v2 |
| Frontend | Vanilla TypeScript |
| Frontend framework | None |
| Node.js | v26 (Active LTS) |
| Rust | Stable |
| Rust dependencies | Cargo |
| Speech recognition | Native TinyASR behind a `TranscriptionEngine` abstraction |
| Audio capture | cpal |
| Audio retention format | WAV |
| Default text format | TXT |
| Alternative text format | Markdown |
| Default filename | `{date}_{time}_{language}` |
| Filename template engine | One Rust parser; autocomplete and preview via Tauri |
| Default output directory | Documents/masami-transcriptions |
| Save audio recordings | Off by default; when on, keep a copy of the intermediate WAV beside its transcript |
| Notify on completion | Disabled |
| Default theme | OS |
| Visual theme | Monochrome, WCAG AA contrast |
| Default interface language | Supported OS locale, otherwise en-US |
| Default recognition language | Explicit user choice from verified, installed packs |
| Supported locales | en-US, fi-FI, fr-FR, pt-BR |
| Recording icon | Red |
| Processing, stopping, and model preparation icon | Yellow |
| Starting icon | Violet |
| All other states | Blue |
| Launch behaviour | Settings with onboarding on first run; tray-first after setup with a keyboard-accessible recording surface |
| Settings window | Configuration, Speech/Models, About |
| Model library UI | Alphabetical within groups; matching packs first, with optional hide-non-matches checkbox defaulting to off |
| Model downloads | Explicit, bounded concurrent downloads with per-pack progress, cancel, and retry |
| Model retention | Application upgrades never delete downloaded models |
| Network access | Model downloads only; verified installed packs work offline |
| Telemetry | None; local logs only, with content redaction |
| Transcription processing | Local |
| Model integrity | Pinned URLs and sizes; verify the exact bytes loaded against pinned SHA-256 |
| Output writes | Directory-handle-relative staging and no-replace publication |
| Configuration writes | Per-field autosave with confirmed feedback, atomic replacement, and backup fallback |
| Interrupted transcription | Private finalised WAV and durable journal; explicit restart, discard, or later |
| Frontend lint and formatting | oxlint, oxfmt |
| Rust test runner | cargo-nextest with cargo-llvm-cov coverage |
| CI supply chain | Prefer Chainguard-curated actions, pinned to full commit SHAs |
| CI minutes | One shared Linux validation job; native-only checks where needed; cache dependencies and reuse outputs |
| Coverage reporting | SonarCloud from trusted CI jobs |
| Maximum recording duration | Set from measured budgets, no more than four hours |
| Multiple instances | Prevented; second launch focuses the first |
| Auto-update | Out of scope for v1; release signing policy in section 16 |
| Error acknowledgement | Explicit user action; errors are never silently cleared |

## 20. Recommended development order

Follow the milestones in section 18. Prove the pinned engine and storage primitives first, then prioritise a complete recording, safe save, and interrupted-job recovery over polishing the model library. None of the feasibility shortcuts, such as a preinstalled test pack, substitute for first-run onboarding and explicit language choice in a release.

## 21. Roadmap

### 21.1 Planned for v2: Reuse local Hugging Face models

- In **Speech/Models**, add a **Use shared Hugging Face caches** switch, off by default. When enabled, users can add or remove multiple local Hub cache roots (for example `~/.cache/huggingface/hub`) through the native folder picker. Keep the list when the switch is off, but do not scan or use those folders until it is enabled again. Show unavailable folders and identify which source supplies each available pack.
- Use a Rust library for the [Hugging Face Hub cache layout](https://huggingface.co/docs/hub/local-cache). Evaluate [`hf-hub`'s local cache API](https://docs.rs/hf-hub/0.4.3/hf_hub/struct.Cache.html) first; verify that the chosen library can find an exact `snapshots/<revision>` entry offline even without a matching `refs` file. Test snapshot symlinks to hashed `blobs/` and ordinary snapshot files on systems where symlinks are unavailable. Use the local cache reader only, without Hub authentication or network calls.
- Keep the catalogue authoritative: resolve only supported TinyASR artifacts for the pinned repository, revision, and filename. Do not trust mutable refs or hash-shaped blob names as proof of integrity. Follow snapshot links only within the selected cache repository, reject broken or escaping links, and verify the exact bytes loaded against masami's pinned size and SHA-256.
- Prefer an already verified masami-managed pack, then try the enabled shared roots. Treat shared caches as read-only: removing a root, deleting a masami download, or uninstalling masami must not modify shared files. If another app removes the cache entry or verification fails, show why it cannot be used and offer an explicit download to masami's own cache; do not download automatically.

**Acceptance:** With networking disabled and no masami-managed copy, a supported pack in a configured Hub cache makes its recognition languages available and successfully transcribes a fixture without creating a second persistent model copy. Also test multiple roots, a missing ref, a broken or escaping link, a wrong hash, external removal, and disabling the option without changing shared files.

### 21.2 Candidates for v2

- Live partial transcription during recording.
- Automatic spoken-language identification.
- Signed in-app updates (see section 16).