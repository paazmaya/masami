import { renderAbout } from "./about";
import { renderAppSettings } from "./app-settings";
import { button, element } from "./dom";
import { renderSpeechSettings } from "./speech-settings";
import {
  acknowledgeError,
  getAppInfo,
  getAppState,
  getSettings,
  listModels,
  onAppStateChanged,
  onModelDownloadProgress,
  onModelsChanged,
  onSettingsChanged,
  resolveRecovery,
  startRecording,
  stopRecording,
} from "../services/tauri";
import {
  errorMessage,
  localise,
  resolveLocale,
  type SupportedLocale,
} from "../services/localisation";
import type { Settings, SettingsPatch, SettingsSnapshot } from "../types/settings";
import type { AppSnapshot, ModelsSnapshot } from "../types/state";

interface WindowData {
  settings: SettingsSnapshot;
  state: AppSnapshot;
  models: ModelsSnapshot;
  locale: SupportedLocale;
}

type TabId = "configuration" | "speech" | "about";

export async function createSettingsWindow(root: HTMLElement): Promise<void> {
  let unlistenApp: (() => void) | undefined;
  let unlistenModels: (() => void) | undefined;
  let unlistenModelProgress: (() => void) | undefined;
  let unlistenSettings: (() => void) | undefined;
  let data: WindowData | undefined;
  let currentTab: TabId = "configuration";

  const refreshApp = async () => {
    if (!data) return;
    const state = await getAppState();
    if (state.appRevision < data.state.appRevision) return;
    data.state = state;
    render();
  };
  const refreshModels = async () => {
    if (!data) return;
    const models = await listModels();
    if (models.modelsRevision < data.models.modelsRevision) return;
    data.models = models;
    render();
  };

  unlistenApp = await onAppStateChanged(() => void refreshApp());
  unlistenModels = await onModelsChanged(() => void refreshModels());
  unlistenModelProgress = await onModelDownloadProgress((event) => {
    if (!data || event.modelsRevision < data.models.modelsRevision) return;
    const pack = data.models.packs.find((item) => item.packId === event.packId);
    if (!pack) return;
    data.models.modelsRevision = event.modelsRevision;
    pack.download = {
      downloadId: event.downloadId,
      receivedBytes: event.receivedBytes,
      totalBytes: event.totalBytes,
    };
    render();
  });
  unlistenSettings = await onSettingsChanged((event) => {
    if (!data || event.settingsRevision < data.settings.settingsRevision) return;
    data.settings.settingsRevision = event.settingsRevision;
    applyPatch(data.settings.settings, event.change);
    if (event.change.field === "targetFolder") {
      void refreshApp();
    }
  });

  const [settings, state, models, info] = await Promise.all([
    getSettings(),
    getAppState(),
    listModels(),
    getAppInfo(),
  ]);
  data = {
    settings,
    state,
    models,
    locale: resolveLocale(settings.settings.appLanguage),
  };
  if (!state.setupComplete || state.state === "recoveryPending") {
    currentTab = "speech";
  }

  window.addEventListener("beforeunload", () => {
    unlistenApp?.();
    unlistenModels?.();
    unlistenModelProgress?.();
    unlistenSettings?.();
  });

  function render(): void {
    if (!data) return;
    document.documentElement.dataset.theme = data.settings.settings.theme;
    document.documentElement.lang = data.locale;
    root.replaceChildren();
    const shell = element("div", "settings-shell");
    shell.append(
      renderStatus(
        data,
        () => render(),
        (tab) => {
          currentTab = tab;
          render();
        },
      ),
      renderTabs(data.locale, currentTab, (tab) => {
        currentTab = tab;
        render();
        if (tab === "speech") {
          queueMicrotask(() => shell.querySelector<HTMLElement>(".panel-heading")?.focus());
        }
      }),
    );
    const panels = element("div");
    const applied = (patch: SettingsPatch) => {
      if (!data) return;
      const focusedId =
        document.activeElement instanceof HTMLElement ? document.activeElement.id : "";
      applyPatch(data.settings.settings, patch);
      if (patch.field === "appLanguage" || patch.field === "theme") {
        data.locale = resolveLocale(data.settings.settings.appLanguage);
        render();
        if (focusedId) {
          queueMicrotask(() => document.getElementById(focusedId)?.focus());
        }
      } else if (
        patch.field === "recognitionLanguage" &&
        data.models.packs.some(
          (pack) =>
            pack.available && pack.languages.some((language) => language.id === patch.value),
        )
      ) {
        void refreshApp();
      }
    };
    panels.append(
      renderPanel(
        "configuration",
        currentTab,
        renderAppSettings(
          data.settings.settings,
          data.locale,
          data.state.effectiveTargetFolder,
          applied,
        ),
      ),
      renderPanel(
        "speech",
        currentTab,
        renderSpeechSettings(
          data.settings.settings,
          data.models,
          data.locale,
          data.state.setupComplete,
          applied,
          () => void refreshModels(),
        ).node,
      ),
      renderPanel("about", currentTab, renderAbout(info, data.locale)),
    );
    shell.append(panels);
    root.append(shell);
  }

  render();
  const firstHeading = root.querySelector<HTMLElement>(
    '[role="tabpanel"]:not([hidden]) .panel-heading',
  );
  if (firstHeading) firstHeading.tabIndex = -1;
  if (!state.setupComplete || state.state === "recoveryPending") {
    queueMicrotask(() =>
      root.querySelector<HTMLElement>('[role="tabpanel"]:not([hidden]) .panel-heading')?.focus(),
    );
  }
}

function applyPatch(settings: Settings, patch: SettingsPatch): void {
  if (patch.field === "restoreDefaultTarget") {
    settings.targetFolder = null;
    return;
  }
  if (patch.field === "targetFolder") {
    settings.targetFolder = patch.value;
    return;
  }
  Object.assign(settings, { [patch.field]: patch.value });
}

function renderPanel(id: TabId, active: TabId, contents: HTMLElement): HTMLElement {
  const panel = element("section", "tab-panel");
  panel.id = `${id}-panel`;
  panel.role = "tabpanel";
  panel.setAttribute("aria-labelledby", `${id}-tab`);
  panel.hidden = active !== id;
  panel.append(contents);
  return panel;
}

function renderTabs(
  locale: SupportedLocale,
  active: TabId,
  select: (tab: TabId) => void,
): HTMLElement {
  const tabs = element("nav", "tabs");
  tabs.setAttribute("role", "tablist");
  const entries: Array<[TabId, string]> = [
    ["configuration", localise(locale, "tabConfiguration")],
    ["speech", localise(locale, "tabSpeech")],
    ["about", localise(locale, "tabAbout")],
  ];
  entries.forEach(([id, label], index) => {
    const tab = button(label, "secondary");
    tab.className = "tab";
    tab.id = `${id}-tab`;
    tab.role = "tab";
    tab.tabIndex = active === id ? 0 : -1;
    tab.setAttribute("aria-controls", `${id}-panel`);
    tab.setAttribute("aria-selected", String(active === id));
    tab.addEventListener("click", () => select(id));
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      const delta = event.key === "ArrowRight" ? 1 : -1;
      const next = entries[(index + delta + entries.length) % entries.length];
      if (next) select(next[0]);
    });
    tabs.append(tab);
  });
  return tabs;
}

function renderStatus(
  data: WindowData,
  rerender: () => void,
  showTab: (tab: "speech" | "configuration") => void,
): HTMLElement {
  const region = element("section", "status-region");
  region.setAttribute("aria-label", localise(data.locale, "status"));
  region.setAttribute("aria-live", "polite");
  const line = element("div", "status-line");
  const copy = element("p", "status-copy", stateText(data));
  if (data.settings.notice) {
    copy.textContent += ` ${errorMessage(data.locale, data.settings.notice)}`;
  }
  if (data.state.statusNotice) {
    copy.textContent += ` ${errorMessage(data.locale, data.state.statusNotice)}`;
  }
  if (data.state.lastOutcome) {
    const outcome = data.state.lastOutcome.outcome;
    if (outcome.kind === "saved") {
      copy.textContent += ` ${localise(data.locale, "recordingSaved")} ${localise(data.locale, "savedLocation")}: ${outcome.transcriptDisplayPath}`;
      if (outcome.audio.kind === "failed") {
        copy.textContent += ` (${outcome.audio.error.code})`;
      }
    } else if (outcome.kind === "noSpeech") {
      copy.textContent += ` ${localise(data.locale, "noSpeech")}`;
    }
  }
  line.append(copy);

  const action = actionButton(data, showTab, rerender);
  if (action) line.append(action);
  region.append(line);

  if (data.state.pendingRecovery) {
    const recovery = element("div", "recovery-summary");
    recovery.append(
      element("strong", undefined, localise(data.locale, "recoveryTitle")),
      element(
        "p",
        undefined,
        `${new Date(data.state.pendingRecovery.startedAt).toLocaleString(data.locale)} · ${data.state.pendingRecovery.recognitionLanguage}`,
      ),
    );
    const actions = element("div", "field-row");
    for (const [label, actionName] of [
      [localise(data.locale, "restartTranscription"), "restart"],
      [localise(data.locale, "discardRecording"), "discard"],
      [localise(data.locale, "later"), "later"],
    ] as const) {
      const control = button(label, actionName === "discard" ? "danger" : "secondary");
      control.addEventListener("click", () => {
        void resolveRecovery(data.state.pendingRecovery!.jobId, actionName);
      });
      actions.append(control);
    }
    recovery.append(actions);
    region.append(recovery);
  }
  return region;
}

function stateText(data: WindowData): string {
  const keys = {
    idle: "stateIdle",
    starting: "stateStarting",
    recording: "stateRecording",
    stopping: "stateStopping",
    preparingModel: "statePreparingModel",
    processing: "stateProcessing",
    recoveryPending: "stateRecoveryPending",
    error: "stateError",
  } as const;
  const text = localise(data.locale, keys[data.state.state]);
  if (data.state.lastError) {
    return `${text} ${errorMessage(data.locale, data.state.lastError.code)}`;
  }
  if (data.state.readiness.kind === "blocked" && data.state.readiness.reason) {
    return `${text} ${errorMessage(data.locale, data.state.readiness.reason)}`;
  }
  return text;
}

function actionButton(
  data: WindowData,
  showTab: (tab: "speech" | "configuration") => void,
  rerender: () => void,
): HTMLButtonElement | undefined {
  if (data.state.state === "recording") {
    const stop = button(localise(data.locale, "stopListening"), "primary");
    stop.addEventListener("click", () => void stopRecording());
    return stop;
  }
  if (data.state.state === "idle") {
    const start = button(
      data.state.setupComplete
        ? localise(data.locale, "startListening")
        : localise(data.locale, "finishSetup"),
      "primary",
    );
    start.addEventListener("click", () => {
      if (data.state.readiness.kind === "blocked") {
        showTab(data.state.readiness.settingsTab === "configuration" ? "configuration" : "speech");
      } else if (data.state.setupComplete) {
        void startRecording();
      } else {
        showTab("speech");
      }
    });
    return start;
  }
  if (data.state.state === "error") {
    const acknowledge = button(localise(data.locale, "acknowledgeError"), "secondary");
    acknowledge.addEventListener("click", () => {
      void acknowledgeError().then(rerender);
    });
    return acknowledge;
  }
  const disabled = button(
    data.state.state === "recoveryPending"
      ? localise(data.locale, "recoveryTitle")
      : stateText(data),
    "secondary",
  );
  disabled.disabled = true;
  return disabled;
}
