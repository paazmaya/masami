import { updateSettings } from "./tauri";
import type { SettingsPatch } from "../types/settings";

export type SaveFeedback =
  | { kind: "saving" }
  | { kind: "saved" }
  | { kind: "failed"; message: string };

export class FieldSaver {
  readonly revisions = new Map<string, number>();

  async save(
    field: SettingsPatch["field"],
    patch: SettingsPatch,
    feedback: (value: SaveFeedback) => void,
  ): Promise<boolean> {
    const revision = (this.revisions.get(field) ?? 0) + 1;
    this.revisions.set(field, revision);
    feedback({ kind: "saving" });
    try {
      await updateSettings(patch);
      if (this.revisions.get(field) === revision) {
        feedback({ kind: "saved" });
      }
      return true;
    } catch (error) {
      if (this.revisions.get(field) === revision) {
        feedback({
          kind: "failed",
          message:
            typeof error === "object" &&
            error !== null &&
            "code" in error &&
            typeof error.code === "string"
              ? error.code
              : error instanceof Error
                ? error.message
                : String(error),
        });
      }
      return false;
    }
  }
}
