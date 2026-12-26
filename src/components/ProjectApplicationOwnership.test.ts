import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ProjectApplicationOwnership from "./ProjectApplicationOwnership.svelte";
import * as service from "../lib/application-ownership";
import type { ApplicationVerification } from "../lib/application-ownership";
import fixture from "../lib/fixtures/application-registration-ownership.json";

vi.mock("../lib/application-ownership", () => ({
  getProjectLegacyApplicationContext: vi.fn(),
  verifyAndSaveLegacyApplication: vi.fn(),
  getProjectApplicationReviewContext: vi.fn(),
  selectProjectApplicationDeployment: vi.fn(),
  verifyProjectApplication: vi.fn(),
  confirmProjectApplicationReview: vi.fn(),
  adoptProjectApplicationOwnership: vi.fn(),
  hasPendingApplicationCheckpoint: vi.fn(),
  inspectPendingApplicationCheckpoint: vi.fn(),
  resolvePendingApplicationCheckpoint: vi.fn(),
  getProjectApplicationOwnershipReceipt: vi.fn(),
  inspectProjectApplicationOwnershipReceipt: vi.fn()
}));

const { checkedAt } = fixture;
const binding = { ...fixture.binding, provider: "entra-application-registration", cloud: "AzureCloud" } as const;
const target = { ...binding, resourceGroup: "rg-fixture", contextDigest: "c".repeat(64) };
const properties = { ...fixture.properties, singleTenant: true, identifierUriMatches: true, accessTokenVersion: 2 } as const;
const props = {
  projectPath: "C:\\Projects\\fixture", environment: binding.environment,
  sourceContractDigest: binding.sourceContractDigest, context: "connection-a"
};
const request = { projectPath: props.projectPath, environment: props.environment, contextDigest: target.contextDigest };
const verified = {
  kind: "verification", state: "verified", binding, properties, checkedAt, verificationDigest: "a".repeat(64)
} as const;
const receipt = {
  kind: "ownershipReviewDecision", binding, applicationId: properties.applicationId,
  verifiedAt: checkedAt, reviewedAt: fixture.recordedAt, verificationDigest: verified.verificationDigest,
  receiptDigest: "b".repeat(64)
} as const;
const verifyButton = () => screen.getByRole("button", { name: "Verify existing application" });
const decisionButton = () => screen.queryByRole("button", { name: "Record review decision" });
beforeEach(() => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue(null);
  vi.mocked(service.getProjectApplicationReviewContext).mockResolvedValue(target);
  vi.mocked(service.hasPendingApplicationCheckpoint).mockResolvedValue(false);
});
afterEach(() => { cleanup(); vi.resetAllMocks(); vi.restoreAllMocks(); });

async function ready() {
  await waitFor(() => expect(verifyButton()).toBeEnabled());
}

async function acknowledge() {
  await fireEvent.click(await screen.findByRole("checkbox", { name: /reviewed this exact verified application/i }));
}

it("shows the scoped saved target and calls a single review decision after explicit acknowledgement", async () => {
  vi.mocked(service.verifyProjectApplication).mockResolvedValue(verified);
  vi.mocked(service.confirmProjectApplicationReview).mockResolvedValue(receipt);
  render(ProjectApplicationOwnership, { props });
  await ready();
  expect(service.getProjectApplicationReviewContext).toHaveBeenCalledExactlyOnceWith(props.projectPath, props.environment);
  expect(screen.getByText(binding.objectId)).toBeVisible();
  expect(screen.getByText(binding.tenantId)).toBeVisible();
  expect(screen.getByText(binding.subscriptionId)).toBeVisible();
  expect(screen.getByText(target.resourceGroup)).toBeVisible();
  expect(service.verifyProjectApplication).not.toHaveBeenCalled();
  expect(decisionButton()).toBeNull();
  await fireEvent.click(verifyButton());
  expect(service.verifyProjectApplication).toHaveBeenCalledExactlyOnceWith(request);
  expect(await screen.findByText("Matches the expected URI")).toBeVisible();
  expect(decisionButton()).toBeDisabled();
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
  await acknowledge();
  await fireEvent.click(decisionButton()!);
  expect(service.confirmProjectApplicationReview).toHaveBeenCalledExactlyOnceWith(request, verified.verificationDigest);
  expect(await screen.findByText(/Ownership is unchanged/)).toBeVisible();
  expect(decisionButton()).toBeNull();
  expect(screen.getByText("Review receipt")).toBeInTheDocument();
});

it.each([
  [{ state: "unknown", reason: "unavailable" }, /read is unavailable/],
  [{ state: "unknown", reason: "providerUnavailable" }, /read without refreshing credentials and an independently verified workflow hostname/],
  [{ state: "unknown", reason: "accessDenied" }, /read was denied/],
  [{ state: "foreign", reason: "differentTenant" }, /different tenant/],
  [{ state: "unknown", reason: "cancelled" }, /read was cancelled/]
] as const)("keeps unverified evidence out of the decision path", async (response, status) => {
  vi.mocked(service.verifyProjectApplication).mockResolvedValue(response);
  render(ProjectApplicationOwnership, { props });
  await ready();
  await fireEvent.click(verifyButton());
  expect(await screen.findByText(status)).toBeVisible();
  expect(decisionButton()).toBeNull();
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
});

const drift = [
  { tenantId: "99999999-9999-4999-8999-999999999999" },
  { subscriptionId: "99999999-9999-4999-8999-999999999999" },
  { targetResourceDigest: "d".repeat(64) },
  { sourceContractDigest: "e".repeat(64) }
];
it.each(drift)("rejects a changed binding before the decision %j", async (changed) => {
  vi.mocked(service.verifyProjectApplication).mockResolvedValue({ ...verified, binding: { ...binding, ...changed } });
  render(ProjectApplicationOwnership, { props });
  await ready();
  await fireEvent.click(verifyButton());
  expect(await screen.findByText(/did not match this review/)).toBeVisible();
  expect(decisionButton()).toBeNull();
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
});

it.each(drift)("discards a receipt whose binding changed %j", async (changed) => {
  vi.mocked(service.verifyProjectApplication).mockResolvedValue(verified);
  vi.mocked(service.confirmProjectApplicationReview).mockResolvedValue({ ...receipt, binding: { ...binding, ...changed } });
  render(ProjectApplicationOwnership, { props });
  await ready();
  await fireEvent.click(verifyButton());
  await acknowledge();
  await fireEvent.click(decisionButton()!);
  expect(await screen.findByText(/review could not be recorded/)).toBeVisible();
  expect(decisionButton()).toBeNull();
  expect(screen.queryByText("Review receipt")).not.toBeInTheDocument();
});

it.each(["verify", "confirm"] as const)("reloads changed saved context after native %s rejection and waits for a new explicit action", async (action) => {
  const changedTarget = { ...target, resourceGroup: "rg-changed", targetResourceDigest: "d".repeat(64), contextDigest: "e".repeat(64) };
  vi.mocked(service.getProjectApplicationReviewContext).mockResolvedValueOnce(target).mockResolvedValue(changedTarget);
  if (action === "verify") {
    vi.mocked(service.verifyProjectApplication).mockRejectedValueOnce("The saved application target or source changed.");
  } else {
    vi.mocked(service.verifyProjectApplication).mockResolvedValue(verified);
    vi.mocked(service.confirmProjectApplicationReview).mockRejectedValueOnce("The saved application target or source changed.");
  }
  render(ProjectApplicationOwnership, { props });
  await ready();
  await fireEvent.click(verifyButton());
  if (action === "confirm") {
    await acknowledge();
    await fireEvent.click(decisionButton()!);
    expect(service.confirmProjectApplicationReview).toHaveBeenCalledExactlyOnceWith(request, verified.verificationDigest);
  }
  expect(await screen.findByText("rg-changed")).toBeVisible();
  expect(screen.getByRole("status")).toHaveTextContent(/verify again/i);
  expect(decisionButton()).toBeNull();
  expect(screen.queryByText("Review receipt")).not.toBeInTheDocument();
  expect(service.verifyProjectApplication).toHaveBeenCalledTimes(1);
});

it("discards late and previously acknowledged results when the saved context changes", async () => {
  let finish!: (result: ApplicationVerification) => void;
  vi.mocked(service.verifyProjectApplication).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const view = render(ProjectApplicationOwnership, { props });
  await ready();
  await fireEvent.click(verifyButton());
  await view.rerender({ ...props, context: "connection-b" });
  await act(() => finish(verified));
  expect(screen.getByRole("status")).toHaveTextContent(/saved context changed/i);
  expect(decisionButton()).toBeNull();

  await view.rerender(props);
  await ready();
  vi.mocked(service.verifyProjectApplication).mockResolvedValueOnce(verified);
  await fireEvent.click(verifyButton());
  await acknowledge();
  await view.rerender({ ...props, inputsSaved: false });
  expect(verifyButton()).toBeDisabled();
  expect(decisionButton()).toBeNull();
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
});


const historical = {
  kind: "ownershipReceipt", binding, applicationId: properties.applicationId,
  verifiedAt: checkedAt, recordedAt: fixture.recordedAt, verificationDigest: verified.verificationDigest,
  receiptDigest: "b".repeat(64), ownershipSource: "verifiedLegacyMigration"
} as const;

const adoptionOutcome = {
  outcome: "ownershipRecorded",
  historicalReceipt: { ...historical, ownershipSource: "explicitlyAdopted" },
  receipt: {
    operationId: fixture.binding.objectId,
    scopeDigest: "e".repeat(64),
    applicationObjectId: properties.objectId,
    applicationClientId: properties.applicationId,
    ownershipSource: "explicitAdoption",
    stateSha256: "f".repeat(64)
  }
} satisfies service.ApplicationAdoptionOutcome;

it.each([false, true])("requests adoption only after a separate click and handles target changes (%s)", async stale => {
  const selected = { ...target, contextDigest: "d".repeat(64), reviewSignInVerified: true };
  const load = vi.mocked(service.getProjectApplicationReviewContext);
  load.mockResolvedValueOnce({ ...target, reviewSignInVerified: true }).mockResolvedValue(selected);
  vi.mocked(service.selectProjectApplicationDeployment).mockResolvedValue({ state: "selected", contextDigest: selected.contextDigest });
  vi.mocked(service.verifyProjectApplication).mockResolvedValue(verified);
  vi.mocked(service.confirmProjectApplicationReview).mockResolvedValue(receipt);
  const adopt = vi.mocked(service.adoptProjectApplicationOwnership);
  let finish!: (response: service.ApplicationAdoptionOutcome) => void;
  adopt.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  const gated = { ...props, requiresEnabledContext: true };
  const view = render(ProjectApplicationOwnership, { props: gated });
  const adoptionButton = () => screen.queryByRole("button", { name: "Request ownership adoption" });

  await ready();
  expect(adoptionButton()).toBeNull();
  await fireEvent.click(verifyButton());
  await acknowledge();
  expect(adoptionButton()).toBeNull();
  expect(adopt).not.toHaveBeenCalled();
  await fireEvent.click(screen.getByRole("button", { name: "Record review decision" }));
  expect(await screen.findByText("Review decision recorded for this session. Ownership is unchanged.")).toBeInTheDocument();
  expect(adopt).not.toHaveBeenCalled();

  await fireEvent.click(screen.getByRole("button", { name: "Request ownership adoption" }));
  expect(adopt).toHaveBeenCalledExactlyOnceWith({ ...request, contextDigest: selected.contextDigest }, receipt.receiptDigest);
  expect(adoptionButton()).toBeDisabled();
  if (stale) {
    const fresh = { ...selected, environment: "other", contextDigest: "e".repeat(64) };
    load.mockResolvedValue(fresh);
    await view.rerender({ ...gated, environment: fresh.environment });
    await ready();
  }
  await act(() => finish(adoptionOutcome));
  const success = "Explicit ownership was recorded in the local PIM checkpoint.";
  if (stale) {
    expect(screen.queryByText(success)).toBeNull();
    expect(screen.queryByText("Explicit adoption")).toBeNull();
  } else {
    expect(screen.getByText(success)).toBeInTheDocument();
  }
  expect(adopt).toHaveBeenCalledOnce();
  expect(adoptionButton()).toBeNull();
});

it.each([
  ["declined", "The native adoption decision was declined. Verify again to start a new review."],
  ["failedBeforeCommit", "Application ownership could not be recorded. Verify the target again."],
  ["commitUncertain", "The checkpoint outcome is uncertain. Inspect the saved checkpoint before any new adoption attempt."]
] as const)("consumes the held review after the adoption button returns %s", async (outcome, message) => {
  const selected = { ...target, contextDigest: "d".repeat(64), reviewSignInVerified: true };
  const selectedRequest = { ...request, contextDigest: selected.contextDigest };
  vi.mocked(service.getProjectApplicationReviewContext)
    .mockResolvedValueOnce({ ...target, reviewSignInVerified: true }).mockResolvedValue(selected);
  vi.mocked(service.selectProjectApplicationDeployment).mockResolvedValue({ state: "selected", contextDigest: selected.contextDigest });
  vi.mocked(service.verifyProjectApplication).mockResolvedValue(verified);
  vi.mocked(service.confirmProjectApplicationReview).mockResolvedValue(receipt);
  const adopt = vi.mocked(service.adoptProjectApplicationOwnership).mockResolvedValue({ outcome });
  const inspect = vi.mocked(service.inspectPendingApplicationCheckpoint).mockResolvedValue({
    result: "matchesProjection", bytes: 512, checkpointSha256: "a".repeat(64)
  });
  const resolve = vi.mocked(service.resolvePendingApplicationCheckpoint).mockResolvedValue("matchesProjection");
  const button = (name: string) => screen.queryByRole("button", { name });
  const expectConsumed = () => {
    expect(screen.queryByText("Review receipt")).toBeNull();
    expect(button("Request ownership adoption")).toBeNull();
    expect(decisionButton()).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.queryByText(/Explicit ownership was recorded/)).toBeNull();
    expect(screen.queryByText("Explicit adoption")).toBeNull();
    expect(screen.queryByText("Export historical receipt")).toBeNull();
    expect(adopt).toHaveBeenCalledExactlyOnceWith(selectedRequest, receipt.receiptDigest);
    expect(service.confirmProjectApplicationReview).toHaveBeenCalledExactlyOnceWith(selectedRequest, verified.verificationDigest);
    expect(service.verifyProjectApplication).toHaveBeenCalledExactlyOnceWith(selectedRequest);
    expect(service.selectProjectApplicationDeployment).toHaveBeenCalledExactlyOnceWith(request);
  };

  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  await ready();
  await fireEvent.click(verifyButton());
  await acknowledge();
  expect(button("Request ownership adoption")).toBeNull();
  await fireEvent.click(screen.getByRole("button", { name: "Record review decision" }));
  expect(await screen.findByText("Review receipt")).toBeInTheDocument();
  expect(adopt).not.toHaveBeenCalled();
  await fireEvent.click(screen.getByRole("button", { name: "Request ownership adoption" }));
  expect(await screen.findByText(message)).toBeVisible();
  expectConsumed();
  expect(inspect).not.toHaveBeenCalled();
  expect(resolve).not.toHaveBeenCalled();
  expect(button("Resolve pending marker")).toBeNull();
  if (outcome !== "commitUncertain") {
    expect(verifyButton()).toBeEnabled();
    expect(button("Inspect pending checkpoint")).toBeNull();
    return;
  }

  expect(verifyButton()).toBeDisabled();
  await fireEvent.click(screen.getByRole("button", { name: "Inspect pending checkpoint" }));
  expect(await screen.findByText("Checkpoint matches the expected adoption update")).toBeVisible();
  expect(inspect).toHaveBeenCalledExactlyOnceWith(props.projectPath, props.environment);
  expect(resolve).not.toHaveBeenCalled();
  expect(verifyButton()).toBeDisabled();
  expectConsumed();
  await fireEvent.click(screen.getByRole("button", { name: "Resolve pending marker" }));
  expect(await screen.findByText("The pending marker was cleared after native confirmation.")).toBeVisible();
  expect(resolve).toHaveBeenCalledExactlyOnceWith(props.projectPath, props.environment);
  expect(button("Inspect pending checkpoint")).toBeNull();
  expect(button("Resolve pending marker")).toBeNull();
  expect(verifyButton()).toBeEnabled();
  expectConsumed();
});

async function chooseReceipt(contents: string) {
  const file = new File([contents], "receipt.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: async () => contents });
  await fireEvent.click(screen.getByText("Historical ownership receipt"));
  await fireEvent.change(screen.getByLabelText("Open a receipt"), { target: { files: [file] } });
}

it("renders a historical receipt without making an ownership or review decision", async () => {
  vi.mocked(service.inspectProjectApplicationOwnershipReceipt).mockResolvedValue(historical);
  render(ProjectApplicationOwnership, { props });
  await ready();
  const evidence = JSON.stringify(historical);
  await chooseReceipt(evidence);
  expect(await screen.findByText("Verified legacy migration")).toBeVisible();
  expect(screen.getByText(/does not grant ownership/i)).toBeVisible();
  expect(service.inspectProjectApplicationOwnershipReceipt).toHaveBeenCalledExactlyOnceWith(request, evidence);
  expect(service.verifyProjectApplication).not.toHaveBeenCalled();
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
  expect(decisionButton()).toBeNull();
  expect(screen.getByRole("button", { name: "Export historical receipt" })).toBeEnabled();
  const previous = Object.getOwnPropertyDescriptor(URL, "createObjectURL");
  const previousRevoke = Object.getOwnPropertyDescriptor(URL, "revokeObjectURL");
  const create = vi.fn<(blob: Blob) => string>().mockReturnValue("blob:fixture");
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: create });
  const open = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    expect(this.download).toBe("application-ownership-receipt.json");
    expect(this.href).toBe("blob:fixture");
  });
  const revoke = vi.fn();
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: revoke });
  vi.useFakeTimers();
  try {
    await fireEvent.click(screen.getByRole("button", { name: "Export historical receipt" }));
    expect(open).toHaveBeenCalledOnce();
    expect(create).toHaveBeenCalledOnce();
    expect(create.mock.calls[0][0].size).toBe(new Blob([JSON.stringify(historical, null, 2) + "\n"]).size);
    vi.runOnlyPendingTimers();
    expect(revoke).toHaveBeenCalledExactlyOnceWith("blob:fixture");
  } finally {
    vi.useRealTimers();
    if (previous) Object.defineProperty(URL, "createObjectURL", previous);
    else Reflect.deleteProperty(URL, "createObjectURL");
    if (previousRevoke) Object.defineProperty(URL, "revokeObjectURL", previousRevoke);
    else Reflect.deleteProperty(URL, "revokeObjectURL");
  }
});

it("loads the immutable recorded receipt using a fresh saved context", async () => {
  const updated = { ...target, contextDigest: "d".repeat(64) };
  vi.mocked(service.getProjectApplicationReviewContext).mockResolvedValueOnce(target).mockResolvedValueOnce(updated);
  vi.mocked(service.getProjectApplicationOwnershipReceipt).mockResolvedValue(historical);
  render(ProjectApplicationOwnership, { props });
  await ready();
  await fireEvent.click(screen.getByRole("button", { name: "Load recorded receipt" }));
  expect(await screen.findByText("Verified legacy migration")).toBeInTheDocument();
  expect(service.getProjectApplicationOwnershipReceipt).toHaveBeenCalledExactlyOnceWith({
    ...request, contextDigest: updated.contextDigest
  });
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
});

it("requires inspection and a separate action to resolve a pending checkpoint", async () => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValueOnce(null);
  vi.mocked(service.hasPendingApplicationCheckpoint).mockResolvedValueOnce(true);
  vi.mocked(service.inspectPendingApplicationCheckpoint).mockResolvedValue({
    result: "matchesProjection", bytes: 512, checkpointSha256: "a".repeat(64)
  });
  vi.mocked(service.resolvePendingApplicationCheckpoint).mockResolvedValue("matchesProjection");
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  const inspect = await screen.findByRole("button", { name: "Inspect pending checkpoint" });
  expect(screen.queryByRole("button", { name: "Resolve pending marker" })).toBeNull();
  expect(service.getProjectLegacyApplicationContext).not.toHaveBeenCalled();
  expect(service.getProjectApplicationReviewContext).not.toHaveBeenCalled();
  await fireEvent.click(inspect);
  const resolve = await screen.findByRole("button", { name: "Resolve pending marker" });
  expect(service.resolvePendingApplicationCheckpoint).not.toHaveBeenCalled();
  await fireEvent.click(resolve);
  expect(await screen.findByText("The pending marker was cleared after native confirmation.")).toBeInTheDocument();
  expect(service.resolvePendingApplicationCheckpoint).toHaveBeenCalledExactlyOnceWith(props.projectPath, props.environment);
});

it("discards a historical receipt from a prior target", async () => {
  let finish!: (result: typeof historical) => void;
  vi.mocked(service.inspectProjectApplicationOwnershipReceipt).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const view = render(ProjectApplicationOwnership, { props });
  await ready();
  await chooseReceipt(JSON.stringify(historical));
  await waitFor(() => expect(finish).toBeTypeOf("function"));
  await view.rerender({ ...props, context: "connection-b" });
  await act(() => finish(historical));
  expect(screen.queryByText("Verified legacy migration")).not.toBeInTheDocument();
  expect(decisionButton()).toBeNull();
});
it("exposes no review or reload action without an enabled native context", async () => {
  vi.mocked(service.getProjectApplicationReviewContext).mockRejectedValueOnce(new Error("disabled"));
  const gated = { ...props, requiresEnabledContext: true };
  const view = render(ProjectApplicationOwnership, { props: gated });
  await waitFor(() => expect(service.getProjectApplicationReviewContext).toHaveBeenCalledOnce());
  expect(screen.queryByRole("region", { name: "Application ownership review" })).toBeNull();
  expect(screen.queryByRole("button")).toBeNull();
  await view.rerender({ ...gated, context: "enabled" });
  await waitFor(() => expect(verifyButton()).toBeDisabled());
  vi.mocked(service.getProjectApplicationReviewContext).mockRejectedValueOnce(new Error("disabled"));
  await view.rerender({ ...gated, context: "disabled" });
  await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
  expect(screen.queryByText(binding.objectId)).toBeNull();
  expect(service.verifyProjectApplication).not.toHaveBeenCalled();
});

it("uses only a fresh local sign-in observation for a saved review", async () => {
  const generic = [{ id: "graphPowerShell", state: "connected", grantedScopes: ["private-scope"], account: "private-user" }];
  const saved = { ...props, requiresEnabledContext: true, context: generic, sessionRevision: 1 };
  const load = vi.mocked(service.getProjectApplicationReviewContext);
  load.mockResolvedValueOnce({ ...target, reviewSignInVerified: false });
  const view = render(ProjectApplicationOwnership, { props: saved });
  await waitFor(() => expect(verifyButton()).toBeDisabled());
  const observation = () => screen.getByLabelText("Review sign-in");
  expect(observation()).toHaveTextContent("no verified Graph sign-in");
  load.mockResolvedValueOnce({ ...target, reviewSignInVerified: true });
  await fireEvent.click(screen.getByRole("button", { name: "Recheck review sign-in locally" }));
  await waitFor(() => expect(observation()).toHaveTextContent("found a verified Graph sign-in"));
  expect(screen.queryByText(/private-user|private-scope/)).toBeNull();

  // Even a byte-identical connection list must discard an older response.
  let finish!: (saved: service.ApplicationReviewContext) => void;
  const delayed = new Promise<service.ApplicationReviewContext>(resolve => { finish = resolve; });
  const sessionTwo = vi.fn(() => delayed);
  load.mockImplementationOnce(sessionTwo);
  await view.rerender({ ...saved, sessionRevision: 2 });
  await waitFor(() => expect(sessionTwo).toHaveBeenCalledExactlyOnceWith(saved.projectPath, saved.environment));
  expect(screen.queryByLabelText("Review sign-in")).toBeNull();
  load.mockResolvedValueOnce({ ...target, reviewSignInVerified: false });
  await view.rerender({ ...saved, sessionRevision: 3 });
  await waitFor(() => expect(verifyButton()).toBeDisabled());
  expect(observation()).toHaveTextContent("no verified Graph sign-in");
  await act(async () => { finish({ ...target, reviewSignInVerified: true }); await delayed; });
  expect(observation()).toHaveTextContent("no verified Graph sign-in");
  expect(verifyButton()).toBeDisabled();
  await view.rerender({ ...saved, inputsSaved: false });
  expect(screen.queryByLabelText("Review sign-in")).toBeNull();
  expect(service.verifyProjectApplication).not.toHaveBeenCalled();
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
});

it("never promotes a generic connection or a legacy context into review sign-in evidence", async () => {
  const load = vi.mocked(service.getProjectApplicationReviewContext);
  load.mockResolvedValueOnce({ ...target, reviewSignInVerified: true });
  const view = render(ProjectApplicationOwnership, { props });
  await ready();
  expect(screen.queryByLabelText("Review sign-in")).toBeNull();
  await view.rerender({ ...props, sessionRevision: 1 });
  expect(load).toHaveBeenCalledOnce();
  await view.rerender({ ...props, requiresEnabledContext: true, context: { state: "connected" } });
  await waitFor(() => expect(verifyButton()).toBeDisabled());
  expect(screen.getByLabelText("Review sign-in")).toHaveTextContent("no verified Graph sign-in");
});

it.each(["selected", "cancelled", "stale", "revoked"])("handles %s native deployment selection before verification", async mode => {
  const contextDigest = "d".repeat(64);
  const load = vi.mocked(service.getProjectApplicationReviewContext);
  load.mockResolvedValueOnce({ ...target, reviewSignInVerified: true })
    .mockResolvedValueOnce({ ...target, contextDigest, reviewSignInVerified: mode !== "revoked" });
  const select = vi.mocked(service.selectProjectApplicationDeployment);
  select.mockResolvedValueOnce(mode === "cancelled" ? { state: "cancelled" }
    : { state: "selected", contextDigest: mode === "stale" ? target.contextDigest : contextDigest });
  vi.mocked(service.verifyProjectApplication).mockResolvedValueOnce(verified);
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  await ready();
  await fireEvent.click(verifyButton());
  expect(select).toHaveBeenCalledWith(request);
  if (mode === "selected") {
    await screen.findByText(/Application properties verified/);
    expect(service.verifyProjectApplication).toHaveBeenCalledWith({ ...request, contextDigest });
  } else {
    await screen.findByText(mode === "cancelled" ? /selection cancelled/ : /saved review changed/);
    expect(service.verifyProjectApplication).not.toHaveBeenCalled();
  }
  expect(service.confirmProjectApplicationReview).not.toHaveBeenCalled();
});

const eligible = {
  state: "eligible", target: { ...target, reviewSignInVerified: true },
  enabled: true, available: true, explicitReview: false
} as const;
const migrated = {
  outcome: "ownershipRecorded", historicalReceipt: {
    ...receipt, kind: "ownershipReceipt", ownershipSource: "verifiedLegacyMigration", recordedAt: fixture.recordedAt
  }
} as const;

it("opens the private legacy target without duplicate fields and requests one native verification", async () => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue(eligible);
  vi.mocked(service.verifyAndSaveLegacyApplication).mockResolvedValue(migrated);
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  const save = await screen.findByRole("button", { name: "Verify and save" });
  expect(screen.getByText(binding.tenantId)).toBeVisible();
  expect(screen.getByText(binding.objectId)).toBeVisible();
  expect(screen.getByText(properties.applicationId)).toBeVisible();
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(service.getProjectApplicationReviewContext).not.toHaveBeenCalled();
  expect(service.verifyAndSaveLegacyApplication).not.toHaveBeenCalled();
  await fireEvent.click(save);
  expect(await screen.findByText(/PIM saved ownership/)).toBeVisible();
  expect(service.verifyAndSaveLegacyApplication).toHaveBeenCalledExactlyOnceWith(request);
  expect(screen.queryByRole("button", { name: "Verify and save" })).toBeNull();
  expect(service.adoptProjectApplicationOwnership).not.toHaveBeenCalled();
});

it.each(["incomplete", "blocked", "pending", "unproven", "unsupported", "held"] as const)("keeps %s legacy state read only", async state => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue(
    state === "held" ? { ...eligible, available: false } : { state });
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  expect(await screen.findByText("Saved legacy application")).toBeVisible();
  expect(screen.queryByRole("button")).toBeNull();
  expect(service.verifyAndSaveLegacyApplication).not.toHaveBeenCalled();
  expect(service.getProjectApplicationReviewContext).not.toHaveBeenCalled();
});

it.each(["lost", "wrong", "uncertain"] as const)("does not retry or adopt after a %s result", async fault => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue(eligible);
  const save = vi.mocked(service.verifyAndSaveLegacyApplication);
  if (fault === "lost") save.mockRejectedValue(new Error());
  else if (fault === "wrong") save.mockResolvedValue({ ...migrated, historicalReceipt: { ...migrated.historicalReceipt, ownershipSource: "explicitlyAdopted" } });
  else save.mockResolvedValue({ outcome: "commitUncertain" });
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  await fireEvent.click(await screen.findByRole("button", { name: "Verify and save" }));
  expect(await screen.findByText(/Do not retry/)).toBeVisible();
  expect(screen.queryByRole("button")).toBeNull();
  expect(save).toHaveBeenCalledTimes(1);
  expect(service.adoptProjectApplicationOwnership).not.toHaveBeenCalled();
});

const completed = { state: "complete", target: binding, historicalReceipt: historical } as const;

it("inspects and exports only the revalidated legacy receipt on reopen", async () => {
  const lookup = vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue(completed);
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true, savedReviewEnabled: true } });
  await fireEvent.click(await screen.findByText("Historical ownership receipt"));
  expect(screen.getByText("Verified legacy migration")).toBeVisible();
  expect(screen.getByText(binding.tenantId)).toBeVisible();
  expect(screen.getByText(binding.objectId)).toBeVisible();
  expect(screen.queryByText("Verify and save")).toBeNull();
  expect(screen.queryByText("Sign in for application review")).toBeNull();
  expect(screen.queryByText("Request ownership adoption")).toBeNull();
  expect(screen.queryByText("Open a receipt")).toBeNull();
  expect(service.getProjectApplicationReviewContext).not.toHaveBeenCalled();
  const create = vi.fn<(blob: Blob) => string>().mockReturnValue("blob:history");
  const download = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  const previous = Object.getOwnPropertyDescriptor(URL, "createObjectURL");
  const revoke = Object.getOwnPropertyDescriptor(URL, "revokeObjectURL");
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: create });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: vi.fn() });
  vi.useFakeTimers();
  try {
    await fireEvent.click(screen.getByRole("button", { name: "Export historical receipt" }));
    expect(lookup).toHaveBeenCalledTimes(2);
    expect(download).toHaveBeenCalledOnce();
    expect(create.mock.calls[0][0].size).toBe(new Blob([JSON.stringify(historical, null, 2) + "\n"]).size);
    vi.runOnlyPendingTimers();
  } finally {
    vi.useRealTimers();
    if (previous) Object.defineProperty(URL, "createObjectURL", previous);
    else Reflect.deleteProperty(URL, "createObjectURL");
    if (revoke) Object.defineProperty(URL, "revokeObjectURL", revoke);
    else Reflect.deleteProperty(URL, "revokeObjectURL");
  }
  expect(service.verifyAndSaveLegacyApplication).not.toHaveBeenCalled();
});

it.each(["unproven", "changed", "lost"] as const)("refuses export after %s completion evidence", async fault => {
  const lookup = vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValueOnce(completed);
  if (fault === "unproven") lookup.mockResolvedValueOnce({ state: "unproven" });
  if (fault === "changed") lookup.mockResolvedValueOnce({ ...completed,
    historicalReceipt: { ...historical, receiptDigest: "e".repeat(64) } });
  if (fault === "lost") lookup.mockRejectedValueOnce(new Error("private-state"));
  const download = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  await fireEvent.click(await screen.findByText("Historical ownership receipt"));
  await fireEvent.click(screen.getByRole("button", { name: "Export historical receipt" }));
  expect(await screen.findByText(/could not be verified together/)).toBeVisible();
  expect(download).not.toHaveBeenCalled();
  expect(screen.queryByText("Export historical receipt")).toBeNull();
  expect(screen.queryByText("Verify and save")).toBeNull();
  expect(service.verifyAndSaveLegacyApplication).not.toHaveBeenCalled();
});

it.each(["wrongTenant", "foreignSource", "explicit"] as const)("rejects %s historical data before rendering it", async fault => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue({
    ...completed,
    target: fault === "foreignSource" ? { ...binding, sourceContractDigest: "f".repeat(64) } : binding,
    historicalReceipt: {
      ...historical,
      binding: fault === "wrongTenant" ? { ...binding, tenantId: "other" } : binding,
      ownershipSource: fault === "explicit" ? "explicitlyAdopted" : "verifiedLegacyMigration"
    }
  });
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  expect(await screen.findByText(/could not be verified together/)).toBeVisible();
  expect(screen.queryByText("Historical ownership receipt")).toBeNull();
  expect(screen.queryByText("Verify and save")).toBeNull();
});

it("discards a pending legacy receipt when switching to a new installation", async () => {
  let finish!: (value: typeof completed) => void;
  const deferred = new Promise<typeof completed>(resolve => { finish = resolve; });
  const lookup = vi.mocked(service.getProjectLegacyApplicationContext).mockReturnValueOnce(deferred).mockResolvedValue(null);
  vi.mocked(service.getProjectApplicationReviewContext).mockRejectedValue(new Error("disabled"));
  const view = render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  await waitFor(() => expect(lookup).toHaveBeenCalledOnce());
  await view.rerender({ ...props, projectPath: "/new", requiresEnabledContext: true });
  await waitFor(() => expect(service.getProjectApplicationReviewContext).toHaveBeenCalledWith("/new", props.environment));
  await act(async () => { finish(completed); await deferred; });
  expect(screen.queryByRole("region", { name: "Application ownership review" })).toBeNull();
  expect(service.verifyAndSaveLegacyApplication).not.toHaveBeenCalled();
});


it("ignores a late migration result when the project changes", async () => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValueOnce(eligible).mockResolvedValue(null);
  vi.mocked(service.getProjectApplicationReviewContext).mockRejectedValue(new Error());
  let finish!: (value: typeof migrated) => void;
  const deferred = new Promise<typeof migrated>(resolve => { finish = resolve; });
  vi.mocked(service.verifyAndSaveLegacyApplication).mockReturnValue(deferred);
  const view = render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  await fireEvent.click(await screen.findByRole("button", { name: "Verify and save" }));
  await view.rerender({ ...props, projectPath: "/other", requiresEnabledContext: true });
  await act(async () => { finish(migrated); await deferred; });
  expect(screen.queryByText(/PIM saved ownership/)).toBeNull();
  expect(screen.queryByText("Export historical receipt")).toBeNull();
});

it("independent regression probe: a partial legacy pair must not mask existing explicit recovery", async () => {
  vi.mocked(service.getProjectLegacyApplicationContext).mockResolvedValue({ state: "incomplete" });
  vi.mocked(service.getProjectApplicationReviewContext).mockRejectedValue(new Error("pending explicit checkpoint"));
  vi.mocked(service.hasPendingApplicationCheckpoint).mockResolvedValue(true);
  render(ProjectApplicationOwnership, { props: { ...props, requiresEnabledContext: true } });
  expect(await screen.findByRole("button", { name: "Inspect pending checkpoint" })).toBeVisible();
});
