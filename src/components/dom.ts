export function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

export function labelledField(
  labelText: string,
  control: HTMLElement,
  helpText?: string,
): HTMLDivElement {
  const wrapper = element("div", "field");
  const label = element("label", "field-label", labelText);
  if (!control.id) control.id = `field-${crypto.randomUUID()}`;
  label.htmlFor = control.id;
  wrapper.append(label, control);
  if (helpText) {
    wrapper.append(element("p", "field-help", helpText));
  }
  return wrapper;
}

export function button(
  text: string,
  className: "primary" | "secondary" | "danger",
): HTMLButtonElement {
  const node = element("button", className, text);
  node.type = "button";
  return node;
}
