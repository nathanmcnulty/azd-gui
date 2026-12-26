import type { CatalogEntry, WizardValues } from "./types";
import { validateField } from "./wizard";

export function catalogPin(entry: CatalogEntry): string {
  return JSON.stringify([entry.id, entry.repository, entry.commit, entry.subdirectory ?? "", entry.manifestSha256 ?? null]);
}

export interface SharedWorkspace {
  id: string;
  location: string;
}

const workspaceResourceId = /^\/subscriptions\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\/resourceGroups\/[\w.()-]{1,90}\/providers\/Microsoft\.OperationalInsights\/workspaces\/[a-z0-9][a-z0-9-]{2,61}[a-z0-9]$/i;
const azureRegion = /^[a-z0-9]{1,64}$/i;

export function workspaceInputErrors(workspace: SharedWorkspace) {
  return {
    id: Boolean(workspace.id.trim()) && !workspaceResourceId.test(workspace.id.trim()),
    location: Boolean(workspace.location.trim()) && !azureRegion.test(workspace.location.trim())
  };
}

export function withSharedWorkspace(entry: CatalogEntry, values: WizardValues, workspace: SharedWorkspace): WizardValues {
  const next = { ...values };
  const errors = workspaceInputErrors(workspace);
  for (const group of entry.manifest?.configuration.groups ?? []) {
    for (const field of group.fields) {
      if (field.sensitive || field.optionsProvider || field.lookup || (values[field.id] != null && values[field.id] !== "")) continue;
      const name = field.environmentVariable.toUpperCase();
      const candidate = field.type === "text" && /(?:^|_)WORKSPACE_RESOURCE_ID$/.test(name) && !errors.id
        ? workspace.id.trim()
        : (field.type === "location" || field.type === "text") && /(?:^|_)WORKSPACE_LOCATION$/.test(name) && !errors.location
          ? workspace.location.trim().toLowerCase()
          : "";
      if (candidate && !validateField(field, candidate)) next[field.id] = candidate;
    }
  }
  return next;
}
