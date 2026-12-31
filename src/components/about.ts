import { button, element } from "./dom";
import { localise, type SupportedLocale } from "../services/localisation";
import { openAboutLink, type AppInfo } from "../services/tauri";
import appLicense from "../notices/MIT.txt?raw";
import tinyAsrLicense from "../notices/TinyASR-Apache-2.0.txt?raw";
import tinyAsrAttribution from "../notices/TinyASR-attribution.md?raw";
import sileroLicense from "../notices/Silero-VAD-MIT.txt?raw";
import trainingAttribution from "../notices/YODAS-v3-attribution.md?raw";
import thirdParty from "../notices/THIRD-PARTY-NOTICES.txt?raw";

export function renderAbout(info: AppInfo, locale: SupportedLocale): HTMLElement {
  const root = element("div", "form-grid");
  const illustration = element("img", "about-illustration");
  illustration.src = "/images/masami-wide.png";
  illustration.alt = "masami recording a transcript outdoors in Nara";
  illustration.width = 1536;
  illustration.height = 1024;
  illustration.decoding = "async";
  const heading = element("h1", "panel-heading", localise(locale, "about"));
  root.append(
    illustration,
    heading,
    element("p", undefined, `${info.name} ${info.version}`),
    element("p", undefined, info.description),
    element("h2", undefined, localise(locale, "licences")),
    element("p", undefined, localise(locale, "appLicence")),
    element("p", undefined, `${localise(locale, "tinyAsrLicence")} ${info.tinyAsrRevision}`),
    element("p", undefined, localise(locale, "sileroNotice")),
    element("p", "muted", localise(locale, "offlineNotices")),
  );
  const links = element("div", "about-links");
  info.links.forEach((link) => {
    const labels = {
      project: localise(locale, "projectRepository"),
      tinyasr: localise(locale, "tinyAsrRepository"),
      models: localise(locale, "modelRepository"),
    } as const;
    const open = button(labels[link.id as keyof typeof labels] ?? link.label, "secondary");
    open.addEventListener("click", () => void openAboutLink(link.id));
    links.append(open);
  });
  root.append(links);
  const notices = element("div");
  const noticeEntries: Array<[string, string]> = [
    ["masami · MIT", appLicense],
    ["TinyASR · Apache-2.0", tinyAsrLicense],
    ["TinyASR attribution", tinyAsrAttribution],
    ["Silero VAD · MIT", sileroLicense],
    ["YODAS v3 · CC BY 3.0", trainingAttribution],
    ["Third-party notices", thirdParty],
  ];
  noticeEntries
    .toSorted(([left], [right]) => left.localeCompare(right, locale))
    .forEach(([title, contents]) => {
      const details = element("details");
      details.append(
        element("summary", undefined, title),
        element("pre", "offline-notice", contents),
      );
      notices.append(details);
    });
  root.append(notices);
  return root;
}
