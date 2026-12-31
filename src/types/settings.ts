export type TranscriptionFormat = "txt" | "md";
export type AppLanguage = "auto" | "en-US" | "fi-FI" | "fr-FR" | "pt-BR";
export type Theme = "light" | "dark" | "os";

export interface Settings {
  transcriptionFormat: TranscriptionFormat;
  filenameTemplate: string;
  targetFolder: string | null;
  saveAudio: boolean;
  notifyOnCompletion: boolean;
  appLanguage: AppLanguage;
  theme: Theme;
  recognitionLanguage: string | null;
  showOnlyMatchingModels: boolean;
}

export type SettingsPatch =
  | { field: "transcriptionFormat"; value: TranscriptionFormat }
  | { field: "filenameTemplate"; value: string }
  | { field: "restoreDefaultTarget"; value: true }
  | { field: "targetFolder"; value: string }
  | { field: "saveAudio"; value: boolean }
  | { field: "notifyOnCompletion"; value: boolean }
  | { field: "appLanguage"; value: AppLanguage }
  | { field: "theme"; value: Theme }
  | { field: "recognitionLanguage"; value: string }
  | { field: "showOnlyMatchingModels"; value: boolean };

export interface SettingsSnapshot {
  settingsRevision: number;
  settings: Settings;
  notice: string | null;
}

export interface SettingsChange {
  settingsRevision: number;
  change: SettingsPatch;
}
