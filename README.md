# masami

![masami recording a transcript outdoors in Nara](public/images/masami-wide.png)

masami is a lightweight, local-first desktop app that records the default
microphone, transcribes speech locally with TinyASR, and publishes a TXT or
Markdown transcript to a configured folder.

Audio and transcripts are never uploaded by the app. Model downloads are
explicit and verified against pinned sizes and SHA-256 hashes. There is no
telemetry, global hotkey, live partial transcription, microphone selector, or
automatic updater in v1.

## Technology

- Tauri v2 with a vanilla TypeScript/Vite Settings window
- Rust state controller, `cpal` capture, `rubato` resampling, and PCM WAV storage
- TinyASR full-context inference behind a `TranscriptionEngine` abstraction
- Native tray, explicit model downloads, atomic settings, and recovery journaling
- English, Finnish, French, and Brazilian Portuguese interfaces

The TinyASR runtime is pinned as a Cargo Git dependency to the verified Apache-2.0 commit
`c2e03f26442ab2e4b9e14c3919a85eede2f86d84`. The model catalog is pinned to
Hugging Face revision `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`.
The crates.io 0.1.0 artifact is intentionally not used because its published
metadata still says GPL-3.0-or-later.

## Development

Requirements:

- Node.js 26 and npm
- stable Rust with `rustfmt` and `clippy`
- the platform prerequisites documented by Tauri
- ALSA development files on Linux, including Ayatana AppIndicator for tray

Always use the public npm registry explicitly:

```sh
npm ci --registry=https://registry.npmjs.org
npm run build --registry=https://registry.npmjs.org
npm test --registry=https://registry.npmjs.org
```

Run the app:

```sh
npm run tauri -- dev
```

Rust checks:

```sh
cargo fmt --manifest-path src-tauri/Cargo.toml --package masami
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --no-deps -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo deny --manifest-path src-tauri/Cargo.toml check
```

See [development.md](docs/development.md) for platform and release testing,
and [architecture.md](docs/architecture.md) for the security and recovery
boundaries.

## Privacy and support

The frontend cannot read files or the microphone. Rust owns those operations
and exposes only typed, allowlisted commands. Logs contain IDs and stable error
codes, not transcript or audio content. A completed private WAV is retained
only while a recoverable job is pending, regardless of the optional exported
audio setting.

The default destination is `Documents/masami-transcriptions`. Existing files
are never replaced: publication stages a complete file in the trusted
directory, syncs it, and publishes by a same-filesystem no-replace hard link.
masami refuses a destination if that operation cannot be verified.

## Licence

masami is MIT licensed. TinyASR runtime and models are Apache-2.0, Silero VAD
is MIT, and the model training data is primarily YODAS v3 (CC BY 3.0).
Offline licence and attribution text ships in the About tab and in
[src/notices/](src/notices/).
