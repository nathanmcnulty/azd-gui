import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App.svelte";
import * as bridge from "./lib/bridge";
import { mockBootstrap } from "./lib/mock-data";
import fixture from "./lib/fixtures/synthetic-options-v1.2.json";
import type { CatalogEntry, OptionsProviderView, ProjectEnvironmentValue, TemplateManifest } from "./lib/types";

const tenant = "f1000000-0000-4000-8000-000000000001";
const otherTenant = "f1000000-0000-4000-8000-000000000002";
const subscription = "33333333-3333-4333-8333-333333333333";
const option = { label: "Fixture operator", value: "f2000000-0000-4000-8000-000000000001" };
const ready: OptionsProviderView = { state: "ready", tenantId: tenant, options: [option] };

function setup() {
  const entry: CatalogEntry = {
    ...structuredClone(mockBootstrap.catalog.entries[0]), id: "synthetic-options-test", title: "Synthetic options test",
    trusted: true, source: "bundled", manifest: structuredClone(fixture) as TemplateManifest
  };
  const data = structuredClone(mockBootstrap);
  data.isNative = true;
  data.catalog.entries = [entry];
  data.projects = [{ ...data.projects[0], name: "Synthetic options project", templateId: entry.id, environment: "dev" }];
  vi.spyOn(bridge, "bootstrap").mockResolvedValue(data);
  vi.spyOn(bridge, "onOperationEvent").mockResolvedValue(() => {});
  vi.spyOn(bridge, "discoverAzureScope").mockRejectedValue(new Error("Use the fixture's manual target."));
  vi.spyOn(bridge, "getProjectTemplate").mockResolvedValue({ entry, digest: "synthetic-test-contract" });
  vi.spyOn(bridge, "listProjectEnvironments").mockResolvedValue([
    { name: "dev", dotEnvPath: "", hasLocal: true, hasRemote: false, isDefault: true }
  ]);
  const readOptions = vi.spyOn(bridge, "refreshOptionProvider");
  const saveDraft = vi.spyOn(bridge, "saveWizardDraft").mockResolvedValue(undefined);
  return { readOptions, saveDraft };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  window.localStorage.clear();
});

it("refreshes both providers in the saved project's environment editor using its saved tenant", async () => {
  const { readOptions } = setup();
  readOptions.mockResolvedValue(ready);
  const stored: ProjectEnvironmentValue[] = [
    { name: "AZURE_TENANT_ID", value: tenant, isSet: true, sensitive: false, declared: true, required: false },
    { name: "FIXTURE_PRIMARY_ROLE_ID", value: option.value, isSet: true, sensitive: false, declared: true, required: false },
    { name: "FIXTURE_ROLE_IDS", value: option.value, isSet: true, sensitive: false, declared: true, required: false }
  ];
  vi.spyOn(bridge, "getProjectEnvironmentValues").mockResolvedValue(stored);
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: /^Projects,/ }));
  await fireEvent.click(await screen.findByRole("button", { name: /Synthetic options project/ }));
  await fireEvent.click(await screen.findByRole("button", { name: "environments" }));

  const select = await screen.findByRole("group", { name: "Primary fixture role" });
  const multi = await screen.findByRole("group", { name: "Fixture role subset" });
  expect(readOptions).not.toHaveBeenCalled();
  await fireEvent.click(within(select).getByRole("button", { name: "Refresh options" }));
  await fireEvent.click(within(multi).getByRole("button", { name: "Refresh options" }));
  expect(readOptions.mock.calls).toEqual([
    [tenant, { id: "synthetic-role-definitions", parameters: { classification: "privileged" } }],
    [tenant, { id: "synthetic-role-definitions", parameters: { classification: "all" } }]
  ]);
  expect(await within(select).findByRole("radio", { name: option.label })).toBeChecked();
  expect(await within(multi).findByRole("checkbox", { name: option.label })).toBeChecked();
});

it("saves an empty selection under the new tenant and drops a late response from the old tenant", async () => {
  const { readOptions, saveDraft } = setup();
  vi.spyOn(bridge, "loadWizardDraft").mockResolvedValue({
    projectPath: "C:\\Deployments\\synthetic", environmentName: "dev", tenantId: tenant, subscriptionId: subscription,
    primaryRole: option.value, roleSubset: [option.value]
  });
  let resolveOld!: (view: OptionsProviderView) => void;
  readOptions.mockImplementation((requestedTenant) => requestedTenant === tenant
    ? new Promise((resolve) => { resolveOld = resolve; })
    : Promise.resolve({ state: "unavailable", tenantId: otherTenant, options: [] }));
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: /browse catalog/i }));
  await fireEvent.click(await screen.findByRole("button", { name: /configure deployment/i }));
  await screen.findByRole("status", { name: /saved wizard choices/i });
  async function next() {
    const button = screen.getByRole("button", { name: /^continue$/i });
    await waitFor(() => expect(button).toBeEnabled());
    await fireEvent.click(button);
  }
  await next();
  await next();
  await screen.findByPlaceholderText("Tenant ID");
  await next();
  const old = await screen.findByRole("group", { name: "Primary fixture role" });
  await fireEvent.click(within(old).getByRole("button", { name: "Refresh options" }));
  expect(await within(old).findByText(/reading the option catalog/i)).toBeInTheDocument();
  await fireEvent.click(screen.getByRole("button", { name: /^back$/i }));
  await fireEvent.input(screen.getByPlaceholderText("Tenant ID"), { target: { value: otherTenant } });
  await act(() => resolveOld(ready));
  await next();
  const current = await screen.findByRole("group", { name: "Primary fixture role" });
  await fireEvent.click(within(current).getByRole("button", { name: "Refresh options" }));
  expect(await within(current).findByText(/catalog is unavailable for this tenant/i)).toBeInTheDocument();
  expect(screen.queryByText(option.label)).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Clear selection" })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("button", { name: /close deployment/i }));
  await waitFor(() => expect(saveDraft).toHaveBeenCalled());
  const newTenantDrafts = saveDraft.mock.calls.map(([, values]) => values).filter((values) => values.tenantId === otherTenant);
  expect(newTenantDrafts.length).toBeGreaterThan(0);
  for (const values of newTenantDrafts) expect(values).toMatchObject({ primaryRole: "", roleSubset: [] });
});

it("discards unsaved provider IDs when the saved environment tenant changes and sorts manual IDs on save", async () => {
  const { readOptions } = setup();
  const second = "f2000000-0000-4000-8000-000000000002";
  readOptions.mockImplementation(async (requestedTenant) => requestedTenant === tenant
    ? ready : { state: "unavailable", tenantId: otherTenant, options: [] });
  const row = (name: string, value: string): ProjectEnvironmentValue =>
    ({ name, value, isSet: true, sensitive: false, declared: true, required: false });
  let stored = [
    row("AZURE_TENANT_ID", tenant),
    row("FIXTURE_PRIMARY_ROLE_ID", option.value),
    row("FIXTURE_ROLE_IDS", option.value)
  ];
  vi.spyOn(bridge, "getProjectEnvironmentValues").mockImplementation(async () => structuredClone(stored));
  const write = vi.spyOn(bridge, "setProjectEnvironmentValues").mockImplementation(async (_path, _environment, values) => {
    const changedTenant = values.find((item) => item.name === "AZURE_TENANT_ID");
    if (changedTenant) {
      stored = [row(changedTenant.name, changedTenant.value), row("FIXTURE_PRIMARY_ROLE_ID", ""), row("FIXTURE_ROLE_IDS", "")];
    } else {
      stored = stored.map((item) => {
        const submitted = values.find((value) => value.name === item.name);
        return submitted ? row(submitted.name, submitted.value) : item;
      });
    }
  });
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: /^Projects,/ }));
  await fireEvent.click(await screen.findByRole("button", { name: /Synthetic options project/ }));
  await fireEvent.click(await screen.findByRole("button", { name: "environments" }));

  let subset = await screen.findByRole("group", { name: "Fixture role subset" });
  await fireEvent.click(within(subset).getByRole("button", { name: "Enter IDs manually" }));
  await fireEvent.change(within(subset).getByRole("textbox"), { target: { value: second + "," + option.value } });
  expect(screen.getByRole("button", { name: "Save configuration" })).toBeEnabled();

  await fireEvent.input(screen.getByLabelText("Variable name"), { target: { value: "AZURE_TENANT_ID" } });
  await fireEvent.input(screen.getByLabelText("New value"), { target: { value: otherTenant } });
  await fireEvent.click(screen.getByRole("button", { name: "Set variable" }));
  subset = await screen.findByRole("group", { name: "Fixture role subset" });
  expect(within(subset).queryByRole("button", { name: "Clear selection" })).not.toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Save configuration" })).toBeDisabled();
  await fireEvent.click(within(subset).getByRole("button", { name: "Refresh options" }));
  expect(await within(subset).findByText(/catalog is unavailable for this tenant/i)).toBeInTheDocument();

  await fireEvent.click(within(subset).getByRole("button", { name: "Enter IDs manually" }));
  await fireEvent.change(within(subset).getByRole("textbox"), { target: { value: second + "," + option.value.toUpperCase() } });
  await fireEvent.click(screen.getByRole("button", { name: "Save configuration" }));
  await waitFor(() => expect(write).toHaveBeenCalledTimes(2));
  expect(write.mock.calls[1][2]).toEqual([{ name: "FIXTURE_ROLE_IDS", value: option.value + "," + second }]);
  expect(write.mock.calls[1][3]).toBe(otherTenant);
  expect(await screen.findByRole("button", { name: "Save configuration" })).toBeDisabled();
});
