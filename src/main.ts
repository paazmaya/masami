import "./styles/base.css";
import "./styles/themes.css";
import "./styles/settings.css";

import { createSettingsWindow } from "./components/settings";

const root = document.querySelector<HTMLDivElement>("#app");
if (!root) {
  throw new Error("Application root is missing");
}

void createSettingsWindow(root).finally(() => {
  root.setAttribute("aria-busy", "false");
});
