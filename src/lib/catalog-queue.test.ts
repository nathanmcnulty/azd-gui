import { expect, it } from "vitest";
import { catalogPin, syncSharedWorkspace, workspaceInputErrors } from "./catalog-queue";
import { mockBootstrap } from "./mock-data";
import type { ConfigurationField } from "./types";

const subscriptionId = "11111111-1111-1111-1111-111111111111";
const differentSubscription = "22222222-2222-2222-2222-222222222222";
const id = `/subscriptions/${subscriptionId}/resourceGroups/ops/providers/Microsoft.OperationalInsights/workspaces/shared`;
const workspace = { id, location: "westus2" };
const source = mockBootstrap.catalog.entries[0];
const field = (id: string, environmentVariable: string, overrides: Partial<ConfigurationField> = {}): ConfigurationField =>
  ({ id, environmentVariable, label: id, type: "text", ...overrides });
const entry = { ...source, manifest: {
  ...source.manifest!,
  configuration: { groups: [{ id: "workspace", title: "Workspace", fields: [
    field("workspace", "AZD_PIM_SENTINEL_WORKSPACE_RESOURCE_ID"),
    field("workspaceLocation", "AZD_PIM_SENTINEL_WORKSPACE_LOCATION", { type: "location" }),
    field("loneId", "ANOTHER_WORKSPACE_RESOURCE_ID"),
    field("restrictedId", "SECRET_WORKSPACE_RESOURCE_ID", { sensitive: true }),
    field("restrictedLocation", "SECRET_WORKSPACE_LOCATION", { type: "location" }),
    field("region", "AZURE_LOCATION", { type: "location" }),
    field("specificLocation", "SPECIFIC_WORKSPACE_LOCATION", { pattern: "^eastus$" }),
    field("specificId", "SPECIFIC_WORKSPACE_RESOURCE_ID"),
  ] }] }
} };

it("applies only complete, validated workspace pairs in the selected subscription", () => {
  const values = { subscriptionId, location: "eastus" };
  const applied = syncSharedWorkspace(entry, values, workspace, [], new Set());
  expect(applied.values).toEqual({ ...values, workspace: id, workspaceLocation: "westus2" });
  expect(syncSharedWorkspace(entry, {}, workspace, [], new Set()).values).toEqual({});
  expect(syncSharedWorkspace(entry, values, { ...workspace, location: "" }, [], new Set()).values).toEqual(values);
  expect(workspaceInputErrors({ id: "workspace secret", location: "West US 2" })).toEqual({ id: true, location: true });
  expect(catalogPin(entry)).not.toEqual(catalogPin({ ...entry, commit: "a".repeat(40) }));
});

it("keeps draft fields intact and clears previously applied values as a pair when scope changes", () => {
  for (const saved of [
    { subscriptionId, workspace: id.replace("shared", "saved") },
    { subscriptionId, workspaceLocation: "eastus" },
    { subscriptionId: differentSubscription },
  ]) {
    expect(syncSharedWorkspace(entry, saved, workspace, [], new Set()).values).toEqual(saved);
  }
  const seeded = syncSharedWorkspace(entry, { subscriptionId }, workspace, [], new Set());
  const changed = { ...seeded.values, subscriptionId: differentSubscription };
  expect(syncSharedWorkspace(entry, changed, workspace, seeded.applied, new Set()).values).toEqual({
    subscriptionId: differentSubscription
  });
  const edited = { ...seeded.values, workspace: id.replace("shared", "other") };
  expect(syncSharedWorkspace(entry, edited, workspace, seeded.applied, new Set(["workspace"]), "workspace").values).toEqual({
    subscriptionId, workspace: edited.workspace
  });
  const editedLocation = { ...seeded.values, workspaceLocation: "eastus" };
  expect(syncSharedWorkspace(entry, editedLocation, workspace, seeded.applied, new Set(["workspaceLocation"]), "workspaceLocation").values).toEqual({
    subscriptionId, workspaceLocation: "eastus"
  });
});

it.each(["auth-notifications", "device-notifications"])("keeps %s standalone until a same-region workspace is selected", (id) => {
  const notification = mockBootstrap.catalog.entries.find(entry => entry.id === id)!;
  const values = { subscriptionId, location: "westus2" };
  expect(syncSharedWorkspace(notification, values, { id: "", location: "" }, [], new Set()).values).toEqual(values);
  const applied = syncSharedWorkspace(notification, values, workspace, [], new Set());
  expect(applied.values).toEqual({ ...values, workspaceId: workspace.id, workspaceLocation: workspace.location });
  const relocated = { ...applied.values, location: "eastus" };
  expect(syncSharedWorkspace(notification, relocated, workspace, applied.applied, new Set()).values)
    .toEqual({ subscriptionId, location: "eastus" });
});
