# Implementation Plan: masami

## 1. Project overview

masami is a lightweight, cross-platform, local-first desktop application that records microphone audio, transcribes speech locally using [TinyASR](https://huggingface.co/TelegramMessenger/TinyASR), and saves the transcription to a configurable folder. It operates primarily through a system tray icon and has no main application window.

**Design principles:** lightweight (minimal dependencies, vanilla TypeScript, native Rust processing); local-first (audio and transcription remain on the device); minimal interface (tray menu and settings dialog only); cross-platform (consistent behaviour across macOS, Windows, and Linux); accessible (keyboard-accessible settings, properly labelled controls, and WCAG AA contrast); internationalised (English source strings with Finnish, French, and Brazilian Portuguese support); privacy-focused (intermediate audio is deleted unless explicitly retained, with crash-safe cleanup, no telemetry, and log redaction).

### 1.1 Out of scope for version 1

The following are explicitly out of scope for the initial release, so that scope creep does not delay the core flow:

- Microphone selection UI (the OS default device is used).
- Pause and resume within a recording.
- Live streaming partial transcriptions during recording (TinyASR supports streaming; the `TranscriptionEngine` abstraction keeps this open for v2).
- Automatic spoken-language identification (TinyASR's `tinylid` makes this feasible later).
- Transcript editing, speaker diarisation, and export formats beyond TXT and Markdown.
- In-app auto-update (a signed updater is a candidate for v2; see section 16).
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

## 3. Application architecture

### 3.1 High-level architecture

The application consists of four components.

**Tauri frontend** — responsible for the settings dialog, configuration validation, filename template autocomplete, localisation, colour theme, and displaying application information. The frontend has no filesystem or microphone access; all such operations are mediated by Rust commands. All dynamic content is rendered with `textContent` or framework-equivalent escaping; `innerHTML` must not be used with data derived from settings, filenames, or model metadata.

**Rust application controller** — responsible for the system tray, application lifecycle, recording state machine, configuration persistence, file management, and communication between components. A single-instance plugin guarantees that only one masami process runs at a time; a second launch focuses the existing instance instead.

**Audio subsystem** — responsible for microphone access and permission probing, audio capture, sample conversion, resampling, temporary audio storage, and cleanup.

**Transcription subsystem** — responsible for TinyASR model download, integrity verification, and caching; speech recognition; transcription processing; and writing output files. Output files are written atomically: content goes to a unique temporary file in the destination directory, is `fsync`ed, and is renamed over the final name, so a crash never leaves a partially written transcript. The TinyASR integration sits behind a `TranscriptionEngine` trait so that an alternative backend can be substituted without changing the tray, audio capture, settings, or file-writing components.

### 3.2 Processing flow

1. User selects **Start Listening** from the tray menu.
2. The application checks microphone availability and OS-level permission, then enters `Starting`.
3. The audio stream is initialised; on success, state becomes `Recording`.
4. Tray icon changes to red. Audio samples are collected through a bounded channel to a worker thread.
5. User selects **Stop Listening**.
6. Recording stops and buffers flush; state becomes `Stopping`.
7. If the recognition model is not yet downloaded, state becomes `PreparingModel` and the model is downloaded with progress notifications. Otherwise, or once the download finishes and verifies, TinyASR finalises the transcription and state becomes `Processing`.
8. The application resolves the filename template, validates the destination path, and writes the transcription file atomically.
9. Optional audio file is retained if the setting is enabled.
10. Temporary audio is removed and the cleanup manifest is updated.
11. Tray icon returns to blue and state becomes `Idle`.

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
    Error,
}
```

### 4.1 State definitions

| State | Meaning | Icon colour | Tray menu behaviour |
|---|---|---|---|
| Idle | Ready for recording | Blue | Start Listening enabled |
| Starting | Audio stream initialising | Violet | “Starting…” disabled |
| Recording | Microphone recording active | Red | Stop Listening enabled |
| Stopping | Buffers flushing | Yellow | “Stopping…” disabled |
| PreparingModel | Model downloading or loading | Yellow | “Preparing model…” disabled |
| Processing | Transcription in progress | Yellow | “Processing…” disabled |
| Error | Error occurred; not recording | Grey | Start Listening enabled; selecting it acknowledges the error |

### 4.2 Implementation rule

The tray icon colour must be derived exclusively from the application state. Do not change the icon independently from individual components.

```rust
fn icon_color(state: AppState) -> IconColor {
    match state {
        AppState::Recording => IconColor::Red,
        AppState::Stopping | AppState::PreparingModel | AppState::Processing => IconColor::Yellow,
        AppState::Starting => IconColor::Violet,
        AppState::Idle | AppState::Error => IconColor::Blue,
    }
}
```

Error handling must stop recording if necessary, release microphone resources, return to a non-recording state, set the icon to blue, record diagnostic information, and display a native notification when appropriate. An error must never leave the application displaying the red recording icon when recording has stopped.

The `Error` state is exited only by an explicit user action: selecting Start Listening, or opening and closing Settings, acknowledges the error and returns the machine to `Idle`. This prevents an error from being silently cleared while the user is not looking.

## 5. System tray

The application starts directly into the system tray without opening a window. Use Tauri’s `TrayIconBuilder` rather than the v1 `SystemTray` API.

### 5.1 Tray menu

**Idle:** Start Listening / Settings / Quit masami
**Recording:** Stop Listening / Settings / Quit masami
**Processing:** Processing… (disabled) / Settings / Quit masami
**PreparingModel:** Downloading model… (disabled) / Settings / Quit masami
**Starting or Stopping:** transitional entry (disabled) / Settings / Quit masami
**Error:** Start Listening / Settings / Quit masami

### 5.2 Behaviour

Start Listening initiates recording. Stop Listening stops recording and initiates transcription finalisation. Settings opens or focuses the settings window. Quit terminates the application gracefully. Quit during recording stops recording, completes transcription, saves the resulting files, and exits; a bounded shutdown timeout prevents the application from hanging indefinitely. If processing fails during shutdown, report the failure before exiting.

On macOS and Windows, clicking the tray icon (left-click) opens the settings window, giving users a discoverable alternative to the context menu. On Linux, only the context menu is relied upon.

Tray icons are coloured state indicators and do not adapt to light or dark menu bars like macOS template images; this is a deliberate, documented trade-off so that the state colour remains readable. Icons are provided at 1x and 2x resolutions for DPI correctness on Windows and Linux.

### 5.3 Platform considerations

On Linux, set a menu on the tray icon even when no items are active, because some environments hide the icon without one. Do not rely on left-click behaviour on Linux; it is unsupported in some Tauri versions. Define fallback behaviour for Linux environments without a StatusNotifier-compatible tray: a minimal floating window with Start/Stop controls, or a documented requirement with a clear error on launch. Test on GNOME with and without the AppIndicator extension and on KDE Plasma under Wayland.

## 6. Settings dialog

The settings window contains exactly three tabs: **Configuration**, **Models**, and **About**. Suggested size: 560 px width, 600 px height, resizable, minimum width 440 px. The window opens only when requested. The About tab is specified in section 12.

### 6.1 Configuration tab

| Setting | Control | Default |
|---|---|---|
| Transcription format | Dropdown | Plain text (.txt) |
| Filename template | Text input with autocomplete | `{date}_{time}_{language}` |
| Target folder | Folder picker | `$HOME/Documents/masami-transcriptions/` |
| Save audio recordings | Checkbox | Off |
| Notify on completion | Checkbox | Off |
| Application language | Dropdown | OS locale, if supported |
| Colour theme | Dropdown | OS |

**Transcription format:** Plain text (.txt) and Markdown (.md). The TXT file contains the plain transcript. The Markdown file adds a small metadata header (date, duration, recognition language) above the transcript. The file extension is determined by the selected format and must not be included in the filename template.

**Target folder:** Resolve the user’s actual Documents directory using platform APIs; do not assume `$HOME/Documents` exists. Create the target directory automatically when first needed. If creation fails, display an actionable error.

### 6.2 Models tab

The Models tab is the user-facing management view for TinyASR language packs. It lists every pack the application supports, one row per pack, showing:

- Pack name and the languages it covers, with their language codes (for example `en-ru-uk`: English `en`, Russian `ru`, Ukrainian `uk`).
- Version: the pinned revision identifier the pack was verified against.
- Download size, and on-disk size once downloaded.
- State: Not downloaded, Downloading (with per-pack progress), Downloaded, In use, or Update available.

**Search:** A search box filters by language name or code (for example “fin”, “fi”, or “Finnish”). Matching packs are listed first; the remaining packs stay visible below them, dimmed rather than hidden, so the full inventory and on-disk footprint remain visible while searching. Search matches on language names and codes across all packs.

**Actions:** Each row offers Download, Update (when a newer pinned version exists), and Delete. Delete is disabled while the pack is in use, that is, while a transcription is running with it, and the row states this instead of silently ignoring the action. Deleting a pack removes only its cached files; the next transcription that needs it re-downloads it, or fails with an actionable offline error.

**Download lifecycle:** Multiple packs can download at the same time, each with its own progress, retry, and error state, reported through per-pack progress events. Each download checks available disk space before starting and is individually retriable. Downloads use the same pinned URLs and SHA-256 verification as the automatic first-use download.

**Retention:** Installing a newer version of masami never deletes previously downloaded models; the model cache is version-independent and survives upgrades.

## 7. Filename template system

Use a named-variable template syntax based on Python `str.format` style, with a deliberately small engine. Do not introduce a general-purpose template language.

### 7.1 Supported variables

| Variable | Description | Example |
|---|---|---|
| `{date}` | Recording start date | 2026-12-31 |
| `{time}` | Recording start time | 143025 |
| `{datetime}` | Date and time | 2026-12-31_143025 |
| `{language}` | Recognition language | fi-FI |
| `{timestamp}` | Unix timestamp in seconds | 1798720225 |
| `{uuid}` | Unique recording identifier | a1b2c3d4 |

All filename variables must be resolved from the same recording metadata object. The timestamp is generated when recording starts. `{time}` and `{datetime}` use the user’s local timezone, recorded alongside the metadata so that transcript metadata stays consistent across DST changes.

### 7.2 Default template and collision handling

Default template: `{date}_{time}_{language}`. If the filename already exists, append a numeric suffix: `_2`, `_3`, and so on. Collision detection and file creation use exclusive creation (`create_new`), so two recordings can never overwrite each other through a check-then-write race. Audio and transcription files must share the same resolved base filename.

### 7.3 Sanitisation and path safety

Validation must reject unknown variables, unmatched braces, empty templates, path separators, invalid filesystem characters, and reserved filenames. In addition, the Rust backend must:

- Reject any template containing `/`, `\`, `..`, null bytes, or control characters before resolution.
- Recompute the final filename from recording metadata in Rust; never accept a filename from the frontend as a write path. The backend applies the same template validation independently of the frontend.
- Canonicalise the resolved destination path and verify it is a direct child of the configured target directory before writing.
- Re-verify containment immediately before opening the file for writing, so a symlink swap between validation and write cannot escape the target directory.
- Handle case-insensitive filesystem collisions and Unicode normalisation forms that can collide on macOS and Windows.

### 7.4 Autocomplete

Autocomplete activates when the user types `{`. Filter suggestions as the user types; support arrow-key navigation, Enter and Tab to select, Escape to close, mouse selection, and insertion at the cursor position without destroying existing text. Implement in vanilla TypeScript; no external autocomplete library is required.

### 7.5 Documentation and preview

Display available variables directly below the input, translated into the selected application language. Display a live filename preview. Validation must run on every keystroke and disable the Save action while the template is invalid.

## 8. Audio recording

### 8.1 Capture and permission handling

Use `cpal` for capture. Enumerate available microphones, select the OS default input device, and capture audio samples. The initial version does not require microphone selection in settings.

Implement a cross-platform permission probe that distinguishes between “no device enumerated”, “permission denied at OS level”, and “device present but capture fails”. On macOS, the hardened runtime requires the `com.apple.security.device.audio-input` entitlement. On Windows, the OS privacy toggle can hide devices from enumeration. On Linux, sandboxed environments can block device access independently of the application. Return actionable error messages that tell the user where to grant permission, and re-check permission when the user retries Start Listening.

Handle device loss during recording (unplug, Bluetooth disconnect, OS privacy toggle): the recording stops, everything captured so far is transcribed if it forms usable audio, and the user receives an actionable notification. A recording must not be silently discarded.

### 8.2 Internal audio format

Use PCM, mono, 16-bit signed integer, 16,000 Hz. Capture at the device’s supported rate and resample to the inference rate. Avoid expensive processing inside the real-time audio callback; transfer samples through a bounded channel to a worker thread.

Define the backpressure policy explicitly: the channel is bounded, samples are never silently dropped, and if the writer falls persistently behind, the recording fails with an error state rather than producing an incomplete transcription that looks valid. Dropped-sample counters are logged for diagnosis.

### 8.3 Optional audio retention and temporary storage

When “Save audio recordings” is enabled, save `<resolved-filename>.wav`. When disabled, audio remains in memory or temporary storage only as needed.

For long recordings, use temporary disk-backed storage rather than allowing unbounded memory growth. Write temporary audio to a per-recording directory inside the application’s temporary data path, record a cleanup manifest, and run a cleanup pass on startup that removes any recording directory older than a configurable threshold. Use file permissions that restrict access to the current user (0600 files, 0700 directories on Unix; user-profile ACLs on Windows). If the application exits abnormally during recording, the next launch must detect and remove orphaned temporary files before accepting new recordings.

Recordings are capped at a maximum duration of 4 hours by default (a build-time constant, not a user setting). At 16 kHz, 16-bit mono, this stays comfortably below the 4 GiB WAV (RIFF) size limit; the cap also protects disk space and bounds transcription memory.

## 9. TinyASR integration

### 9.1 Runtime and licensing

Use the native Rust implementation from [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr). Prefer direct integration as a Rust crate dependency; the library also ships a C API (`libtinyasr.a` with headers under `include/`) as a fallback if the crate route proves unsuitable. Do not reimplement TinyASR using Candle.

TinyASR is a multithreaded Rust library of quantised INT4 Zipformer models: 38 language packs covering 75 languages and script variants, each roughly 30–38 MiB downloaded and on the order of 50–120 MiB of RAM once loaded. It includes punctuation and capitalisation, word timestamps, Silero VAD–based silence filtering, and a second decoding pass over the finished recording for higher accuracy, which matches masami’s transcribe-after-stop flow. Pin the exact revision used and record it in the About tab.

**Licensing:** TinyASR was originally released under GPL-3.0-or-later and relicensed to Apache-2.0 on 29 December 2026, covering both the runtime code and the model files; the separate app-store licence exception was removed in the same change. Third-party components retain their own licences: Silero VAD is MIT, and the models were trained primarily on YODAS v3 (CC BY 3.0), which requires attribution. Because the relicence is recent, verify the licence of the pinned revision at integration time and record the result. Apache-2.0 removes the GPL source-availability obligations, but attribution and licence notices for TinyASR, Silero VAD, and the training-data sources must still ship in the About tab and in every distribution package.

Keep the `TranscriptionEngine` abstraction so an alternative backend can be substituted if a future licence change or platform requirement makes that necessary.

### 9.2 Model management and integrity verification

Store models in the platform-specific application data directory, for example `~/Library/Application Support/masami/models/` on macOS. Download models on first use, cache them locally, and reuse existing models.

**Language pack selection:** The recognition language is chosen automatically from the supported OS locale where possible, otherwise English. Map the locale to the TinyASR pack that contains that language; packs cover language groups (for example `en-ru-uk`, `fr-de`, `en-es-it-pt`), so the mapping is locale-to-pack, not locale-to-file. If the locale’s language has no pack, fall back to English and log the decision. Application interface language and recognition language must remain separate concepts.

**Model library:** Downloaded packs are a user-managed library, surfaced in the Models tab (section 6.2). The listing is pack-based and shows which languages each pack contains, its pinned version, its download and on-disk sizes, and its state. Downloads are pack-scoped and run concurrently, each with an independent lifecycle. Deleting a pack is refused while that pack is in use. Installing a newer application version never deletes downloaded models; the cache survives upgrades.

**Integrity verification:** Pin SHA-256 hashes for every model artifact in the application source as build-time constants, together with the pinned HTTPS download URLs. Verify the hash after download and before loading, and re-verify cached models before every load, so corruption on disk is caught at startup. Reject any artifact whose hash does not match. Downloads use TLS with standard certificate validation; interrupted downloads write to a temporary file and rename only after verification. Downloads report progress through the `model-download-progress` event, retry with bounded exponential backoff, and check available disk space before starting. Never accept a model path from the frontend or from a mutable remote manifest.

The application must not begin recording until the required model is available; on first use this surfaces as the `PreparingModel` state during the stop-to-transcribe flow, or as a pre-flight check with a notification if the user prefers (the first Start attempt triggers the download while recording continues, since capture and download are independent).

### 9.3 Background processing

Inference must run outside the UI thread. Use a dedicated worker managed by the Rust backend that loads the model, accepts audio input, performs recognition, returns transcription results, reports errors, and releases resources when appropriate. Keep loaded models cached while the application is running. Transcription of a completed recording uses TinyASR’s full-context second pass for best accuracy; streaming mode is not used in v1.

## 10. Localisation

The application uses `en-US` as its source language. Supported locales: `en-US`, `fi-FI`, `fr-FR`, `pt-BR`.

On first launch, read the operating system’s preferred locales, find the first supported locale, and use it; otherwise use `en-US`. The user can override the language in Configuration. The chosen language must persist across restarts. Changing language must update the settings interface immediately, and the tray menu must be rebuilt with translated labels.

Use a small custom localisation module with typed keys in `src/locales/`. Do not introduce a large internationalisation framework. For dates and other locale-sensitive display values, use the browser’s `Intl` APIs. Filename variables must remain stable and independent of interface language.

CI must fail when any locale is missing a key that exists in `en-US`, so translations cannot silently regress; a pseudo-localisation build is used in manual testing to expose hardcoded strings.

## 11. Colour themes

Support three theme modes: Light, Dark, and OS. Default: OS. The interface must be monochrome; use only shades of grey for backgrounds, text, borders, buttons, inputs, tabs, and focus indicators. All text and control combinations must meet WCAG AA contrast in both themes, and focus indicators must be clearly visible. The tray icon is the only element that changes colour according to application state.

Use CSS variables for light and dark palettes and `prefers-color-scheme` media queries for OS mode. Theme changes must take effect immediately.

## 12. About tab

The About tab contains: application name `masami`; application version read from application metadata rather than duplicated in frontend code; short description (“Lightweight, private, on-device speech transcription”); TinyASR attribution, pinned revision, and licence information; Silero VAD and training-data attribution; third-party notices; and a link to the project repository once available.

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
  "theme": "os"
}
```

`targetFolder: null` means the default Documents directory. `appLanguage: "auto"` means automatic OS locale detection.

**Implementation requirements:** Create configuration on first launch; validate loaded configuration and recover gracefully from missing or malformed settings; validate on load that `targetFolder`, when set, still exists and is writable, and fall back to the default with a notification when it does not; save changes atomically by writing to a unique temporary file in the same directory, `fsync`ing the temporary file, atomically renaming it over the target, and `fsync`ing the directory where supported; restrict the configuration file to the current user on Unix (0600); preserve settings across upgrades; support future configuration migrations. On load, if the main file is missing or malformed, fall back to a last known-good backup rather than silently resetting to defaults. Use `serde` and `serde_json` in Rust.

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
│   │   ├── configuration.ts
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
│   │   ├── settings-window.json
│   │   └── tray.json
│   ├── icons/
│   │   ├── tray-blue.png
│   │   ├── tray-red.png
│   │   ├── tray-yellow.png
│   │   └── tray-violet.png
│   └── src/
│       ├── main.rs
│       ├── lib.rs
│       ├── app_state.rs
│       ├── tray.rs
│       ├── commands.rs
│       ├── settings.rs
│       ├── localisation.rs
│       ├── filenames.rs
│       ├── storage.rs
│       ├── audio/
│       │   ├── mod.rs
│       │   ├── capture.rs
│       │   ├── permission.rs
│       │   ├── resample.rs
│       │   └── wav.rs
│       └── transcription/
│           ├── mod.rs
│           ├── engine.rs
│           ├── models.rs
│           └── tinyasr.rs
│
├── tests/
│   ├── filename-template.test.ts
│   ├── localisation-completeness.test.ts
│   └── security/
│       ├── path-traversal.test.ts
│       └── model-integrity.test.ts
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
- `get_app_info`
- `get_app_state`
- `get_model_status`
- `list_models`
- `download_model`
- `delete_model`
- `select_target_folder`

`list_models` returns the full pack inventory with languages, pinned versions, sizes, and states; the frontend never invents model metadata.

Recording is primarily controlled through the tray menu. Do not expose unnecessary filesystem or microphone operations directly to the frontend. The frontend supplies only validated configuration values; the Rust backend recomputes all file paths and performs all writes.

### Capabilities

Define separate capability files for the settings window and the tray. The settings window should receive only `dialog:allow-open` for folder selection and the core commands listed above. It must not receive filesystem write permissions, shell permissions, or HTTP permissions. Use path scopes where the capability system supports them. Tauri’s capability system only reduces impact when permissions are scoped per window and per path.

The webview configuration enforces a strict Content Security Policy in `tauri.conf.json`, keeps `withGlobalTauri` disabled, and disables devtools in release builds. Remote domains are not allowed to access the Tauri API.

### Events

Emit structured, serialisable payloads:

- `app-state-changed` — `{ "state": "processing" }`
- `settings-changed`
- `transcription-completed`
- `transcription-failed`
- `model-download-progress` — `{ "pack": "en-ru-uk", "received": 1048576, "total": 33554432 }`
- `models-changed` — emitted whenever a pack is added, updated, or removed

The Rust backend is the authoritative source of application state.

### Logging and privacy

Logs are written locally with `tracing` and rotated by size and age. Logs must never contain transcription content, audio data, or full output file paths with user names beyond what the platform directory already exposes; log messages reference recordings by their `{uuid}` identifier. There is no remote logging or telemetry of any kind.

## 16. Platform-specific requirements

**macOS:** Run as a menu-bar application; hide the Dock icon; request microphone permission with the required usage description (`NSMicrophoneUsageDescription`); include the `com.apple.security.device.audio-input` entitlement in the hardened runtime; sign with a Developer ID certificate and notarise the build; support Apple Silicon; package as a `.dmg`.

**Windows:** Run in the notification area; avoid displaying an unnecessary taskbar window; handle microphone privacy settings and device enumeration when the OS privacy toggle is off; sign installers with Authenticode where a certificate is available and document the SmartScreen warning path for unsigned builds; package using the standard Tauri Windows installer.

**Linux:** Support compatible system tray implementations; handle PulseAudio and PipeWire through the available audio backend; provide appropriate desktop integration; package as AppImage or another supported Linux format. Test separately under GNOME with and without the AppIndicator extension and under KDE Plasma. Define fallback behaviour when no StatusNotifier-compatible tray is available.

**Updates:** v1 has no in-app updater; releases are published as signed installers on the project repository. The Tauri signed updater plugin is the planned mechanism for v2 and should be kept in mind when designing the release pipeline, but it is not built in v1.

## 17. Testing strategy

### Unit tests

**Filename templates:** variable replacement, unknown variables, invalid characters, duplicate filenames, Unicode filenames, empty templates, timestamp consistency, and audio/transcription filename pairing. Use property-based tests (for example `proptest`) to fuzz the template engine against random inputs, including adversarial ones.

**Settings:** default values, JSON serialisation, missing fields, invalid values, configuration migration, atomic saving, and recovery from malformed configuration.

**Localisation:** all supported locales, fallback to English, missing translation keys, and runtime language switching.

**State machine:** Idle → Starting → Recording → Stopping → PreparingModel → Processing → Idle; failure → Error; Error → Idle via explicit acknowledgement; quit during recording; repeated Start/Stop requests; duplicate Start/Stop commands rejected during transitional states. Transcription is tested against a mock `TranscriptionEngine` so the state machine does not depend on the real model in CI.

### Security tests

**Path traversal:** template inputs containing `../`, absolute paths, Windows drive letters, backslash separators, null bytes, control characters, Unicode normalisation forms that collide on case-insensitive filesystems, and symlinked target directories. Assert that no write occurs outside the configured target directory, including when a symlink is swapped between validation and write.

**Model integrity:** corrupted model files, truncated downloads, hash mismatches, and substituted files. Assert that the application refuses to load the model and reports an actionable error. Assert that a downloaded file is never renamed into place before its hash verifies.

**Permission and filesystem failures:** unavailable microphone, permission denied at OS level, unwritable target directory, and read-only configuration directory. Assert a clean error path with the icon returning to blue.

### Integration tests

Recording from the default microphone; transcribing a known audio sample; writing `.txt` and `.md` files; saving optional WAV files; cleaning up temporary audio; handling missing or corrupted models; handling unwritable target folders; opening and closing settings repeatedly; changing language and theme at runtime; startup cleanup of orphaned temporary audio; channel backpressure under a slow writer; device loss during recording; and disk-space exhaustion during model download.

**Model library:** pack listing accuracy (languages, versions, sizes, states); search by language name and code with matches ranked before dimmed non-matches; download with per-pack progress; concurrent downloads with independent lifecycles and individual failure recovery; update detection against newer pins; delete blocked while the pack is in use, with the stated reason; delete while idle removing cached files and triggering re-download on next use; and model retention across a simulated application upgrade.

### Platform testing

Manual tests on macOS Apple Silicon, Windows 11, Ubuntu GNOME, and KDE Plasma. On Linux, test both with and without the AppIndicator extension and under Wayland.

### CI gates

Every pull request must pass: `tsc --noEmit`, `oxlint` and `oxfmt --check`, the frontend test suites with coverage, `cargo fmt --check`, `clippy` with warnings denied, all Rust tests run with `cargo nextest`, `cargo deny check` (advisories, licences, sources), and `npm audit`. Rust coverage is collected with `cargo llvm-cov` and frontend coverage with Vitest’s V8 provider; both are uploaded to SonarCloud on every CI run, enabling quality-gate status and pull-request decoration. Release builds additionally run the packaging and installation smoke tests on all three platforms.

## 18. Implementation phases

### Phase 1: Project foundation

Establish a functioning tray-only Tauri application with the state machine, platform behaviour, and engineering infrastructure. Deliverables: Tauri v2 initialisation with vanilla TypeScript, Cargo configuration, CI pipeline with lint (oxlint/oxfmt, clippy, rustfmt), type-check, nextest, llvm-cov, and SonarCloud coverage upload, tray menu, application state management, state-dependent tray icons, settings window creation, capability files with minimal permissions, strict CSP, single-instance enforcement, and platform-specific startup behaviour. Acceptance criteria: application launches into the tray with no main window; settings opens from the tray; quit works; tray icon changes correctly when states are simulated; a second launch focuses the first instance; CI runs on all three platforms; Linux fallback behaviour is defined and testable.

### Phase 2: Settings, localisation, and security boundaries

Complete the configuration interface and harden the frontend/backend boundary. Deliverables: three-tab settings dialog, configuration persistence with atomic replacement and backup fallback, filename template engine with autocomplete and preview, template sanitisation and path-canonicalisation checks, folder selection through a scoped capability, theme switching, localisation for all four locales with CI completeness checks, and OS locale detection. Acceptance criteria: all settings persist across restarts; autocomplete works with keyboard and mouse; invalid and path-traversing templates are rejected; all four locales work; OS locale detection works; OS theme changes are reflected automatically; the settings window has no filesystem write permissions.

### Phase 3: Audio capture and permission handling

Record microphone audio reliably with cross-platform permission handling. Deliverables: `cpal` integration, microphone capture, cross-platform permission probe, sample conversion, resampling, WAV output, bounded-channel backpressure with explicit failure semantics, temporary audio storage with a cleanup manifest, startup orphan cleanup, recording state transitions including Starting and Stopping, microphone error handling, and device-loss handling. Acceptance criteria: Start and Stop work from the tray; recording produces valid audio; the red icon appears only while recording; permission errors produce actionable messages; audio resources are released correctly; long recordings do not cause unbounded memory usage; a persistently blocked writer fails the recording instead of silently dropping audio; orphaned temporary files are removed on startup.

### Phase 4: TinyASR integration and model integrity

Produce local transcriptions with verified model loading. Deliverables: TinyASR Rust crate integration behind the `TranscriptionEngine` trait, model loading, model downloading with pinned URLs and SHA-256 verification, progress events, retry and disk-space checks, model caching, the Models tab with a searchable pack listing, concurrent per-pack download lifecycles, update detection, and delete blocked while in use, offline transcription, PreparingModel and Processing states, transcription error handling, and English and Finnish recognition tests. Acceptance criteria: recorded audio is transcribed locally; processing uses the yellow icon; completed processing returns the icon to blue; models remain cached; the Models tab lists all packs with searchable languages, versions, and sizes; packs download, update, and delete correctly with per-pack lifecycles; deletion is refused with a stated reason while a pack is in use; a masami upgrade retains downloaded models; transcription works without internet access after model installation; corrupted or substituted model files are rejected before loading; the pinned TinyASR revision and its licence are verified and recorded.

### Phase 5: Output management and cleanup

Save reliable transcription files with safe path handling and cleanup. Deliverables: filename template resolution in Rust with destination canonicalisation and pre-write containment re-check, output directory creation, atomic TXT and Markdown writing, collision handling with exclusive creation, optional WAV retention, temporary file cleanup, and error recovery. Acceptance criteria: files appear in the configured directory; filenames follow the configured template; audio and text filenames match; audio is not retained when disabled; existing files are never overwritten accidentally or concurrently; no file is written outside the configured target directory; a crash during a write never leaves a partial transcript; temporary audio is removed after both success and failure.

### Phase 6: Packaging, licensing, and release

Produce installable applications with compliant licensing and clear Linux fallback behaviour. Deliverables: application icons, macOS permissions, entitlements, code signing, and notarisation, Windows packaging and signing documentation, Linux packaging, TinyASR, Silero VAD, and training-data attribution and licence notices in the About tab and packages, third-party licence notices, installation and removal tests, clean startup verification, offline operation verification, and development/build documentation. Acceptance criteria: installable builds are available for all three platforms; the application starts without displaying an unnecessary main window; recording and transcription work after installation; settings persist across upgrades; the application does not require Python or an external inference server; all licence obligations are satisfied; Linux behaviour is documented for environments without a StatusNotifier tray.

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
| Default output directory | Documents/masami-transcriptions |
| Save audio | Disabled |
| Notify on completion | Disabled |
| Default theme | OS |
| Visual theme | Monochrome, WCAG AA contrast |
| Default interface language | Supported OS locale, otherwise en-US |
| Supported locales | en-US, fi-FI, fr-FR, pt-BR |
| Recording icon | Red |
| Processing, stopping, and model preparation icon | Yellow |
| Starting icon | Violet |
| All other states | Blue |
| Main window | None |
| Settings window | Three tabs: Configuration, Models, About |
| Model library UI | Pack-based listing with languages, versions, and sizes; searchable by language with matches first and the rest dimmed |
| Model downloads | Concurrent, per-pack lifecycle with individual progress and retry |
| Model retention | Application upgrades never delete downloaded models |
| Cloud services | None required |
| Telemetry | None; local logs only, with content redaction |
| Transcription processing | Local |
| Model integrity | Pinned URLs and SHA-256 hashes verified before every load |
| Filename resolution | Recomputed in Rust; canonicalised destination path; pre-write containment re-check |
| Configuration writes | Temp file, fsync, atomic rename, backup fallback |
| Temporary audio cleanup | Per-recording directory with cleanup manifest and startup sweep |
| Frontend lint and formatting | oxlint, oxfmt |
| Rust test runner | cargo-nextest with cargo-llvm-cov coverage |
| Coverage reporting | SonarCloud, uploaded from CI |
| Maximum recording duration | 4 hours (build-time constant) |
| Multiple instances | Prevented; second launch focuses the first |
| Auto-update | Out of scope for v1; signed installers on the project repository |
| Error acknowledgement | Explicit user action; errors are never silently cleared |

## 20. Recommended development order

The highest technical risk is TinyASR integration, not the Tauri interface. Validate the inference engine before investing heavily in the settings interface.

The first three technical milestones should be:

1. **TinyASR proof of concept:** A standalone Rust executable successfully transcribes a Finnish WAV file using the native runtime, with SHA-256 verification of the model artifact before loading. Record the pinned revision and confirm its licence during this milestone.
2. **Tauri tray proof of concept:** A tray-only application opens the settings window with scoped capabilities and switches between blue, red, yellow, and violet icons through the state machine, including Starting and Stopping transitions.
3. **End-to-end proof of concept:** Start recording from the tray, stop recording, transcribe locally, write a text file into a canonicalised destination path, and remove temporary audio.

Once these three milestones work, the remaining implementation is comparatively straightforward. Keep TinyASR behind the `TranscriptionEngine` abstraction throughout, and treat the model-integrity check and the path-canonicalisation check as non-negotiable security boundaries rather than optional hardening.