# Implementation Plan: masami

## 1. Project overview

masami is a lightweight, cross-platform, local-first desktop application that records microphone audio, transcribes speech locally using [TinyASR](https://huggingface.co/TelegramMessenger/TinyASR), and saves the transcription to a configurable folder. It operates primarily through a system tray icon and has no main application window.

**Design principles:** lightweight (minimal dependencies, vanilla TypeScript, native Rust processing); local-first (audio and transcription remain on the device); minimal interface (tray menu and settings dialog only); cross-platform (consistent behaviour across macOS, Windows, and Linux); accessible (keyboard-accessible settings and properly labelled controls); internationalised (English source strings with Finnish, French, and Brazilian Portuguese support); privacy-focused (intermediate audio is deleted unless explicitly retained, with crash-safe cleanup).

## 2. Technology stack

| Component | Technology |
|---|---|
| Desktop framework | Tauri v2 |
| Frontend | Vanilla TypeScript with Vite |
| Styling | Native CSS |
| JavaScript runtime | Node.js 26 |
| Package manager | npm |
| Backend | Rust stable |
| Rust dependency management | Cargo |
| Speech recognition | TinyASR native Rust runtime |
| Audio capture | cpal |
| Audio resampling | rubato |
| Audio storage | WAV (PCM) |
| Configuration | JSON |
| Localisation | JSON dictionaries |
| Settings persistence | Rust filesystem APIs with atomic replacement |
| File and folder dialogs | Tauri dialog plugin |
| System tray | Tauri tray API |
| Logging | Rust tracing |

Use TypeScript rather than JavaScript. The development overhead is minimal with Vite, and TypeScript provides compile-time checks for settings objects, Tauri command parameters, application states, localisation keys, and filename template variables. No frontend framework is necessary.

## 3. Application architecture

### 3.1 High-level architecture

The application consists of four components.

**Tauri frontend** — responsible for the settings dialog, configuration validation, filename template autocomplete, localisation, colour theme, and displaying application information. The frontend has no filesystem or microphone access; all such operations are mediated by Rust commands.

**Rust application controller** — responsible for the system tray, application lifecycle, recording state machine, configuration persistence, file management, and communication between components.

**Audio subsystem** — responsible for microphone access and permission probing, audio capture, sample conversion, resampling, temporary audio storage, and cleanup.

**Transcription subsystem** — responsible for TinyASR model loading and integrity verification, speech recognition, transcription processing, and writing output files. The TinyASR integration sits behind a `TranscriptionEngine` trait so that an alternative backend can be substituted without changing the tray, audio capture, settings, or file-writing components.

### 3.2 Processing flow

1. User selects **Start Listening** from the tray menu.
2. The application checks microphone availability and OS-level permission, then enters `Starting`.
3. The audio stream is initialised; on success, state becomes `Recording`.
4. Tray icon changes to red. Audio samples are collected through a bounded channel to a worker thread.
5. User selects **Stop Listening**.
6. Recording stops and buffers flush; state becomes `Stopping`.
7. Tray icon changes to yellow. TinyASR finalises the transcription.
8. The application resolves the filename template, validates the destination path, and writes the transcription file.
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
| Processing | Transcription in progress | Yellow | “Processing…” disabled |
| Error | Error occurred; not recording | Grey | Start Listening enabled after error acknowledged |

### 4.2 Implementation rule

The tray icon colour must be derived exclusively from the application state. Do not change the icon independently from individual components.

```rust
fn icon_color(state: AppState) -> IconColor {
    match state {
        AppState::Recording => IconColor::Red,
        AppState::Stopping | AppState::Processing => IconColor::Yellow,
        _ => IconColor::Blue,
    }
}
```

Error handling must stop recording if necessary, release microphone resources, return to a non-recording state, set the icon to blue, record diagnostic information, and display a native notification when appropriate. An error must never leave the application displaying the red recording icon when recording has stopped.

## 5. System tray

The application starts directly into the system tray without opening a window. Use Tauri’s `TrayIconBuilder` rather than the v1 `SystemTray` API.

### 5.1 Tray menu

**Idle:** Start Listening / Settings / Quit masami
**Recording:** Stop Listening / Settings / Quit masami
**Processing:** Processing… (disabled) / Settings / Quit masami
**Starting or Stopping:** transitional entry (disabled) / Settings / Quit masami

### 5.2 Behaviour

Start Listening initiates recording. Stop Listening stops recording and initiates transcription finalisation. Settings opens or focuses the settings window. Quit terminates the application gracefully. Quit during recording stops recording, completes transcription, saves the resulting files, and exits; a bounded shutdown timeout prevents the application from hanging indefinitely. If processing fails during shutdown, report the failure before exiting.

### 5.3 Platform considerations

On Linux, set a menu on the tray icon even when no items are active, because some environments hide the icon without one. Do not rely on left-click behaviour on Linux; it is unsupported in some Tauri versions. Define fallback behaviour for Linux environments without a StatusNotifier-compatible tray: a minimal floating window with Start/Stop controls, or a documented requirement with a clear error on launch. Test on GNOME with and without the AppIndicator extension and on KDE Plasma under Wayland.

## 6. Settings dialog

The settings window contains exactly two tabs: **Configuration** and **About**. Suggested size: 560 px width, 540 px height, resizable, minimum width 440 px. The window opens only when requested.

### 6.1 Configuration tab

| Setting | Control | Default |
|---|---|---|
| Transcription format | Dropdown | Plain text (.txt) |
| Filename template | Text input with autocomplete | `{date}_{time}_{language}` |
| Target folder | Folder picker | `$HOME/Documents/masami-transcriptions/` |
| Save audio recordings | Checkbox | Off |
| Application language | Dropdown | OS locale, if supported |
| Colour theme | Dropdown | OS |

**Transcription format:** Plain text (.txt) and Markdown (.md). The file extension is determined by the selected format and must not be included in the filename template.

**Target folder:** Resolve the user’s actual Documents directory using platform APIs; do not assume `$HOME/Documents` exists. Create the target directory automatically when first needed. If creation fails, display an actionable error.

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

All filename variables must be resolved from the same recording metadata object. The timestamp is generated when recording starts.

### 7.2 Default template and collision handling

Default template: `{date}_{time}_{language}`. If the filename already exists, append a numeric suffix: `_2`, `_3`, and so on. Audio and transcription files must share the same resolved base filename.

### 7.3 Sanitisation and path safety

Validation must reject unknown variables, unmatched braces, empty templates, path separators, invalid filesystem characters, and reserved filenames. In addition, the Rust backend must:

- Reject any template containing `/`, `\`, `..`, null bytes, or control characters before resolution.
- Recompute the final filename from recording metadata in Rust; never accept a filename from the frontend as a write path.
- Canonicalise the resolved destination path and verify it is a direct child of the configured target directory before writing.
- Handle case-insensitive filesystem collisions and Unicode normalisation forms that can collide on macOS and Windows.

### 7.4 Autocomplete

Autocomplete activates when the user types `{`. Filter suggestions as the user types; support arrow-key navigation, Enter and Tab to select, Escape to close, mouse selection, and insertion at the cursor position without destroying existing text. Implement in vanilla TypeScript; no external autocomplete library is required.

### 7.5 Documentation and preview

Display available variables directly below the input, translated into the selected application language. Display a live filename preview. Validation must run on every keystroke and disable the Save action while the template is invalid.

## 8. Audio recording

### 8.1 Capture and permission handling

Use `cpal` for capture. Enumerate available microphones, select the OS default input device, and capture audio samples. The initial version does not require microphone selection in settings.

Implement a cross-platform permission probe that distinguishes between “no device enumerated”, “permission denied at OS level”, and “device present but capture fails”. On macOS, the hardened runtime requires the `com.apple.security.device.audio-input` entitlement. On Windows, the OS privacy toggle can hide devices from enumeration. On Linux, sandboxed environments can block device access independently of the application. Return actionable error messages that tell the user where to grant permission, and re-check permission when the user retries Start Listening.

### 8.2 Internal audio format

Use PCM, mono, 16-bit signed integer, 16,000 Hz. Capture at the device’s supported rate and resample to the inference rate. Avoid expensive processing inside the real-time audio callback; transfer samples through a bounded channel to a worker thread.

### 8.3 Optional audio retention and temporary storage

When “Save audio recordings” is enabled, save `<resolved-filename>.wav`. When disabled, audio remains in memory or temporary storage only as needed.

For long recordings, use temporary disk-backed storage rather than allowing unbounded memory growth. Write temporary audio to a per-recording directory inside the application’s temporary data path, record a cleanup manifest, and run a cleanup pass on startup that removes any recording directory older than a configurable threshold. Use file permissions that restrict access to the current user. If the application exits abnormally during recording, the next launch must detect and remove orphaned temporary files before accepting new recordings.

## 9. TinyASR integration

### 9.1 Runtime and licensing

Use the native Rust implementation from `dkaraush/tinyasr`. Prefer direct Rust integration; if its public Rust API is unsuitable, use the provided C API through a small FFI wrapper. Do not reimplement TinyASR using Candle.

Confirm the exact TinyASR revision and license before integration. The TinyASR source is distributed under GPL-3.0-or-later with an additional app-store permission, and some model distributions are under Apache-2.0. If the GPL applies to the combined work, plan for source availability, license notices, and app-store distribution terms from the start. Keep the `TranscriptionEngine` abstraction so an alternative backend can be substituted if licensing becomes incompatible with distribution goals.

### 9.2 Model management and integrity verification

Store models in the platform-specific application data directory, for example `~/Library/Application Support/masami/models/` on macOS. Download models on first use, cache them locally, and reuse existing models.

**Integrity verification:** Pin SHA-256 hashes for every model artifact in the application source as build-time constants. Verify the hash after download and before loading. Reject any artifact whose hash does not match. Handle interrupted downloads by writing to a temporary file and renaming only after verification. Never accept a model path from the frontend or from a mutable remote manifest. TinyASR model distributions already publish SHA-256 manifests for this purpose.

The application must not begin recording until the required model is available. For the initial implementation, use a fixed recognition language chosen automatically from the supported OS locale where possible, otherwise English. Application interface language and recognition language must remain separate concepts.

### 9.3 Background processing

Inference must run outside the UI thread. Use a dedicated worker managed by the Rust backend that loads the model, accepts audio input, performs recognition, returns transcription results, reports errors, and releases resources when appropriate. Keep loaded models cached while the application is running.

## 10. Localisation

The application uses `en-US` as its source language. Supported locales: `en-US`, `fi-FI`, `fr-FR`, `pt-BR`.

On first launch, read the operating system’s preferred locales, find the first supported locale, and use it; otherwise use `en-US`. The user can override the language in Configuration. The chosen language must persist across restarts. Changing language must update the settings interface immediately, and the tray menu must be rebuilt with translated labels.

Use a small custom localisation module with typed keys in `src/locales/`. Do not introduce a large internationalisation framework. For dates and other locale-sensitive display values, use the browser’s `Intl` APIs. Filename variables must remain stable and independent of interface language.

## 11. Colour themes

Support three theme modes: Light, Dark, and OS. Default: OS. The interface must be monochrome; use only shades of grey for backgrounds, text, borders, buttons, inputs, tabs, and focus indicators. The tray icon is the only element that changes colour according to application state.

Use CSS variables for light and dark palettes and `prefers-color-scheme` media queries for OS mode. Theme changes must take effect immediately.

## 12. About tab

The About tab contains: application name `masami`; application version read from application metadata rather than duplicated in frontend code; short description (“Lightweight, private, on-device speech transcription”); TinyASR attribution and licence information; third-party notices; and a link to the project repository once available.

## 13. Configuration persistence

Store settings in the platform-specific application configuration directory as JSON:

```json
{
  "schemaVersion": 1,
  "transcriptionFormat": "txt",
  "filenameTemplate": "{date}_{time}_{language}",
  "targetFolder": null,
  "saveAudio": false,
  "appLanguage": "auto",
  "theme": "os"
}
```

`targetFolder: null` means the default Documents directory. `appLanguage: "auto"` means automatic OS locale detection.

**Implementation requirements:** Create configuration on first launch; validate loaded configuration and recover gracefully from missing or malformed settings; save changes atomically by writing to a unique temporary file in the same directory, `fsync`ing the temporary file, atomically renaming it over the target, and `fsync`ing the directory where supported; preserve settings across upgrades; support future configuration migrations. On load, if the main file is missing or malformed, fall back to a last known-good backup rather than silently resetting to defaults. Use `serde` and `serde_json` in Rust.

## 14. Project structure

```
masami/
├── package.json
├── package-lock.json
├── tsconfig.json
├── vite.config.ts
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
│   ├── tauri.conf.json
│   ├── capabilities/
│   │   ├── settings-window.json
│   │   └── tray.json
│   ├── icons/
│   │   ├── tray-blue.png
│   │   ├── tray-red.png
│   │   └── tray-yellow.png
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
│   └── security/
│       ├── path-traversal.test.ts
│       └── model-integrity.test.ts
│
└── docs/
    ├── architecture.md
    ├── configuration.md
    ├── localisation.md
    └── development.md
```

## 15. Tauri commands, events, and capabilities

### Commands

Expose a minimal backend API:

- `get_settings`
- `update_settings`
- `get_app_info`
- `get_app_state`
- `select_target_folder`

Recording is primarily controlled through the tray menu. Do not expose unnecessary filesystem or microphone operations directly to the frontend. The frontend supplies only validated configuration values; the Rust backend recomputes all file paths and performs all writes.

### Capabilities

Define separate capability files for the settings window and the tray. The settings window should receive only `dialog:allow-open` for folder selection and the core commands listed above. It must not receive filesystem write permissions, shell permissions, or HTTP permissions. Use path scopes where the capability system supports them. Tauri’s capability system only reduces impact when permissions are scoped per window and per path.

### Events

Emit structured, serialisable payloads:

- `app-state-changed` — `{ "state": "processing" }`
- `settings-changed`
- `transcription-completed`
- `transcription-failed`

The Rust backend is the authoritative source of application state.

## 16. Platform-specific requirements

**macOS:** Run as a menu-bar application; hide the Dock icon; request microphone permission with the required usage description; include the `com.apple.security.device.audio-input` entitlement in the hardened runtime; support Apple Silicon; package as a `.dmg`.

**Windows:** Run in the notification area; avoid displaying an unnecessary taskbar window; handle microphone privacy settings and device enumeration when the OS privacy toggle is off; package using the standard Tauri Windows installer.

**Linux:** Support compatible system tray implementations; handle PulseAudio and PipeWire through the available audio backend; provide appropriate desktop integration; package as AppImage or another supported Linux format. Test separately under GNOME with and without the AppIndicator extension and under KDE Plasma. Define fallback behaviour when no StatusNotifier-compatible tray is available.

## 17. Testing strategy

### Unit tests

**Filename templates:** variable replacement, unknown variables, invalid characters, duplicate filenames, Unicode filenames, empty templates, timestamp consistency, and audio/transcription filename pairing.

**Settings:** default values, JSON serialisation, missing fields, invalid values, configuration migration, atomic saving, and recovery from malformed configuration.

**Localisation:** all supported locales, fallback to English, missing translation keys, and runtime language switching.

**State machine:** Idle → Starting → Recording → Stopping → Processing → Idle; failure → Error; Error → Idle; quit during recording; repeated Start/Stop requests; duplicate Start/Stop commands rejected during transitional states.

### Security tests

**Path traversal:** template inputs containing `../`, absolute paths, Windows drive letters, backslash separators, null bytes, control characters, Unicode normalisation forms that collide on case-insensitive filesystems, and symlinked target directories. Assert that no write occurs outside the configured target directory.

**Model integrity:** corrupted model files, truncated downloads, hash mismatches, and substituted files. Assert that the application refuses to load the model and reports an actionable error.

**Permission and filesystem failures:** unavailable microphone, permission denied at OS level, unwritable target directory, and read-only configuration directory. Assert a clean error path with the icon returning to blue.

### Integration tests

Recording from the default microphone; transcribing a known audio sample; writing `.txt` and `.md` files; saving optional WAV files; cleaning up temporary audio; handling missing or corrupted models; handling unwritable target folders; opening and closing settings repeatedly; changing language and theme at runtime; and startup cleanup of orphaned temporary audio.

### Platform testing

Manual tests on macOS Apple Silicon, Windows 11, Ubuntu GNOME, and KDE Plasma. On Linux, test both with and without the AppIndicator extension and under Wayland.

## 18. Implementation phases

### Phase 1: Project foundation

Establish a functioning tray-only Tauri application with the state machine and platform behaviour. Deliverables: Tauri v2 initialisation with vanilla TypeScript, Cargo configuration, tray menu, application state management, state-dependent tray icons, settings window creation, capability files with minimal permissions, and platform-specific startup behaviour. Acceptance criteria: application launches into the tray with no main window; settings opens from the tray; quit works; tray icon changes correctly when states are simulated; Linux fallback behaviour is defined and testable.

### Phase 2: Settings, localisation, and security boundaries

Complete the configuration interface and harden the frontend/backend boundary. Deliverables: two-tab settings dialog, configuration persistence with atomic replacement and backup fallback, filename template engine with autocomplete and preview, template sanitisation and path-canonicalisation checks, folder selection through a scoped capability, theme switching, localisation for all four locales, and OS locale detection. Acceptance criteria: all settings persist across restarts; autocomplete works with keyboard and mouse; invalid and path-traversing templates are rejected; all four locales work; OS locale detection works; OS theme changes are reflected automatically; the settings window has no filesystem write permissions.

### Phase 3: Audio capture and permission handling

Record microphone audio reliably with cross-platform permission handling. Deliverables: `cpal` integration, microphone capture, cross-platform permission probe, sample conversion, resampling, WAV output, temporary audio storage with a cleanup manifest, startup orphan cleanup, recording state transitions including Starting and Stopping, and microphone error handling. Acceptance criteria: Start and Stop work from the tray; recording produces valid audio; the red icon appears only while recording; permission errors produce actionable messages; audio resources are released correctly; long recordings do not cause unbounded memory usage; orphaned temporary files are removed on startup.

### Phase 4: TinyASR integration and model integrity

Produce local transcriptions with verified model loading. Deliverables: TinyASR Rust runtime integration behind the `TranscriptionEngine` trait, model loading, model downloading with pinned SHA-256 verification, model caching, offline transcription, processing state, transcription error handling, and English and Finnish recognition tests. Acceptance criteria: recorded audio is transcribed locally; processing uses the yellow icon; completed processing returns the icon to blue; models remain cached; transcription works without internet access after model installation; corrupted or substituted model files are rejected before loading.

### Phase 5: Output management and cleanup

Save reliable transcription files with safe path handling and cleanup. Deliverables: filename template resolution in Rust with destination canonicalisation, output directory creation, TXT writing, Markdown writing, collision handling, optional WAV retention, temporary file cleanup, and error recovery. Acceptance criteria: files appear in the configured directory; filenames follow the configured template; audio and text filenames match; audio is not retained when disabled; existing files are never overwritten accidentally; no file is written outside the configured target directory; temporary audio is removed after both success and failure.

### Phase 6: Packaging, licensing, and release

Produce installable applications with compliant licensing and clear Linux fallback behaviour. Deliverables: application icons, macOS permissions and entitlements, Windows packaging, Linux packaging, TinyASR licence notices and source-availability plan, third-party licence notices, installation and removal tests, clean startup verification, offline operation verification, and development/build documentation. Acceptance criteria: installable builds are available for all three platforms; the application starts without displaying an unnecessary main window; recording and transcription work after installation; settings persist across upgrades; the application does not require Python or an external inference server; TinyASR licence obligations are satisfied; Linux behaviour is documented for environments without a StatusNotifier tray.

## 19. Important implementation decisions

| Decision | Choice |
|---|---|
| Application name | masami |
| Desktop framework | Tauri v2 |
| Frontend | Vanilla TypeScript |
| Frontend framework | None |
| Node.js | v26 |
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
| Default theme | OS |
| Visual theme | Monochrome |
| Default interface language | Supported OS locale, otherwise en-US |
| Supported locales | en-US, fi-FI, fr-FR, pt-BR |
| Recording icon | Red |
| Processing and stopping icon | Yellow |
| All other states | Blue |
| Main window | None |
| Settings window | Two tabs |
| Cloud services | None required |
| Transcription processing | Local |
| Model integrity | Pinned SHA-256 hashes verified before load |
| Filename resolution | Recomputed in Rust; canonicalised destination path |
| Configuration writes | Temp file, fsync, atomic rename, backup fallback |
| Temporary audio cleanup | Per-recording directory with cleanup manifest and startup sweep |

## 20. Recommended development order

The highest technical risk is TinyASR integration, not the Tauri interface. Validate the inference engine before investing heavily in the settings interface.

The first three technical milestones should be:

1. **TinyASR proof of concept:** A standalone Rust executable successfully transcribes a Finnish WAV file using the native runtime, with SHA-256 verification of the model artifact before loading.
2. **Tauri tray proof of concept:** A tray-only application opens the settings window with scoped capabilities and switches between blue, red, and yellow icons through the state machine, including Starting and Stopping transitions.
3. **End-to-end proof of concept:** Start recording from the tray, stop recording, transcribe locally, write a text file into a canonicalised destination path, and remove temporary audio.

Once these three milestones work, the remaining implementation is comparatively straightforward. Keep TinyASR behind the `TranscriptionEngine` abstraction throughout, and treat the model-integrity check and the path-canonicalisation check as non-negotiable security boundaries rather than optional hardening.