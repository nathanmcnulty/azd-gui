import type { CatalogEntry, WizardValues } from "./types";
import { validateField } from "./wizard";

export function catalogPin(entry: CatalogEntry): string {
  return JSON.stringify([entry.id, entry.repository, entry.commit, entry.subdirectory ?? "", entry.manifestSha256 ?? null]);
}

export interface SharedWorkspace {
  id: string;
  location: string;
}

const workspaceResourceId = /^\/subscriptions\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\/resourceGroups\/[\w.()-]{1,90}\/providers\/Microsoft\.OperationalInsights\/workspaces\/[a-z0-9][a-z0-9-]{2,61}[a-z0-9]$/i;
const azureRegion = /^[a-z0-9]{1,64}$/i;

export function workspaceInputErrors(workspace: SharedWorkspace) {
  return {
    id: Boolean(workspace.id.trim()) && !workspaceResourceId.test(workspace.id.trim()),
    location: Boolean(workspace.location.trim()) && !azureRegion.test(workspace.location.trim())
  };
}

export function workspaceSubscription(id: string): string | undefined {
  return workspaceResourceId.exec(id.trim())?.[1].toLowerCase();
}

export type WorkspaceFields = { id: string; location: string };

function sharedWorkspaceFields(
  entry: CatalogEntry, values: WizardValues, workspace: SharedWorkspace, editedFields: ReadonlySet<string>
): WorkspaceFields[] {
  const id = workspace.id.trim();
  const location = workspace.location.trim().toLowerCase();
  const subscription = workspaceSubscription(id);
  if (!subscription || subscription !== String(values.subscriptionId ?? "").trim().toLowerCase() || !azureRegion.test(location)) return [];

  const fields = (entry.manifest?.configuration.groups.flatMap((group) => group.fields) ?? []).filter(
    (field) => !field.sensitive && !field.optionsProvider && !field.lookup && !editedFields.has(field.id)
      && (values[field.id] == null || values[field.id] === "")
  );
  const pairs: WorkspaceFields[] = [];
  for (const idField of fields) {
    const name = idField.environmentVariable.toUpperCase();
    if (idField.type !== "text" || !/(?:^|_)WORKSPACE_RESOURCE_ID$/.test(name) || validateField(idField, id)) continue;
    const locationField = fields.find((field) => field.environmentVariable.toUpperCase() === name.replace(/RESOURCE_ID$/, "LOCATION"));
    if (!locationField || !["location", "text"].includes(locationField.type) || validateField(locationField, location)) continue;
    pairs.push({ id: idField.id, location: locationField.id });
  }
  return pairs;
}

export function syncSharedWorkspace(
  entry: CatalogEntry,
  values: WizardValues,
  workspace: SharedWorkspace,
  applied: WorkspaceFields[],
  edited: ReadonlySet<string>,
  changedField?: string
): { values: WizardValues; applied: WorkspaceFields[] } {
  const next = { ...values };
  const subscription = workspaceSubscription(workspace.id);
  const matchesSubscription = subscription === String(values.subscriptionId ?? "").trim().toLowerCase();
  const retained = applied.filter((pair) => {
    if (matchesSubscription && !edited.has(pair.id) && !edited.has(pair.location)) return true;
    if (changedField !== pair.id) delete next[pair.id];
    if (changedField !== pair.location) delete next[pair.location];
    return false;
  });
  const added = sharedWorkspaceFields(entry, next, workspace, edited);
  for (const pair of added) {
    next[pair.id] = workspace.id.trim();
    next[pair.location] = workspace.location.trim().toLowerCase();
  }
  return { values: next, applied: [...retained, ...added] };
}
