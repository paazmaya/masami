import { describe, expect, it } from "vitest";
import { languageName } from "../src/services/localisation";

describe("speech language display", () => {
  it("localises catalog labels without changing stable recognition IDs", () => {
    expect(languageName("fi", "pt-BR", "Finnish")).toBe("finlandês");
    expect(languageName("not-a-language", "en-US", "Fallback")).toBe("Fallback");
  });
});
