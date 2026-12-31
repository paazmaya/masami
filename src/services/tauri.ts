import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { SettingsChange, SettingsPatch, SettingsSnapshot } from "../types/settings";
import type { AppSnapshot, ModelsSnapshot } from "../types/state";

export interface FilenameIssue {
  code: string;
  variableId?: string;
}

export interface TemplateInspection {
  variableIds: string[];
  issues: FilenameIssue[];
  preview: string | null;
  completion: {
    replaceStartUtf16: number;
    replaceEndUtf16: number;
    suggestions: string[];
  } | null;
}

export interface AppInfo {
  name: string;
  version: string;
  description: string;
  tinyAsrRevision: string;
  tinyAsrLicense: string;
  links: Array<{ id: string; label: string }>;
}

export const getSettings = () => invoke<SettingsSnapshot>("get_settings");
export const updateSettings = (patch: SettingsPatch) =>
  invoke<SettingsChange>("update_settings", { patch });
export const inspectFilenameTemplate = (template: string, caretUtf16: number) =>
  invoke<TemplateInspection>("inspect_filename_template", {
    template,
    caretUtf16,
  });
export const getAppInfo = () => invoke<AppInfo>("get_app_info");
export const getAppState = () => invoke<AppSnapshot>("get_app_state");
export const listModels = () => invoke<ModelsSnapshot>("list_models");
export const downloadModel = (packId: string) => invoke<void>("download_model", { packId });
export const cancelModelDownload = (packId: string, downloadId: string) =>
  invoke<void>("cancel_model_download", { packId, downloadId });
export const deleteModel = (packId: string) => invoke<void>("delete_model", { packId });
export const selectTargetFolder = () => invoke<void>("select_target_folder");
export const startRecording = () => invoke<void>("start_recording");
export const stopRecording = () => invoke<void>("stop_recording");
export const acknowledgeError = () => invoke<void>("acknowledge_error");
export const resolveRecovery = (jobId: string, action: "restart" | "discard" | "later") =>
  invoke<void>("resolve_recovery", { jobId, action });
export const openAboutLink = (linkId: string) => invoke<void>("open_about_link", { linkId });

export const onSettingsChanged = (handler: (event: SettingsChange) => void) =>
  listen<SettingsChange>("settings-changed", (event) => handler(event.payload));
export const onAppStateChanged = (handler: () => void) =>
  listen("app-state-changed", () => handler());
export const onModelsChanged = (handler: () => void) => listen("models-changed", () => handler());
export const onModelDownloadProgress = (
  handler: (event: {
    modelsRevision: number;
    packId: string;
    downloadId: string;
    receivedBytes: number;
    totalBytes: number;
  }) => void,
) =>
  listen<{
    modelsRevision: number;
    packId: string;
    downloadId: string;
    receivedBytes: number;
    totalBytes: number;
  }>("model-download-progress", (event) => handler(event.payload));

export async function listenBeforeSnapshot<T>(
  subscribe: () => Promise<UnlistenFn>,
  snapshot: () => Promise<T>,
): Promise<[T, UnlistenFn]> {
  const unlisten = await subscribe();
  const initial = await snapshot();
  return [initial, unlisten];
}
