import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import OptionalFeatureAdvisory from "./OptionalFeatureAdvisory.svelte";
import type { ConfigurationField, OptionalFeatureAdvisory as Advisory, RequirementSelection, RequirementSnapshot } from "../lib/types";

const read = vi.hoisted(() => vi.fn());
vi.mock("../lib/bridge", () => ({ getOptionalFeatureAdvisory: read }));
afterEach(() => { cleanup(); read.mockReset(); });

const field: ConfigurationField = {
  id: "includeAzure", environmentVariable: "INCLUDE_AZURE", label: "Include Azure checks", type: "boolean"
};
const selection: RequirementSelection = { reviewedContractDigest: "a".repeat(64), environment: "dev" };
const snapshot: RequirementSnapshot = {
  digest: "b".repeat(64),
  requirements: {
    schemaVersion: "1.0", contractDigest: selection.reviewedContractDigest!, environment: "dev",
    target: {}, controllerValues: { INCLUDE_AZURE: "false" }, prerequisites: [], connections: [], permissionChecks: []
  }
};
const review = { selection, snapshot };
const props = { field, enabled: false, review, receiptProjectPath: "/sample", contextKey: "initial" };
const scope = { provider: "graphPowerShell", scope: "User.Read.All" };
const current: Advisory = {
  delta: { addedScopes: [scope], removedScopes: [], addedChecks: [], addedRoles: [] },
  receipt: { state: "current", mode: "enforce", generatedAt: "2026-12-11T01:00:00Z" }
};
const noEvidence: Advisory = {
  delta: { addedScopes: [], removedScopes: [], addedChecks: [], addedRoles: [] }, receipt: { state: "notFound" }
};

async function openAdvisory() {
  const details = screen.getByText("Permission delta for Include Azure checks").parentElement as HTMLDetailsElement;
  details.open = true;
  await fireEvent(details, new Event("toggle"));
}

describe("optional feature advisory", () => {
  it("shows an exact scope request and bound history while leaving the feature optional", async () => {
    read.mockResolvedValue(current);
    render(OptionalFeatureAdvisory, props);
    expect(read).not.toHaveBeenCalled();
    await openAdvisory();
    expect(await screen.findByText("User.Read.All")).toBeInTheDocument();
    expect(read).toHaveBeenCalledWith(selection, snapshot.digest, field.id, "/sample");
    expect(screen.getByText("Disabled and optional.")).toBeInTheDocument();
    expect(screen.getByText(/historical deployment receipt/i)).toBeInTheDocument();
    expect(screen.getByText(/role deltas and granted permissions remain unknown/i)).toBeInTheDocument();
    expect(screen.getByText(/endpoint or recipient delivery/i)).toBeInTheDocument();
  });

  it("shows a reviewed role and its principal, scope and source separately from existing grants", async () => {
    read.mockResolvedValue({
      ...current,
      delta: { ...current.delta, addedRoles: [{
        authority: "Azure RBAC", name: "Reader", principal: "Automation account managed identity",
        scope: "Selected subscription by default, or each configured Azure check scope", sourcePath: "automation-account/scripts/Setup-PostDeploy.ps1"
      }] }
    });
    render(OptionalFeatureAdvisory, props);
    await openAdvisory();
    expect(await screen.findByText("Reader")).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Added roles" })).toHaveTextContent("Automation account managed identity");
    expect(screen.getByRole("list", { name: "Added roles" })).toHaveTextContent("Selected subscription by default, or each configured Azure check scope");
    expect(screen.getByText("automation-account/scripts/Setup-PostDeploy.ps1")).toBeInTheDocument();
    expect(screen.getByText(/other role requirements and granted permissions remain unknown/i)).toBeInTheDocument();
  });

  it("keeps absent scopes, unavailable roles and stale receipt evidence distinct", async () => {
    read.mockResolvedValue({ ...noEvidence, receipt: { state: "stale" } });
    render(OptionalFeatureAdvisory, props);
    await openAdvisory();
    expect(await screen.findByText(/stale receipt/i)).toBeInTheDocument();
    expect(screen.getByText(/additional permission requirements remain unknown/i)).toBeInTheDocument();
    expect(screen.queryByText(/historical deployment receipt/i)).not.toBeInTheDocument();
  });

  it("discards a late receipt and delta after a source change", async () => {
    let resolveOriginal!: (value: Advisory) => void;
    read.mockImplementation((request: RequirementSelection) =>
      request === selection ? new Promise<Advisory>((resolve) => { resolveOriginal = resolve; }) :
        Promise.resolve({ ...noEvidence, receipt: { state: "contextChanged" } }));
    const view = render(OptionalFeatureAdvisory, props);
    await openAdvisory();
    await waitFor(() => expect(read).toHaveBeenCalled());
    const revised = { ...selection, reviewedContractDigest: "c".repeat(64) };
    await view.rerender({ ...props, contextKey: "new source", review: { selection: revised, snapshot: { ...snapshot, digest: "d".repeat(64) } } });
    expect(await screen.findByText(/differs from the reviewed choices/i)).toBeInTheDocument();
    await act(() => resolveOriginal(current));
    expect(screen.queryByText("User.Read.All")).not.toBeInTheDocument();
    expect(screen.queryByText(/historical deployment receipt/i)).not.toBeInTheDocument();
  });
});
