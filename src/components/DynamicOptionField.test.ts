import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import ConfigurationFieldControl from "./ConfigurationFieldControl.svelte";
import fixture from "../lib/fixtures/synthetic-options-v1.2.json";
import type { ConfigurationField, OptionsProviderView } from "../lib/types";

const read = vi.hoisted(() => vi.fn());
vi.mock("../lib/bridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/bridge")>()), refreshOptionProvider: read
}));
afterEach(() => { cleanup(); read.mockReset(); });

const fields = fixture.configuration.groups[0].fields as ConfigurationField[];
const [single, multi] = fields;
const tenant = "f1000000-0000-4000-8000-000000000001";
const foreign = "f1000000-0000-4000-8000-000000000002";
const operator = { label: "Fixture operator", value: "f2000000-0000-4000-8000-000000000001" };
const reader = { label: "Fixture reader", value: "f2000000-0000-4000-8000-000000000002" };
const ready: OptionsProviderView = { state: "ready", tenantId: tenant, options: [operator, reader] };

describe("trusted option fields", () => {
  it("searches and emits stable IDs for a multiselect, with explicit clearing and manual entry", async () => {
    read.mockResolvedValue(ready);
    const change = vi.fn();
    render(ConfigurationFieldControl, { props: { field: multi, value: [reader.value], optionsTenantId: tenant }, events: { change } });
    expect(read).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("button", { name: "Refresh options" }));
    expect(read).toHaveBeenCalledWith(tenant, multi.optionsProvider);
    await fireEvent.input(await screen.findByRole("searchbox"), { target: { value: "operator" } });
    expect(screen.queryByRole("checkbox", { name: "Fixture reader" })).not.toBeInTheDocument();
    await fireEvent.click(screen.getByRole("checkbox", { name: "Fixture operator" }));
    expect(change.mock.lastCall?.[0].detail).toEqual([operator.value, reader.value]);
    await fireEvent.click(screen.getByRole("button", { name: "Clear selection" }));
    expect(change.mock.lastCall?.[0].detail).toEqual([]);
    expect(screen.getByText(/blank selects no roles/i)).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: "Enter IDs manually" }));
    await fireEvent.change(screen.getByRole("textbox", { name: /comma-separated/ }), { target: { value: `${reader.value}, ${operator.value}` } });
    expect(change.mock.lastCall?.[0].detail).toEqual([reader.value, operator.value]);
  });

  it("uses the select provider filter and identifies unavailable saved selections", async () => {
    read.mockResolvedValue({ ...ready, options: [operator] });
    const change = vi.fn();
    render(ConfigurationFieldControl, { props: { field: single, value: reader.value, optionsTenantId: tenant }, events: { change } });
    await fireEvent.click(screen.getByRole("button", { name: "Refresh options" }));
    expect(read).toHaveBeenCalledWith(tenant, single.optionsProvider);
    expect(await screen.findByText(/some selected IDs are missing/i)).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("radio", { name: "Fixture operator" }));
    expect(change.mock.lastCall?.[0].detail).toBe(operator.value);
  });

  it("drops options and late data when the target tenant changes", async () => {
    let resolveOld!: (view: OptionsProviderView) => void;
    read.mockImplementation((id: string) => id === tenant
      ? new Promise<OptionsProviderView>((resolve) => { resolveOld = resolve; })
      : Promise.resolve({ state: "unavailable", tenantId: foreign, options: [] }));
    const props = { field: multi, value: [reader.value], optionsTenantId: tenant };
    const view = render(ConfigurationFieldControl, props);
    await fireEvent.click(screen.getByRole("button", { name: "Refresh options" }));
    expect(await screen.findByText(/reading the option catalog/i)).toBeInTheDocument();
    await view.rerender({ ...props, optionsTenantId: foreign });
    await fireEvent.click(screen.getByRole("button", { name: "Refresh options" }));
    expect(await screen.findByText(/catalog is unavailable for this tenant/i)).toBeInTheDocument();
    await act(() => resolveOld(ready));
    expect(screen.queryByRole("checkbox", { name: "Fixture reader" })).not.toBeInTheDocument();
    expect(screen.getByText(/awaiting a complete option catalog/i)).toBeInTheDocument();
  });

  it.each([
    ["partial", /catalog was incomplete/i],
    ["empty", /no options match this classification/i],
    ["error", /options could not be loaded/i],
  ] as const)("renders bounded %s state without exposing options", async (state, message) => {
    read.mockResolvedValue({ state, tenantId: tenant, options: [] });
    render(ConfigurationFieldControl, { field: multi, optionsTenantId: tenant });
    await fireEvent.click(screen.getByRole("button", { name: "Refresh options" }));
    await waitFor(() => expect(screen.getByText(message)).toBeInTheDocument());
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
  });
});
