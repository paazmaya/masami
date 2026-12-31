# Localisation

`en-US` is the typed source dictionary. `fi-FI`, `fr-FR`, and `pt-BR` must have
the exact same key set; the Vitest suite enforces this in CI.

The application language is independent of the TinyASR recognition language.
`auto` selects the first supported OS locale and otherwise falls back to
English. Runtime locale changes update the document language, labels, language
name display, alphabetical order, and tray labels.

Filename tokens and persisted recognition language IDs remain stable and are
never translated. Model and language display names use `Intl.DisplayNames`;
catalog English is only a fallback for unusual IDs.

Manual pseudo-localisation should repeat each source label with a conspicuous
suffix to expose hard-coded strings. Manual acceptance covers VoiceOver, NVDA,
and Orca navigation of tabs, disabled language options, autocomplete, save
feedback, and recovery actions at 200% scaling and in forced-colours mode.
