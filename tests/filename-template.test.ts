import { describe, expect, it } from "vitest";
import { canApplyTemplateInspection } from "../src/components/filename-autocomplete";

describe("filename template response reconciliation", () => {
  it("rejects a response after a newer input sequence", () => {
    expect(canApplyTemplateInspection(2, 3, "draft", "draft", 4, 4)).toBe(false);
  });

  it("rejects a response when the draft or caret changes", () => {
    expect(canApplyTemplateInspection(3, 3, "draft", "new", 4, 4)).toBe(false);
    expect(canApplyTemplateInspection(3, 3, "draft", "draft", 4, 5)).toBe(false);
  });

  it("accepts only the current response", () => {
    expect(canApplyTemplateInspection(3, 3, "draft", "draft", 4, 4)).toBe(true);
  });
});
