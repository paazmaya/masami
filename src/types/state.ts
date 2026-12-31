export type AppState =
  | "idle"
  | "starting"
  | "recording"
  | "stopping"
  | "preparingModel"
  | "processing"
  | "recoveryPending"
  | "error";

export interface AppError {
  code: string;
  context?: Record<string, string>;
}

export interface RecoverySummary {
  jobId: string;
  startedAt: string;
  durationMs: number;
  recognitionLanguage: string;
}

export interface Readiness {
  kind: "ready" | "blocked";
  reason?: string;
  settingsTab?: "configuration" | "speech";
}

export interface SavedOutcome {
  kind: "saved";
  transcriptDisplayPath: string;
  audioDisplayPath?: string;
  audio: { kind: "notRequested" } | { kind: "saved" } | { kind: "failed"; error: AppError };
}

export type JobOutcome = SavedOutcome | { kind: "noSpeech" } | { kind: "failed"; error: AppError };

export interface LastOutcome {
  jobId: string;
  outcome: JobOutcome;
}

export interface AppSnapshot {
  appRevision: number;
  state: AppState;
  activeJobId: string | null;
  readiness: Readiness;
  lastOutcome: LastOutcome | null;
  pendingRecovery: RecoverySummary | null;
  setupComplete: boolean;
  microphoneActive: boolean;
  lastError: AppError | null;
  statusNotice: string | null;
  effectiveTargetFolder: string | null;
}

export interface ModelLanguage {
  id: string;
  name: string;
}

export type ModelStatus =
  | "notDownloaded"
  | "downloading"
  | "downloaded"
  | "inUse"
  | "updateAvailable"
  | "failed";

export interface ModelPack {
  packId: string;
  languages: ModelLanguage[];
  pinnedRevision: string;
  installedRevision: string | null;
  downloadSizeBytes: number;
  onDiskBytes: number;
  status: ModelStatus;
  available: boolean;
  inUse: boolean;
  download: {
    downloadId: string;
    receivedBytes: number;
    totalBytes: number;
  } | null;
  error: AppError | null;
}

export interface ModelsSnapshot {
  modelsRevision: number;
  packs: ModelPack[];
}
