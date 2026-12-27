import type { CatalogEntry } from "./types";

export function cliPilotKind(id?: string | null): "pim" | "risk" | undefined {
  if (id === "pim-notifications-cli") return "pim";
  if (id === "risk-based-ca-cli") return "risk";
}

export function isCliPilot(entry?: CatalogEntry | null) {
  return entry?.source === "bundled" && Boolean(cliPilotKind(entry.id));
}
