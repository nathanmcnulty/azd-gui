import { expect, it } from "vitest";
import { catalogPin, withSharedWorkspace, workspaceInputErrors } from "./catalog-queue";
import { mockBootstrap } from "./mock-data";
import type { ConfigurationField } from "./types";

const id = "/subscriptions/11111111-1111-1111-1111-111111111111/resourceGroups/ops/providers/Microsoft.OperationalInsights/workspaces/shared";
const location = "westus2";
const source = mockBootstrap.catalog.entries[0];

it("uses only matching, valid, nonsensitive workspace fields and preserves existing values", () => {
  const field = (id: string, environmentVariable: string, overrides: Partial<ConfigurationField> = {}): ConfigurationField =>
    ({ id, environmentVariable, label: id, type: "text", ...overrides });
  const entry = { ...source, manifest: {
    ...source.manifest!,
    configuration: { groups: [{ id: "workspace", title: "Workspace", fields: [
      field("workspace", "AZD_PIM_SENTINEL_WORKSPACE_RESOURCE_ID"),
      field("locationChoice", "AZD_PIM_SENTINEL_WORKSPACE_LOCATION", { type: "location" }),
      field("custom", "ANOTHER_WORKSPACE_RESOURCE_ID"),
      field("secret", "SECRET_WORKSPACE_RESOURCE_ID", { sensitive: true }),
      field("region", "AZURE_LOCATION", { type: "location" }),
      field("specific", "SPECIFIC_WORKSPACE_LOCATION", { pattern: "^eastus$" })
    ] }] }
  } };
  expect(withSharedWorkspace(entry, { custom: "my saved value", location: "eastus" }, { id, location })).toEqual({
    workspace: id, locationChoice: location, custom: "my saved value", location: "eastus"
  });
  expect(workspaceInputErrors({ id: "workspace secret", location: "West US 2" })).toEqual({ id: true, location: true });
  expect(catalogPin(entry)).not.toEqual(catalogPin({ ...entry, commit: "a".repeat(40) }));
});
