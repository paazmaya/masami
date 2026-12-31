import { element } from "./dom";
import { inspectFilenameTemplate } from "../services/tauri";
import { localise, type SupportedLocale } from "../services/localisation";
import type { TemplateInspection } from "../services/tauri";

export class FilenameAutocomplete {
  private sequence = 0;
  private timer: number | undefined;
  private activeIndex = -1;
  private suggestions: string[] = [];
  private dismissedFor = "";
  private lastValidDraft: string;
  readonly list: HTMLUListElement;

  constructor(
    readonly input: HTMLInputElement,
    readonly issues: HTMLElement,
    readonly preview: HTMLElement,
    readonly onValidIdle: (template: string) => Promise<boolean>,
    readonly locale: SupportedLocale,
  ) {
    this.lastValidDraft = input.value;
    this.list = element("ul", "suggestions");
    this.list.id = "filename-suggestions";
    this.list.role = "listbox";
    this.list.hidden = true;
    input.setAttribute("aria-autocomplete", "list");
    input.setAttribute("aria-controls", this.list.id);
    input.setAttribute("aria-expanded", "false");

    input.addEventListener("input", () => this.schedule(true));
    input.addEventListener("click", () => this.schedule(true));
    input.addEventListener("keyup", (event) => {
      if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
        this.schedule(true);
      }
    });
    input.addEventListener("keydown", (event) => this.onKeyDown(event));
    input.addEventListener("blur", () => {
      this.close();
    });
    this.list.addEventListener("mousedown", (event) => event.preventDefault());
    this.list.addEventListener("click", (event) => {
      const target = event.target;
      if (!(target instanceof HTMLLIElement)) return;
      const index = Number(target.dataset.index);
      if (Number.isInteger(index)) this.choose(index);
    });
  }

  mount(): void {
    this.inspect(false);
  }

  private schedule(show: boolean): void {
    if (this.timer !== undefined) window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.inspect(show), 120);
  }

  private async inspect(show: boolean): Promise<void> {
    const sequence = ++this.sequence;
    const draft = this.input.value;
    const caret = this.input.selectionStart ?? draft.length;
    try {
      const result = await inspectFilenameTemplate(draft, caret);
      if (
        !canApplyTemplateInspection(
          sequence,
          this.sequence,
          draft,
          this.input.value,
          caret,
          this.input.selectionStart ?? draft.length,
        )
      ) {
        return;
      }

      this.render(result, show, draft, caret);
    } catch (error) {
      if (sequence !== this.sequence) return;
      this.issues.textContent = error instanceof Error ? error.message : String(error);
      this.input.setAttribute("aria-invalid", "true");
    }
  }

  private render(result: TemplateInspection, show: boolean, draft: string, caret: number): void {
    this.issues.replaceChildren();
    this.input.setAttribute("aria-invalid", String(result.issues.length > 0));
    if (result.issues.length > 0) {
      this.issues.textContent = result.issues
        .map((issue) => issue.variableId ?? issue.code)
        .join("; ");
      this.issues.textContent += ` — ${localise(this.locale, "invalidDraft")}`;
    } else {
      this.preview.textContent = result.preview ?? "";
      if (draft !== this.lastValidDraft) {
        const previous = this.lastValidDraft;
        this.lastValidDraft = draft;
        void this.onValidIdle(draft).then((saved) => {
          if (!saved && this.lastValidDraft === draft) {
            this.lastValidDraft = previous;
          }
        });
      }
    }
    if (result.issues.length > 0) this.preview.textContent = "";

    const key = `${draft}:${caret}`;
    const completion = result.completion;
    if (
      completion &&
      show !== false &&
      this.dismissedFor !== key &&
      completion.suggestions.length > 0
    ) {
      this.suggestions = completion.suggestions;
      this.activeIndex = 0;
      this.open();
    } else if (completion && show !== false && this.dismissedFor !== key) {
      this.close();
    } else if (show !== false) {
      this.close();
    }

    if (!show && this.list.hidden === false) {
      this.close();
    }
  }

  private onKeyDown(event: KeyboardEvent): void {
    if (event.key === "Escape") {
      this.dismissedFor = `${this.input.value}:${this.input.selectionStart ?? 0}`;
      this.close();
      return;
    }
    if (event.key === "Tab") {
      this.close();
      return;
    }
    if (this.list.hidden && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      this.schedule(true);
      return;
    }
    if (this.suggestions.length === 0 || this.list.hidden) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      this.activeIndex = (this.activeIndex + 1) % this.suggestions.length;
      this.open();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      this.activeIndex = (this.activeIndex - 1 + this.suggestions.length) % this.suggestions.length;
      this.open();
    } else if (event.key === "Enter") {
      event.preventDefault();
      this.choose(this.activeIndex);
    }
  }

  private open(): void {
    this.list.replaceChildren();
    this.suggestions.forEach((suggestion, index) => {
      const item = element("li", undefined, `{${suggestion}}`);
      item.id = `filename-option-${suggestion}`;
      item.role = "option";
      item.dataset.index = String(index);
      item.setAttribute("aria-selected", String(index === this.activeIndex));
      this.list.append(item);
    });
    this.list.hidden = false;
    this.input.setAttribute("aria-expanded", "true");
    const active = this.list.children.item(this.activeIndex);
    if (active instanceof HTMLElement) {
      this.input.setAttribute("aria-activedescendant", active.id);
    }
  }

  private close(): void {
    this.list.hidden = true;
    this.input.setAttribute("aria-expanded", "false");
    this.input.removeAttribute("aria-activedescendant");
  }

  private async choose(index: number): Promise<void> {
    const selected = this.suggestions[index];
    if (!selected) return;
    const draft = this.input.value;
    const caret = this.input.selectionStart ?? draft.length;
    const inspection = await inspectFilenameTemplate(draft, caret);
    if (!inspection.completion || selected !== this.suggestions[index]) return;
    const start = inspection.completion.replaceStartUtf16;
    const end = inspection.completion.replaceEndUtf16;
    const inserted = `{${selected}}`;
    this.input.value = draft.slice(0, start) + inserted + draft.slice(end);
    const nextCaret = start + inserted.length;
    this.input.setSelectionRange(nextCaret, nextCaret);
    this.close();
    this.schedule(false);
    this.input.focus();
  }
}

export function canApplyTemplateInspection(
  responseSequence: number,
  currentSequence: number,
  requestDraft: string,
  currentDraft: string,
  requestCaret: number,
  currentCaret: number,
): boolean {
  return (
    responseSequence === currentSequence &&
    requestDraft === currentDraft &&
    requestCaret === currentCaret
  );
}
