import { describe, expect, it } from "vitest";
import enUS from "../src/locales/en-US.json";
import fiFI from "../src/locales/fi-FI.json";
import frFR from "../src/locales/fr-FR.json";
import ptBR from "../src/locales/pt-BR.json";
import { localise, resolveLocale } from "../src/services/localisation";

describe("localisation", () => {
  it("keeps every supported locale complete with the source dictionary", () => {
    const sourceKeys = Object.keys(enUS).toSorted();
    for (const dictionary of [fiFI, frFR, ptBR]) {
      expect(Object.keys(dictionary).toSorted()).toEqual(sourceKeys);
    }
  });

  it("uses the first supported operating-system preference and falls back", () => {
    expect(resolveLocale("auto", ["sv-SE", "fi-FI", "en-US"])).toBe("fi-FI");
    expect(resolveLocale("auto", ["sv-SE"])).toBe("en-US");
    expect(resolveLocale("fr-FR", ["fi-FI"])).toBe("fr-FR");
  });

  it("returns source wording through the typed lookup", () => {
    expect(localise("pt-BR", "tabSpeech")).toBe("Voz/Modelos");
  });
});
