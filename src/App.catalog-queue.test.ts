import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App.svelte";

afterEach(() => { cleanup(); clearMocks(); vi.unstubAllGlobals(); window.localStorage.clear(); });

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
