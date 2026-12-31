# Development and release validation

## Toolchain

Node.js 26, stable Rust, npm, and the Tauri platform prerequisites are required.
When npm installs anything, explicitly use the public registry:

```sh
npm ci --registry=https://registry.npmjs.org
```

The current machine is validated by:

```sh
npm run format:check --registry=https://registry.npmjs.org
npm run lint --registry=https://registry.npmjs.org
npm run build --registry=https://registry.npmjs.org
npm test --registry=https://registry.npmjs.org
npm audit --registry=https://registry.npmjs.org

cargo fmt --manifest-path src-tauri/Cargo.toml --package masami -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --no-deps -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --lib
cargo deny --manifest-path src-tauri/Cargo.toml check
cargo llvm-cov nextest --manifest-path src-tauri/Cargo.toml --workspace --lcov --output-path lcov.info
```

## Platform matrix

Release builds must be installed and tested on:

- macOS Apple Silicon;
- Windows 11;
- Ubuntu GNOME with and without AppIndicator;
- KDE Plasma under Wayland.

The storage smoke test uses the destination and private-spool filesystems on
APFS, NTFS, and ext4. Network, removable, and sync-backed paths are refused if
the capability probe cannot establish exclusive creation, file identity, hard
link publication, and directory sync.

## Speech feasibility

The v1 runtime pin is
`c2e03f26442ab2e4b9e14c3919a85eede2f86d84`; model revision
`0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239` is immutable. English and Finnish
fixtures must be legally distributable and contain expected transcripts.
Release automation should download the pinned packs and VAD, run each fixture
offline, and record baseline hardware, expected text, peak memory, and
stop-to-save latency.

The release lab keeps English and Finnish fixture paths outside the repository
and runs them through the installed build. The shipped cap is four hours, with
a release budget requiring measured memory and latency at the cap or the
nearest accepted stress fixture.

## Recovery and permissions

Force termination at these checkpoints:

1. after the finalised WAV and journal are committed;
2. during inference;
3. after transcript publication but before journal confirmation;
4. after optional WAV publication but before private cleanup.

Also test clean restart, Later, Discard, unavailable model/destination, replaced
directory identity, default microphone loss, callback queue overflow, and low
disk space. Opening Settings and downloading a model must never prompt for or
open the microphone.

## Packaging

GitHub's protected `production` environment gates release packaging. macOS
artifacts require Developer ID signing, Hardened Runtime, notarisation, and
stapling. Windows artifacts must be Authenticode signed or explicitly labelled
unsigned. Linux artifacts are accompanied by checksums and provenance.

The release workflow packages macOS DMG, Windows NSIS, and Linux AppImage
artifacts. Signing material is intentionally not committed and remains outside
the untrusted PR path. No v1 package contains an in-app updater.
