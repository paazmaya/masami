# Architecture

## Boundaries

The bundled webview renders Settings only. It has no direct filesystem,
microphone, shell, HTTP, dialog, or opener permission. The settings-window
capability grants typed event subscriptions and the application command list.
Rust validates every patch, catalog ID, recovery action, path choice, and state
transition independently of frontend validation.

The backend is the owner of:

- the single authoritative state machine and tray icon colour;
- the default microphone stream;
- the private, reboot-persistent WAV spool;
- model download, verification, loading, and inference;
- settings and recovery journal durability;
- trusted-directory-relative output publication.

## State machine

`Idle → PreparingModel → Starting → Recording → Stopping → Processing → Idle`
is the live path. A recoverable restart uses
`RecoveryPending → PreparingModel → Processing` and never opens the microphone.
Errors require explicit acknowledgement. A worker ID can change state only
through the active job path; a new recording cannot begin while processing is
still active.

## Recording

`cpal` callbacks copy converted samples into a bounded, non-blocking channel.
A worker thread downsamples with `rubato`, writes 16 kHz mono PCM16 to a private
WAV, flushes, and finalises the WAV header. Queue overflow fails the job;
callback/device loss can finish usable audio and records an incomplete warning.
A monotonic sample cap enforces the four-hour shipped ceiling.

## Publication

The backend resolves the filename from the persisted start-time metadata and
applies portable component rules. It opens a trusted directory handle and
probes same-filesystem hard-link creation before recording. Complete transcript
bytes are staged and synced, recorded in the recovery journal by file identity,
then published by an atomic no-replace hard link. Collisions increment the base
suffix. The optional WAV uses the same base and is a second, independent
publication.

Settings are written through a private temporary file plus atomic replacement
and retain a last-known-good backup. A valid recovery journal is committed
only after the private WAV is final.

## Inference

TinyASR receives only verified model bytes. Each compressed artifact is pinned
by immutable Hugging Face revision, byte length, and SHA-256; exact cached
bytes are rehashed before loading. Full-context `Transcription` runs on a
worker thread. A no-speech result is represented distinctly from an empty or
failed transcription.

## Logging

Local JSON logs are rotated daily, private to the user, limited to 10 MiB, and
aged out after 30 days. Only IDs, stable error codes, counts, and coarse
operation state are logged. Transcript text, audio, selected paths, and
upstream strings are excluded.
