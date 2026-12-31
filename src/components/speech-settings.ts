import { button, element, labelledField } from "./dom";
import { FieldSaver } from "../services/settings";
import { cancelModelDownload, deleteModel, downloadModel } from "../services/tauri";
import {
  errorMessage,
  formatBytes,
  languageName,
  localise,
  type SupportedLocale,
} from "../services/localisation";
import type { Settings, SettingsPatch } from "../types/settings";
import type { ModelPack, ModelStatus, ModelsSnapshot } from "../types/state";

export interface SpeechSettingsView {
  node: HTMLElement;
  heading: HTMLElement;
}

export function renderSpeechSettings(
  settings: Settings,
  models: ModelsSnapshot,
  locale: SupportedLocale,
  setupComplete: boolean,
  onSettingsApplied: (patch: SettingsPatch) => void,
  onModelsChanged: () => void,
): SpeechSettingsView {
  const root = element("div", "form-grid");
  const heading = element("h1", "panel-heading", localise(locale, "tabSpeech"));
  heading.tabIndex = -1;
  root.append(heading);

  if (!setupComplete) {
    root.append(element("aside", "onboarding-callout", localise(locale, "onboarding")));
  }

  const languages = languageCatalog(models.packs, locale);
  const recognition = element("select");
  const placeholder = element("option", undefined, localise(locale, "chooseLanguage"));
  placeholder.value = "";
  placeholder.disabled = true;
  recognition.append(placeholder);
  if (!settings.recognitionLanguage) recognition.value = "";

  const available = element("optgroup", undefined, undefined);
  available.label = localise(locale, "availableLanguages");
  const unavailable = element("optgroup", undefined, undefined);
  unavailable.label = localise(locale, "unavailableLanguages");
  for (const language of languages) {
    const option = element("option", undefined, `${language.name} (${language.id})`);
    option.value = language.id;
    option.disabled = !language.available;
    (language.available ? available : unavailable).append(option);
  }
  recognition.append(available, unavailable);
  if (settings.recognitionLanguage) {
    recognition.value = settings.recognitionLanguage;
  }
  const recognitionField = labelledField(
    localise(locale, "recognitionLanguage"),
    recognition,
    localise(locale, "recognitionHelp"),
  );
  const languageFeedback = element("p", "saved-indicator");
  languageFeedback.setAttribute("role", "status");
  recognitionField.append(languageFeedback);
  const saver = new FieldSaver();
  recognition.addEventListener("change", () => {
    const patch = {
      field: "recognitionLanguage",
      value: recognition.value,
    } as const;
    void saver.save("recognitionLanguage", patch, (feedback) => {
      if (feedback.kind === "saving") {
        languageFeedback.textContent = localise(locale, "saving");
      } else if (feedback.kind === "saved") {
        languageFeedback.textContent = `✓ ${localise(locale, "saved")}`;
        window.setTimeout(() => {
          languageFeedback.textContent = "";
        }, 3000);
        onSettingsApplied(patch);
      } else {
        languageFeedback.textContent = errorMessage(locale, feedback.message);
        const retry = button(localise(locale, "retry"), "secondary");
        retry.addEventListener("click", () => recognition.dispatchEvent(new Event("change")));
        languageFeedback.append(element("span", undefined, " "), retry);
      }
    });
  });
  root.append(recognitionField);

  const search = element("input");
  search.type = "search";
  const searchField = labelledField(
    localise(locale, "modelSearch"),
    search,
    localise(locale, "modelSearchHelp"),
  );
  const onlyMatchingRow = element("div", "field-row");
  const onlyMatching = element("input");
  onlyMatching.type = "checkbox";
  onlyMatching.id = "show-only-matching";
  onlyMatching.checked = settings.showOnlyMatchingModels;
  const onlyMatchingLabel = element("label", undefined, localise(locale, "onlyMatching"));
  onlyMatchingLabel.htmlFor = onlyMatching.id;
  onlyMatchingRow.append(onlyMatching, onlyMatchingLabel);
  searchField.append(onlyMatchingRow);
  const onlyMatchingFeedback = element("p", "saved-indicator");
  searchField.append(onlyMatchingFeedback);
  root.append(searchField);

  const list = element("div", "model-list");
  root.append(list);
  const renderModels = () => {
    const query = search.value.trim().toLocaleLowerCase(locale);
    const sorted = models.packs.toSorted((a, b) => a.packId.localeCompare(b.packId, locale));
    const matches = sorted.filter((pack) => packMatches(pack, query));
    const nonMatches = query ? sorted.filter((pack) => !packMatches(pack, query)) : [];
    list.replaceChildren();
    if (matches.length > 0) {
      list.append(
        groupHeading(
          query ? `${localise(locale, "matches")} (${matches.length})` : localise(locale, "pack"),
        ),
      );
      matches.forEach((pack) => list.append(renderModel(pack, true, locale, onModelsChanged)));
    }
    if (!onlyMatching.checked && nonMatches.length > 0) {
      list.append(groupHeading(localise(locale, "nonMatches")));
      nonMatches.forEach((pack) => list.append(renderModel(pack, false, locale, onModelsChanged)));
    }
    if (query && matches.length === 0 && (onlyMatching.checked || nonMatches.length === 0)) {
      list.append(element("p", "muted", localise(locale, "noModelsFound")));
    }
  };
  search.addEventListener("input", renderModels);
  onlyMatching.addEventListener("change", () => {
    const patch = {
      field: "showOnlyMatchingModels",
      value: onlyMatching.checked,
    } as const;
    void saver
      .save(patch.field, patch, (feedback) => {
        if (feedback.kind === "saving") {
          onlyMatchingFeedback.textContent = localise(locale, "saving");
        } else if (feedback.kind === "saved") {
          onlyMatchingFeedback.textContent = `✓ ${localise(locale, "saved")}`;
          window.setTimeout(() => {
            onlyMatchingFeedback.textContent = "";
          }, 3000);
        } else {
          onlyMatchingFeedback.textContent = errorMessage(locale, feedback.message);
          const retry = button(localise(locale, "retry"), "secondary");
          retry.addEventListener("click", () => onlyMatching.dispatchEvent(new Event("change")));
          onlyMatchingFeedback.append(element("span", undefined, " "), retry);
        }
      })
      .then((saved) => {
        if (saved) onSettingsApplied(patch);
      });
    renderModels();
  });
  renderModels();
  return { node: root, heading };
}

function groupHeading(text: string): HTMLElement {
  return element("h2", "model-group-title", text);
}

function packMatches(pack: ModelPack, query: string): boolean {
  if (!query) return true;
  return pack.languages.some(
    ({ id, name }) =>
      id.toLocaleLowerCase().includes(query) || name.toLocaleLowerCase().includes(query),
  );
}

function languageCatalog(packs: ModelPack[], locale: SupportedLocale) {
  const catalog = new Map<string, { id: string; name: string; available: boolean }>();
  for (const pack of packs) {
    for (const language of pack.languages) {
      const current = catalog.get(language.id);
      catalog.set(language.id, {
        id: language.id,
        name: languageName(language.id, locale, language.name),
        available: Boolean(current?.available || pack.available),
      });
    }
  }
  return [...catalog.values()].toSorted(
    (a, b) =>
      Number(b.available) - Number(a.available) ||
      a.name.localeCompare(b.name, locale) ||
      a.id.localeCompare(b.id, locale),
  );
}

function renderModel(
  pack: ModelPack,
  match: boolean,
  locale: SupportedLocale,
  changed: () => void,
): HTMLElement {
  const card = element("article", "model-card");
  card.dataset.match = String(match);
  const languages = pack.languages
    .map(({ name, id }) => `${languageName(id, locale, name)} (${id})`)
    .join(", ");
  card.append(
    element("h3", undefined, pack.packId),
    element("p", undefined, `${localise(locale, "languages")}: ${languages}`),
  );
  const meta = element("div", "model-meta");
  meta.append(
    element("span", undefined, `${localise(locale, "version")}: ${pack.pinnedRevision}`),
    element(
      "span",
      undefined,
      `${localise(locale, "downloadSize")}: ${formatBytes(pack.downloadSizeBytes, locale)}`,
    ),
  );
  if (pack.onDiskBytes > 0) {
    meta.append(
      element(
        "span",
        undefined,
        `${localise(locale, "onDiskSize")}: ${formatBytes(pack.onDiskBytes, locale)}`,
      ),
    );
  }
  const status = statusLabel(pack.status, locale);
  meta.append(element("strong", undefined, status));
  card.append(meta);

  if (pack.status === "downloading" && pack.download) {
    const progress = element("progress");
    progress.max = pack.download.totalBytes;
    progress.value = pack.download.receivedBytes;
    progress.setAttribute(
      "aria-label",
      `${status}: ${formatBytes(pack.download.receivedBytes, locale)} / ${formatBytes(pack.download.totalBytes, locale)}`,
    );
    card.append(progress);
  }
  if (pack.error) {
    card.append(element("p", "field-error", errorMessage(locale, pack.error.code)));
  }
  if (pack.inUse) {
    card.append(element("p", "muted", localise(locale, "modelInUse")));
  }

  const actions = element("div", "model-actions");
  if (pack.status === "downloading") {
    const cancel = button(localise(locale, "cancel"), "secondary");
    cancel.disabled = !pack.download;
    cancel.addEventListener("click", () => {
      if (!pack.download) return;
      void cancelModelDownload(pack.packId, pack.download.downloadId);
    });
    actions.append(cancel);
  } else if (pack.status === "notDownloaded" || pack.status === "failed") {
    const download = button(
      pack.status === "failed" ? localise(locale, "retry") : localise(locale, "download"),
      "primary",
    );
    download.addEventListener("click", () => {
      void downloadModel(pack.packId).then(changed);
    });
    actions.append(download);
  } else if (pack.status === "updateAvailable") {
    const update = button(localise(locale, "update"), "primary");
    update.disabled = pack.inUse;
    update.addEventListener("click", () => {
      void downloadModel(pack.packId).then(changed);
    });
    actions.append(update);
  }
  if (pack.onDiskBytes > 0) {
    const remove = button(localise(locale, "delete"), "danger");
    remove.disabled = pack.inUse;
    remove.addEventListener("click", () => {
      void deleteModel(pack.packId).then(changed);
    });
    actions.append(remove);
  }
  card.append(actions);
  return card;
}

function statusLabel(status: ModelStatus, locale: SupportedLocale): string {
  const keys = {
    notDownloaded: "statusNotDownloaded",
    downloading: "statusDownloading",
    downloaded: "statusDownloaded",
    inUse: "statusInUse",
    updateAvailable: "statusUpdateAvailable",
    failed: "statusFailed",
  } as const;
  return localise(locale, keys[status]);
}
