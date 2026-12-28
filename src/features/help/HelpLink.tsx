export function openHelpSection(topic: string) {
  window.dispatchEvent(
    new CustomEvent("workbench:help", { detail: { topic } }),
  );
}

export function HelpLink({
  topic,
  onHelp,
  children = "使用帮助",
}: {
  topic: string;
  onHelp?: (topic: string) => void;
  children?: import("react").ReactNode;
}) {
  return (
    <button
      type="button"
      className="help-link"
      onClick={() => (onHelp || openHelpSection)(topic)}
    >
      {children}
    </button>
  );
}
