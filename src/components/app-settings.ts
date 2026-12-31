import { button, element, labelledField } from "./dom";
import { FilenameAutocomplete } from "./filename-autocomplete";
import { FieldSaver, type SaveFeedback } from "../services/settings";
import { selectTargetFolder } from "../services/tauri";
import {
  errorMessage,
  localise,
  type MessageKey,
  type SupportedLocale,
} from "../services/localisation";
import type {
  AppLanguage,
  Settings,
  SettingsPatch,
  Theme,
  TranscriptionFormat,
} from "../types/settings";

type PatchField = SettingsPatch["field"];

export function renderAppSettings(
  settings: Settings,
  locale: SupportedLocale,
  effectiveTargetFolder: string | null,
  onSettingsApplied: (patch: SettingsPatch) => void,
): HTMLElement {
  const saver = new FieldSaver();
  const panel = element("div", "form-grid");

  const format = element("select");
  format.id = "transcription-format";
  const formats: Array<[string, string]> = [
    ["txt", localise(locale, "plainText")],
    ["md", localise(locale, "markdown")],
  ];
  formats
    .toSorted((left, right) => left[1].localeCompare(right[1], locale))
    .forEach(([value, label]) => {
      const option = element("option", undefined, label);
      option.value = value;
      format.append(option);
    });
  format.value = settings.transcriptionFormat;

  const formatField = labelledField(localise(locale, "transcriptionFormat"), format);
  bindSave(
    formatField,
    format,
    "transcriptionFormat",
    saver,
    (value) => ({
      field: "transcriptionFormat",
      value: value as TranscriptionFormat,
    }),
    onSettingsApplied,
    locale,
  );
  panel.append(formatField);

  const template = element("input");
  template.type = "text";
  template.value = settings.filenameTemplate;
  template.spellcheck = false;
  template.autocomplete = "off";
  const autocomplete = element("div", "autocomplete");
  autocomplete.append(template);
  const templateField = labelledField(
    localise(locale, "filenameTemplate"),
    autocomplete,
    localise(locale, "filenameHelp"),
  );
  const templateIssues = element("p", "field-error");
  const preview = element("div", "preview");
  const previewLabel = element("strong", undefined, localise(locale, "preview"));
  preview.append(previewLabel, element("br"), element("code"));
  const feedback = element("p", "saved-indicator");
  feedback.setAttribute("role", "status");
  feedback.setAttribute("aria-live", "polite");
  templateField.append(templateIssues, preview, feedback);
  const completion = new FilenameAutocomplete(
    template,
    templateIssues,
    preview.querySelector("code") as HTMLElement,
    (validTemplate) => {
      return saver
        .save(
          "filenameTemplate",
          { field: "filenameTemplate", value: validTemplate },
          renderFeedback(feedback, locale, () => template.dispatchEvent(new Event("input"))),
        )
        .then((saved) => {
          if (saved) onSettingsApplied({ field: "filenameTemplate", value: validTemplate });
          return saved;
        });
    },
    locale,
  );
  autocomplete.append(completion.list);
  completion.mount();
  panel.append(templateField);

  const variables = element("div", "preview");
  variables.append(element("strong", undefined, localise(locale, "filenameVariables")));
  const variableList = element("ul");
  const variableDescriptions: Array<[string, MessageKey]> = [
    ["date", "variableDate"],
    ["time", "variableTime"],
    ["datetime", "variableDatetime"],
    ["language", "variableLanguage"],
    ["timestamp", "variableTimestamp"],
    ["uuid", "variableUuid"],
  ];
  variableDescriptions
    .toSorted(([left], [right]) => left.localeCompare(right, locale))
    .forEach(([variable, key]) => {
      variableList.append(element("li", undefined, `{${variable}} — ${localise(locale, key)}`));
    });
  variables.append(variableList, element("p", "muted", localise(locale, "collisionNotice")));
  panel.append(variables);

  const target = element("div", "field");
  target.append(element("strong", "field-label", localise(locale, "targetFolder")));
  const targetPath = element("code", undefined, effectiveTargetFolder ?? "");
  target.append(targetPath);
  const targetActions = element("div", "field-row");
  const choose = button(localise(locale, "chooseFolder"), "secondary");
  choose.addEventListener("click", () => void selectTargetFolder());
  targetActions.append(choose);
  const defaultTarget = button(localise(locale, "defaultFolder"), "secondary");
  const targetFeedback = element("p", "saved-indicator");
  defaultTarget.addEventListener("click", () => {
    void saver
      .save(
        "restoreDefaultTarget",
        { field: "restoreDefaultTarget", value: true },
        renderFeedback(targetFeedback, locale, () =>
          defaultTarget.dispatchEvent(new Event("click")),
        ),
      )
      .then((saved) => {
        if (saved) onSettingsApplied({ field: "restoreDefaultTarget", value: true });
      });
  });
  targetActions.append(defaultTarget);
  target.append(
    targetActions,
    element("p", "field-help", localise(locale, "defaultFolderHelp")),
    element("p", "field-help", localise(locale, "syncFolderNotice")),
    targetFeedback,
  );
  panel.append(target);

  panel.append(
    checkboxField(
      "saveAudio",
      settings.saveAudio,
      "saveAudio",
      "saveAudioHelp",
      locale,
      saver,
      onSettingsApplied,
    ),
    checkboxField(
      "notifyOnCompletion",
      settings.notifyOnCompletion,
      "notify",
      undefined,
      locale,
      saver,
      onSettingsApplied,
    ),
  );

  const language = element("select");
  language.id = "app-language";
  addOptions(
    language,
    [
      ["auto", localise(locale, "automatic")],
      ["en-US", "English (United States)"],
      ["fi-FI", "Suomi"],
      ["fr-FR", "Français"],
      ["pt-BR", "Português (Brasil)"],
    ],
    locale,
  );
  language.value = settings.appLanguage;
  const languageField = labelledField(
    localise(locale, "appLanguage"),
    language,
    localise(locale, "languageHelp"),
  );
  bindSave(
    languageField,
    language,
    "appLanguage",
    saver,
    (value) => ({
      field: "appLanguage",
      value: value as AppLanguage,
    }),
    onSettingsApplied,
    locale,
  );
  panel.append(languageField);

  const theme = element("select");
  theme.id = "theme";
  addOptions(
    theme,
    [
      ["os", localise(locale, "themeOs")],
      ["light", localise(locale, "themeLight")],
      ["dark", localise(locale, "themeDark")],
    ],
    locale,
  );
  theme.value = settings.theme;
  const themeField = labelledField(localise(locale, "theme"), theme);
  bindSave(
    themeField,
    theme,
    "theme",
    saver,
    (value) => ({
      field: "theme",
      value: value as Theme,
    }),
    onSettingsApplied,
    locale,
  );
  panel.append(themeField);

  return panel;
}

function addOptions(
  select: HTMLSelectElement,
  options: Array<[string, string]>,
  locale: SupportedLocale,
): void {
  for (const [value, label] of options.toSorted((left, right) =>
    left[1].localeCompare(right[1], locale),
  )) {
    const option = element("option", undefined, label);
    option.value = value;
    select.append(option);
  }
}

function checkboxField(
  field: "saveAudio" | "notifyOnCompletion",
  checked: boolean,
  labelKey: "saveAudio" | "notify",
  helpKey: "saveAudioHelp" | undefined,
  locale: SupportedLocale,
  saver: FieldSaver,
  onSettingsApplied: (patch: SettingsPatch) => void,
): HTMLElement {
  const input = element("input");
  input.type = "checkbox";
  input.checked = checked;
  const wrapper = element("div", "field");
  const row = element("div", "field-row");
  input.id = field;
  const label = element("label", "field-label", localise(locale, labelKey));
  label.htmlFor = input.id;
  row.append(input, label);
  wrapper.append(row);
  if (helpKey) wrapper.append(element("p", "field-help", localise(locale, helpKey)));
  const feedback = element("p", "saved-indicator");
  wrapper.append(feedback);
  input.addEventListener("change", () => {
    const patch =
      field === "saveAudio"
        ? ({ field, value: input.checked } as const)
        : ({ field, value: input.checked } as const);
    void saver
      .save(
        field,
        patch,
        renderFeedback(feedback, locale, () => input.dispatchEvent(new Event("change"))),
      )
      .then((saved) => {
        if (saved) onSettingsApplied(patch);
      });
  });
  return wrapper;
}

function bindSave(
  field: HTMLElement,
  control: HTMLInputElement | HTMLSelectElement,
  patchField: PatchField,
  saver: FieldSaver,
  createPatch: (value: string) => SettingsPatch,
  onSettingsApplied: (patch: SettingsPatch) => void,
  locale: SupportedLocale,
): void {
  const feedback = element("p", "saved-indicator");
  feedback.setAttribute("role", "status");
  field.append(feedback);
  control.addEventListener("change", () => {
    const patch = createPatch(control.value);
    void saver
      .save(
        patchField,
        patch,
        renderFeedback(feedback, locale, () => control.dispatchEvent(new Event("change"))),
      )
      .then((saved) => {
        if (saved) onSettingsApplied(patch);
      });
  });
}

function renderFeedback(
  target: HTMLElement,
  locale: SupportedLocale,
  retryAction: () => void = () => undefined,
): (value: SaveFeedback) => void {
  let timer: number | undefined;
  return (value) => {
    if (timer !== undefined) window.clearTimeout(timer);
    if (value.kind === "saving") {
      target.textContent = localise(locale, "saving");
    } else if (value.kind === "saved") {
      target.textContent = `✓ ${localise(locale, "saved")}`;
      timer = window.setTimeout(() => {
        target.textContent = "";
      }, 3000);
    } else {
      target.textContent = errorMessage(locale, value.message);
      const retry = button(localise(locale, "retry"), "secondary");
      retry.addEventListener("click", retryAction);
      target.append(element("span", undefined, " "), retry);
    }
  };
}
