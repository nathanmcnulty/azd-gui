import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App.svelte";
import * as bridge from "./lib/bridge";

afterEach(() => { cleanup(); vi.restoreAllMocks(); clearMocks(); vi.unstubAllGlobals(); window.localStorage.clear(); });

it("opens pinned catalog choices one at a time, pauses, then routes PIM to its planner", async () => {
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue MyWorkID" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue Selected-role PIM pilot" }));
  const queue = () => within(screen.getByRole("region", { name: "Catalog queue" }));
  const next = () => queue().getByRole("button", { name: "Configure next template" });
  expect(queue().getAllByRole("listitem").map((row) => row.textContent)).toEqual([
    expect.stringContaining("MyWorkID"), expect.stringContaining("Selected-role PIM pilot")
  ]);
  await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: "wrong" } });
  expect(next()).toBeDisabled();
  await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: "" } });
  await fireEvent.click(next());
  expect(await screen.findByRole("heading", { name: "Choose source" })).toBeVisible();
  expect(screen.queryByRole("button", { name: /Open existing project/ })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("button", { name: "Return to catalog queue" }));
  expect(queue().getAllByRole("listitem")).toHaveLength(2);
  await fireEvent.click(next());
  await fireEvent.click(screen.getByRole("button", { name: "Mark template done and return" }));
  expect(queue().getAllByRole("listitem")).toHaveLength(1);
  await fireEvent.click(next());
  expect(await screen.findByRole("heading", { name: "Selected-role PIM pilot" })).toBeVisible();
  await fireEvent.click(screen.getByRole("button", { name: "Return to catalog queue" }));
  await fireEvent.click(queue().getByRole("button", { name: "Remove Selected-role PIM pilot from queue" }));
  expect(screen.queryByRole("region", { name: "Catalog queue" })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue MyWorkID" }));
  await fireEvent.click(queue().getByRole("button", { name: "Clear queue" }));
  expect(screen.getByRole("checkbox", { name: "Queue MyWorkID" })).not.toBeChecked();
});

it("lists workspaces only on request and preserves manual input after a denied lookup", async () => {
  const subscription = "11111111-1111-1111-1111-111111111111";
  const other = "22222222-2222-2222-2222-222222222222";
  const resource = (scope: string) => `/subscriptions/${scope}/resourceGroups/ops/providers/Microsoft.OperationalInsights/workspaces/shared`;
  const request = vi.fn((command: string, _payload?: unknown) => {
    if (command !== "list_log_analytics_workspaces") throw new Error("Unexpected command");
    if (_payload && typeof _payload === "object" && "subscriptionId" in _payload && _payload.subscriptionId === other) {
      throw new Error("Access denied");
    }
    return [
      { id: resource(subscription), location: "westus2" },
      { id: resource(other), location: "eastus" },
    ];
  });
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue MyWorkID" }));
  vi.stubGlobal("isTauri", true);
  mockIPC(request);
  const queue = within(screen.getByRole("region", { name: "Catalog queue" }));
  const scope = queue.getByLabelText("Workspace discovery subscription ID");
  await fireEvent.input(scope, { target: { value: subscription } });
  expect(request).not.toHaveBeenCalled();
  await fireEvent.click(queue.getByRole("button", { name: "List workspaces" }));
  const picker = await queue.findByLabelText("Discovered Log Analytics workspace");
  expect(within(picker as HTMLElement).getAllByRole("option")).toHaveLength(2);
  await fireEvent.change(picker, { target: { value: resource(subscription) } });
  const workspaceId = queue.getByLabelText("Shared Log Analytics workspace resource ID");
  const location = queue.getByLabelText("Shared workspace location");
  expect(workspaceId).toHaveValue(resource(subscription));
  expect(location).toHaveValue("westus2");
  await fireEvent.input(scope, { target: { value: other } });
  expect(queue.queryByLabelText("Discovered Log Analytics workspace")).not.toBeInTheDocument();
  await fireEvent.click(queue.getByRole("button", { name: "List workspaces" }));
  expect(await queue.findByText(/Could not list workspaces/)).toBeVisible();
  expect(request.mock.calls).toEqual([
    ["list_log_analytics_workspaces", { subscriptionId: subscription }],
    ["list_log_analytics_workspaces", { subscriptionId: other }]
  ]);
  expect(workspaceId).toHaveValue(resource(subscription));
  expect(location).toHaveValue("westus2");
  await fireEvent.input(workspaceId, { target: { value: resource(other) } });
  expect(location).toHaveValue("");
  await fireEvent.input(location, { target: { value: "eastus" } });
  expect(location).toHaveValue("eastus");
});

it("prepares both shared-workspace pilots from the queue and keeps deployment in the admin CLI", async () => {
  const checkTools = bridge.checkRequirementPrerequisites;
  vi.spyOn(bridge, "checkRequirementPrerequisites").mockImplementation(async (...args) =>
    (await checkTools(...args)).map((tool) => tool.id === "microsoft-graph-authentication"
      ? { ...tool, installedVersion: "2.42.0", state: "ready" }
      : tool));
  const listEnvironments = bridge.listProjectEnvironments;
  vi.spyOn(bridge, "listProjectEnvironments").mockImplementation((path) => {
    const name = /(?:pim|risk)\.lab\(test\)$/.exec(path)?.[0];
    return name ? Promise.resolve([{ name, dotEnvPath: "", hasLocal: true, hasRemote: false, isDefault: true }]) : listEnvironments(path);
  });
  const prepare = vi.spyOn(bridge, "prepareDeployment");
  const run = vi.spyOn(bridge, "startAzdOperation");
  const open = vi.spyOn(bridge, "openExternalTerminal");
  const signIn = vi.spyOn(bridge, "requestGraphSession");
  const copy = vi.fn(async (_command: string) => {});
  vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText: copy } }));
  const workspace = "/subscriptions/11111111-1111-1111-1111-111111111111/resourceGroups/foundation/providers/Microsoft.OperationalInsights/workspaces/shared-monitor";

  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue PIM notifications (CLI-assisted)" }));
  const queue = () => within(screen.getByRole("region", { name: "Catalog queue" }));
  const summary = () => within(queue().getByRole("region", { name: "Combined pre-deployment summary" }));
  expect(summary().getAllByRole("article")).toHaveLength(1);
  const pimSummary = () => within(summary().getByRole("article", { name: "PIM notifications (CLI-assisted)" }));
  expect(pimSummary().getByText(/plan uses delegated graph reads/i)).toBeVisible();
  expect(pimSummary().getByText(/plan starts with notifications off/i)).toBeVisible();
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue Risk-Based Conditional Access (CLI-assisted)" }));
  const riskSummary = within(summary().getByRole("article", { name: "Risk-Based Conditional Access (CLI-assisted)" }));
  expect(riskSummary.getByText(/report-only still writes conditional access policies/i)).toBeVisible();
  expect(riskSummary.getByText(/dead-letter storage/i)).toBeVisible();
  expect(riskSummary.getByText(/storage capacity and operations/i)).toBeVisible();
  await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: workspace } });
  await fireEvent.input(queue().getByLabelText("Shared workspace location"), { target: { value: "eastus" } });
  expect(summary().getByText(workspace)).toBeVisible();
  expect(summary().getByText(/remove each installation from its own saved project/i)).toBeVisible();
  expect(prepare).not.toHaveBeenCalled();
  expect(signIn).not.toHaveBeenCalled();

  async function launchSaved(directory: string, environment: string) {
    const handoff = within(await screen.findByRole("region", { name: "CLI pilot handoff" }));
    for (const [action, label] of [["up", "deployment"], ["down", "removal"]] as const) {
      const button = handoff.getByRole("button", { name: `Review and launch ${label}` });
      await waitFor(() => expect(button).toBeEnabled());
      const calls = open.mock.calls.length;
      await fireEvent.click(button);
      const notice = within(await screen.findByRole("region", { name: "Terminal handoff" }));
      expect(open).toHaveBeenLastCalledWith(directory, environment, action);
      expect(open).toHaveBeenCalledTimes(calls + 1);
      expect(notice.getByText("Outcome unverified.")).toBeVisible();
      expect(notice.queryByRole("button", { name: "Retry terminal handoff" })).toBeNull();
      await fireEvent.click(notice.getByRole("button", { name: "Dismiss terminal notice" }));
    }
  }

  for (const pilot of [
    { id: "pim-notifications-cli", env: "pim.lab(test)", prefix: "AZD_PIM_SENTINEL_WORKSPACE" },
    { id: "risk-based-ca-cli", env: "risk.lab(test)", prefix: "AZD_CA_LOG_ANALYTICS_WORKSPACE" }
  ]) {
    await fireEvent.click(queue().getByRole("button", { name: "Configure next template" }));
    const directory = `C:\\Deployments\\${pilot.env}`;
    await fireEvent.input(await screen.findByLabelText(/new project destination/i), { target: { value: directory } });

    for (let step = 0; step < 10 && !screen.queryByRole("heading", { name: "Review deployment" }); step++) {
      const group = screen.queryByPlaceholderText("Dedicated deployment group");
      if (group) {
        await fireEvent.input(group, { target: { value: "foundation" } });
        await fireEvent.input(screen.getByLabelText(/environment name/i), { target: { value: pilot.env } });
      }
      const emergencyGroup = screen.queryByLabelText(/emergency-access group object id/i);
      if (emergencyGroup) {
        await fireEvent.input(emergencyGroup, { target: { value: "33333333-3333-3333-3333-333333333333" } });
      }
      const workspaceField = screen.queryByLabelText(/existing log analytics workspace resource id/i);
      if (workspaceField) {
        expect(workspaceField).toHaveValue(workspace);
        expect(screen.getByLabelText(/workspace location/i)).toHaveValue("eastus");
        expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
        expect(document.querySelector("#wizard-next-guidance")).toHaveTextContent(/outside the workspace resource group/i);
        await fireEvent.click(screen.getByRole("button", { name: /^\d+\. Configure environment$/ }));
        await fireEvent.input(screen.getByPlaceholderText("Dedicated deployment group"), { target: { value: `${pilot.id}-rg` } });
        await fireEvent.click(screen.getByRole("button", { name: /^\d+\. Pilot configuration$/ }));
      }
      const next = screen.getByRole("button", { name: "Continue" });
      await waitFor(() => expect(next, document.querySelector("#wizard-next-guidance")?.textContent ?? "").toBeEnabled());
      await fireEvent.click(next);
    }

    expect(screen.getByRole("heading", { name: "Review deployment" })).toBeVisible();
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mark project prepared and return" })).toBeDisabled();
    await fireEvent.click(screen.getByRole("checkbox", { name: /approve pinned template code execution/i }));
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await fireEvent.click(screen.getByRole("button", { name: "Prepare project for CLI" }));

    const instructions = within(await screen.findByRole("region", { name: "CLI pilot handoff" }));
    expect(instructions.getByText(directory)).toBeVisible();
    expect(instructions.queryByRole("button", { name: /review and launch/i })).toBeNull();
    await fireEvent.click(instructions.getByRole("button", { name: "Copy workspace preview command" }));
    expect(copy).toHaveBeenLastCalledWith([
      `$workspaceId = azd env get-value ${pilot.prefix}_RESOURCE_ID --environment "${pilot.env}" --no-prompt`,
      'if ($LASTEXITCODE -ne 0 -or -not $workspaceId) { throw "The saved workspace ID could not be read." }',
      `./scripts/Select-SharedWorkspace.ps1 -Environment "${pilot.env}" -ResourceId $workspaceId`
    ].join("\n"));
    expect(instructions.getByText(`azd up --environment "${pilot.env}"`)).toBeVisible();
    expect(instructions.getByText(`azd down --environment "${pilot.env}"`)).toBeVisible();
    expect(instructions.getByText("scripts/Update-Solution.ps1")).toBeVisible();
    expect(instructions.getByText(/keep the shared workspace and the other pilot's resource group/i)).toBeVisible();
    expect(prepare).toHaveBeenLastCalledWith(expect.objectContaining({
      templateId: pilot.id, destination: directory, environment: pilot.env, resourceGroup: `${pilot.id}-rg`,
      environmentValues: expect.objectContaining({
        [`${pilot.prefix}_RESOURCE_ID`]: workspace, [`${pilot.prefix}_LOCATION`]: "eastus",
        ...(pilot.id === "pim-notifications-cli"
          ? { AZD_PIM_MODE: "plan" }
          : { AZD_CA_POLICY_STATE: "reportOnly", AZD_CA_NOTIFICATION_MODE: "logAnalytics" })
      })
    }));

    if (pilot.id === "pim-notifications-cli") {
      await fireEvent.click(screen.getByRole("button", { name: "Mark project prepared and return" }));
      expect(queue().getAllByRole("listitem")).toHaveLength(1);
      expect(summary().queryByRole("article", { name: /PIM notifications/ })).not.toBeInTheDocument();
      expect(summary().getByText(workspace)).toBeVisible();
    } else {
      await fireEvent.click(screen.getByRole("button", { name: "Open saved project" }));
      expect(await screen.findByRole("heading", { name: pilot.id })).toBeVisible();
      const savedInstructions = within(await screen.findByRole("region", { name: "CLI pilot handoff" }));
      expect(savedInstructions.getByText(`azd up --environment "${pilot.env}"`)).toBeVisible();
      expect(savedInstructions.getByRole("heading", { name: "Remove" })).toBeVisible();
      expect(screen.queryByRole("button", { name: "Down" })).not.toBeInTheDocument();
      expect(open).not.toHaveBeenCalled();
      await launchSaved(directory, pilot.env);
    }
  }
  await fireEvent.click(screen.getByRole("button", { name: /All projects/i }));
  await fireEvent.click(screen.getByRole("button", { name: /pim-notifications-cli/i }));
  const savedPim = within(await screen.findByRole("region", { name: "CLI pilot handoff" }));
  expect(savedPim.getByText('azd up --environment "pim.lab(test)"')).toBeVisible();
  expect(screen.queryByRole("heading", { name: "Selected-role PIM pilot" })).not.toBeInTheDocument();
  expect(prepare).toHaveBeenCalledTimes(2);
  expect(run).not.toHaveBeenCalled();
  await launchSaved("C:\\Deployments\\pim.lab(test)", "pim.lab(test)");
  expect(open).toHaveBeenCalledTimes(4);
  expect(signIn).not.toHaveBeenCalled();
});


it("keeps unknown deployment details visible when incrementally adding a source without reviewed facts", async () => {
  const data = await bridge.bootstrap();
  const changed = data.catalog.entries.find(entry => entry.id === "myworkid")!;
  changed.commit = "1".repeat(40);
  changed.manifest = undefined;
  vi.spyOn(bridge, "bootstrap").mockResolvedValue(data);
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue Maester — Automation Account" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue MyWorkID" }));
  const summary = within(screen.getByRole("region", { name: "Combined pre-deployment summary" }));
  const unknown = within(summary.getByRole("article", { name: "MyWorkID" }));
  expect(unknown.getByText(/permission and consent details are unavailable/i)).toBeVisible();
  expect(unknown.getByText(/resource creation and sharing are unknown/i)).toBeVisible();
  expect(unknown.getByText(/unknown until the resources, tiers, and usage/i)).toBeVisible();
  const maester = within(summary.getByRole("article", { name: /maester/i }));
  expect(maester.getByText(/automation job runtime/i)).toBeVisible();
  await fireEvent.click(unknown.getByRole("button", { name: "Remove MyWorkID from queue" }));
  expect(summary.getAllByRole("article")).toHaveLength(1);
});

it("keeps a private catalog fixture in the local CLI", async () => {
  const data = await bridge.bootstrap();
  const entry = data.catalog.entries.find(entry => entry.id === "auth-notifications")!;
  vi.spyOn(bridge, "bootstrap").mockResolvedValue({
    ...data,
    catalog: { ...data.catalog, entries: [{ ...entry, title: "Private Fixture", localOnly: true }] }
  });
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  const card = screen.getByRole("heading", { name: "Private Fixture" }).closest("article")!;
  expect(within(card).getByText("Private source · local CLI")).toBeVisible();
  expect(within(card).getByText(/use an authorized checkout/i)).toBeVisible();
  expect(within(card).queryByRole("button", { name: "Configure deployment" })).not.toBeInTheDocument();
  expect(within(card).queryByRole("checkbox")).not.toBeInTheDocument();
});

it.each([
  ["Device Lifecycle Notifications", "device-notifications", "Sysmon", "sysmon", /monitoring scope/],
  ["Authentication Method Notifications", "auth-notifications", "Entra Identity Governance Automation", "entra-iga", /Node.js 26/]
])("prepares %s with a workspace and %s independently in the terminal", async (title, id, otherTitle, otherId, handoff) => {
  const prepare = vi.spyOn(bridge, "prepareDeployment");
  const open = vi.spyOn(bridge, "openExternalTerminal");
  const run = vi.spyOn(bridge, "startAzdOperation");
  const subscription = "11111111-1111-1111-1111-111111111111";
  const workspace = `/subscriptions/${subscription}/resourceGroups/foundation/providers/Microsoft.OperationalInsights/workspaces/shared-monitor`;
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  expect(screen.getAllByRole("checkbox", { name: "Queue Maester — Automation Account" })).toHaveLength(1);
  for (const name of ["Emergency Access", "Sysmon", "Maester — Azure DevOps", "Maester — Container Apps Job", "Maester — Function App"]) {
    expect(screen.getByRole("checkbox", { name: `Queue ${name}` })).toBeVisible();
  }
  await fireEvent.click(screen.getByRole("checkbox", { name: `Queue ${title}` }));
  await fireEvent.click(screen.getByRole("checkbox", { name: `Queue ${otherTitle}` }));
  const queue = () => within(screen.getByRole("region", { name: "Catalog queue" }));
  await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: workspace } });
  await fireEvent.input(queue().getByLabelText("Shared workspace location"), { target: { value: "westus2" } });

  for (const [templateId, sharing] of [[id, true], [otherId, false]] as const) {
    if (!sharing) {
      await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: "" } });
      await fireEvent.input(queue().getByLabelText("Shared workspace location"), { target: { value: "" } });
    }
    await fireEvent.click(queue().getByRole("button", { name: "Configure next template" }));
    const destination = `C:\\Deployments\\${templateId}`;
    await fireEvent.input(await screen.findByLabelText(/new project destination/i), { target: { value: destination } });
    for (let step = 0; step < 10 && !screen.queryByRole("heading", { name: "Review deployment" }); step++) {
      const input = screen.queryByLabelText("Existing Log Analytics workspace resource ID");
      if (input) expect(input).toHaveValue(sharing ? workspace : "");
      const next = screen.getByRole("button", { name: "Continue" });
      await waitFor(() => expect(next).toBeEnabled());
      await fireEvent.click(next);
    }
    await fireEvent.click(screen.getByRole("checkbox", { name: /approve pinned template code execution/i }));
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await fireEvent.click(screen.getByRole("button", { name: "Prepare and open terminal" }));
    await waitFor(() => expect(open).toHaveBeenLastCalledWith(destination, "dev"));
    expect(prepare).toHaveBeenLastCalledWith(expect.objectContaining({ templateId, destination }));
    const request = prepare.mock.lastCall?.[0];
    expect(request?.environmentValues.AZD_MONITOR_WORKSPACE_RESOURCE_ID || "").toBe(sharing ? workspace : "");
    expect(request?.environmentValues.AZD_MONITOR_WORKSPACE_LOCATION || "").toBe(sharing ? "westus2" : "");
    await fireEvent.click(screen.getByRole("button", { name: "Mark project prepared and return" }));
  }
  expect(run).not.toHaveBeenCalled();
  expect(screen.queryByRole("region", { name: "Catalog queue" })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("button", { name: /^Projects,/ }));
  await fireEvent.click(await screen.findByRole("button", { name: new RegExp(id) }));
  expect(await screen.findByRole("region", { name: "Interactive deployment" })).toHaveTextContent(handoff);
  await fireEvent.click(screen.getByRole("button", { name: "Open deployment terminal" }));
  await waitFor(() => expect(open).toHaveBeenLastCalledWith(`C:\\Deployments\\${id}`, "dev"));
  expect(prepare).toHaveBeenCalledTimes(2);
});

it.each([
  ["Device Cleanup", "device-cleanup", "Santa — Intune Monitor pilot", "santa", "docs/deployment.md"],
  ["Cloud PC Recommendations", "cloud-pc-recommendations", "Defender Reporting", "defender-reporting", "scripts/Deploy.ps1 -PlanOnly"]
])("prepares %s and %s independently and preserves terminal instructions", async (first, firstId, second, secondId, instructions) => {
  const prepare = vi.spyOn(bridge, "prepareDeployment");
  const open = vi.spyOn(bridge, "openExternalTerminal");
  const run = vi.spyOn(bridge, "startAzdOperation");
  const data = await bridge.bootstrap();
  expect(data.catalog.entries.filter(entry => entry.id === "myworkid")).toHaveLength(1);
  expect(data.catalog.entries.filter(entry => entry.id === "entra-health-monitoring").map(entry => entry.platforms)).toEqual([["windows"]]);
  expect(data.catalog.entries.find(entry => entry.id === "global-secure-access")?.manifest?.minimumAzdVersion).toBe("1.30.0");

  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: `Queue ${first}` }));
  await fireEvent.click(screen.getByRole("checkbox", { name: `Queue ${second}` }));

  for (const id of [firstId, secondId]) {
    const queue = within(screen.getByRole("region", { name: "Catalog queue" }));
    await fireEvent.click(queue.getByRole("button", { name: "Configure next template" }));
    const destination = `C:\\Deployments\\${id}`;
    await fireEvent.input(await screen.findByLabelText(/new project destination/i), { target: { value: destination } });
    for (let step = 0; step < 10 && !screen.queryByRole("heading", { name: "Review deployment" }); step++) {
      const next = screen.getByRole("button", { name: "Continue" });
      await waitFor(() => expect(next).toBeEnabled());
      await fireEvent.click(next);
    }
    await fireEvent.click(screen.getByRole("checkbox", { name: /approve pinned template code execution/i }));
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await fireEvent.click(screen.getByRole("button", { name: "Prepare and open terminal" }));
    await waitFor(() => expect(open).toHaveBeenLastCalledWith(destination, "dev"));
    const handoff = await screen.findByRole("region", { name: "Terminal handoff" });
    if (id === "defender-reporting") {
      expect(handoff).toHaveTextContent('azd env select -- "dev"');
      expect(handoff).not.toHaveTextContent("azd up");
    } else {
      expect(handoff).toHaveTextContent("azd up --environment dev");
    }
    expect(prepare).toHaveBeenLastCalledWith(expect.objectContaining({ templateId: id, destination, environment: "dev" }));
    await fireEvent.click(screen.getByRole("button", { name: "Mark project prepared and return" }));
  }

  await fireEvent.click(screen.getByRole("button", { name: /^Projects,/ }));
  await fireEvent.click(await screen.findByRole("button", { name: new RegExp(`^${secondId}`) }));
  expect(await screen.findByRole("region", { name: "Interactive deployment" })).toHaveTextContent(instructions);
  expect(prepare).toHaveBeenCalledTimes(2);
  expect(run).not.toHaveBeenCalled();
});
