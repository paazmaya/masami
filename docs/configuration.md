# Configuration

Settings live in the platform configuration directory as `settings.json`.
The persisted schema is:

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

`targetFolder: null` means `Documents/masami-transcriptions`. A selected native
path is persisted only when a Unicode string round-trips to the same native
representation. A missing or unavailable saved destination is not silently
changed.

Each setting patch is validated and committed independently. Invalid templates
and failed writes leave the last committed value authoritative. Primary
configuration corruption falls back to `settings.backup.json` and reports the
recovery; both files are private.

The six filename variables are `{date}`, `{time}`, `{datetime}`, `{language}`,
`{timestamp}`, and `{uuid}`. Rust owns parsing, autocomplete, preview, and
final rendering. Unknown variables, braces, path separators, Windows-illegal
characters, reserved device names, controls, excessive component length, and
`..` are rejected.

Application data is version-independent. Downloaded model revisions survive
application upgrades. A first-run marker remains complete if the user later
deletes the selected model, so setup guidance is not replayed automatically.
