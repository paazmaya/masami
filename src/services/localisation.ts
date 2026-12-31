import enUS from "../locales/en-US.json";
import fiFI from "../locales/fi-FI.json";
import frFR from "../locales/fr-FR.json";
import ptBR from "../locales/pt-BR.json";
import type { AppLanguage } from "../types/settings";

const dictionaries = {
  "en-US": enUS,
  "fi-FI": fiFI,
  "fr-FR": frFR,
  "pt-BR": ptBR,
} as const;

export type MessageKey = keyof typeof enUS;
export type SupportedLocale = keyof typeof dictionaries;

export function supportedLocales(): SupportedLocale[] {
  return Object.keys(dictionaries) as SupportedLocale[];
}

export function resolveLocale(
  setting: AppLanguage,
  preferred = navigator.languages,
): SupportedLocale {
  if (setting !== "auto") return setting;
  const supported = supportedLocales();
  for (const candidate of preferred) {
    const exact = supported.find((locale) => locale.toLowerCase() === candidate.toLowerCase());
    if (exact) return exact;
    const language = candidate.split("-")[0]?.toLowerCase();
    const languageMatch = supported.find(
      (locale) => locale.split("-")[0]?.toLowerCase() === language,
    );
    if (languageMatch) return languageMatch;
  }
  return "en-US";
}

export function localise(locale: SupportedLocale, key: MessageKey): string {
  return dictionaries[locale][key] ?? enUS[key];
}

export function formatBytes(bytes: number, locale: SupportedLocale): string {
  return new Intl.NumberFormat(locale, {
    notation: "compact",
    unit: "byte",
    unitDisplay: "short",
    style: "unit",
  }).format(bytes);
}

export function languageName(id: string, locale: SupportedLocale, fallback: string): string {
  try {
    return new Intl.DisplayNames([locale], { type: "language" }).of(id) ?? fallback;
  } catch {
    return fallback;
  }
}

export function errorMessage(locale: SupportedLocale, code: string): string {
  const keys: Record<string, MessageKey> = {
    microphonePermissionDenied: "errorMicrophonePermission",
    microphoneNotAvailable: "errorMicrophoneUnavailable",
    destinationUnavailable: "errorDestination",
    recoveryDestinationUnavailable: "errorDestination",
    modelUnavailable: "errorModelUnavailable",
    recognitionLanguageUnavailable: "errorModelUnavailable",
    recoveryModelUnavailable: "errorModelUnavailable",
    audioBufferOverflow: "errorAudioOverflow",
    filesystemUnsupported: "errorFilesystem",
    modelDownloadFailed: "errorDownload",
    modelDiskSpaceInsufficient: "errorDownload",
    modelHashMismatch: "errorIntegrity",
    modelSizeMismatch: "errorIntegrity",
    recognitionLanguageMissing: "recognitionHelp",
    recoveryPending: "stateRecoveryPending",
    recordingStoppedAtDurationCap: "noticeDurationCap",
    recordingIncompleteDeviceLoss: "noticeDeviceLoss",
    configurationRecoveredFromBackup: "noticeConfigurationRecovered",
    configurationReset: "noticeConfigurationReset",
  };
  return keys[code] ? localise(locale, keys[code]) : localise(locale, "unknownError");
}
