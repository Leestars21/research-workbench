export type NavigationLocation = {
  section: string; activity: string; active: string; page: number;
  collection: string; project: string; settingsCategory: string; helpTopic: string;
  summaryTarget: unknown; summaryFocusId: string;
  summaryView?: "manage" | "generate" | "results"; summaryContinueRunId?: string;
};
export function navigationLocationKey(location: NavigationLocation): string {
  return JSON.stringify([location.section, location.activity,
    location.section === "workspace" ? location.active : "",
    location.activity === "library" ? location.collection : "",
    location.activity === "projects" ? location.project : "",
    ["settings", "diagnostics"].includes(location.section) ? location.settingsCategory : "",
    location.section === "help" ? location.helpTopic : "",
    location.section === "summaries" ? [location.summaryTarget, location.summaryFocusId, location.summaryView, location.summaryContinueRunId] : ""]);
}
/** Own application history. PDF scrolling updates the location without adding a visit. */
export class NavigationHistory {
  locations: NavigationLocation[] = [];
  index = -1;
  observe(location: NavigationLocation) {
    if (this.index >= 0 && navigationLocationKey(this.locations[this.index]) === navigationLocationKey(location)) {
      this.locations[this.index] = { ...location }; return;
    }
    this.locations = [...this.locations.slice(0, this.index + 1), { ...location }].slice(-100);
    this.index = this.locations.length - 1;
  }
  target(direction: -1 | 1) { return this.locations[this.index + direction]; }
  commit(direction: -1 | 1) { if (this.target(direction)) this.index += direction; }
  discardTarget(direction: -1 | 1) {
    const target = this.index + direction;
    if (target < 0 || target >= this.locations.length) return;
    this.locations.splice(target, 1);
    if (target < this.index) this.index--;
  }
}
/** A gesture is handled on down only; mouseup/auxclick are suppressed separately. */
export function sideButtonDirection(button: number): -1 | 1 | undefined {
  return button === 3 ? -1 : button === 4 ? 1 : undefined;
}
