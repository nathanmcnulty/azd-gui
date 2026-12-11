import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import ProjectComponentProvenance from "./ProjectComponentProvenance.svelte";
import type { CatalogEntry } from "../lib/types";
import type { ComponentUpdates } from "../lib/component-updates";
import type { ComponentProvenanceRead, ComponentStatus } from "../lib/component-provenance";

const readComponents = vi.hoisted(() => vi.fn());
const readTemplateComponents = vi.hoisted(() => vi.fn());
const openExternalUrl = vi.hoisted(() => vi.fn());
vi.mock("../lib/bridge", () => ({
  getProjectComponentProvenance: readComponents,
  getTemplateComponentProvenance: readTemplateComponents,
  openExternalUrl
}));
const readUpdates = vi.hoisted(() => vi.fn().mockResolvedValue({ state: "unavailable", checkedAt: null, updates: [] }));
vi.mock("../lib/component-updates", () => ({ checkComponentUpdates: readUpdates }));
afterEach(() => { cleanup(); readComponents.mockReset(); readTemplateComponents.mockReset(); openExternalUrl.mockReset(); readUpdates.mockClear(); });

const project = { id: "sample", name: "Sample", path: "C:\\Projects\\sample", environment: "dev", state: "ready" } as const;
const absent: ComponentProvenanceRead = { state: "notFound", unknownMetadata: false, components: [] };
const result = (status: ComponentStatus = "verified"): ComponentProvenanceRead => ({
  state: "available", manifestVersion: "1.0", unknownMetadata: false,
  components: [{ id: "deployment-validation", version: "1.2.3-preview", sourceRepository: "https://example.com/private/source",
    sourceRevision: "0123456789abcdef0123456789abcdef01234567", status, unknownMetadata: false,
    files: [{ source: "components/engine.psm1", target: "scripts/vendor/engine.psm1", sha256: "a".repeat(64), status }] }]
});

const pimEntry = {
  id: "pim-pilot", source: "bundled", trusted: true,
  repository: "https://github.com/nathanmcnulty/azd-pim",
  commit: "48bdbadb6a02c06fb4144e616ed9562b905b36ec"
} as CatalogEntry;
const pimProject = { ...project, templateId: pimEntry.id, revision: pimEntry.commit };

describe("local component provenance", () => {
  it("opens only the reviewed guide and leaves modified managed files visible", async () => {
    readComponents.mockResolvedValue(result("modified"));
    openExternalUrl.mockResolvedValue(undefined);
    render(ProjectComponentProvenance, { project: pimProject, projectEntry: pimEntry });
    expect(openExternalUrl).not.toHaveBeenCalled();
    await fireEvent.click(await screen.findByRole("button", { name: "Open update guide" }));
    expect(openExternalUrl).toHaveBeenCalledExactlyOnceWith(
      "https://github.com/nathanmcnulty/azd-pim/blob/9fd616afe7b278df7a91faa015b6cb6bb32d57dc/docs/component-updates.md"
    );
    expect(screen.getAllByText("Modified")).toHaveLength(2);
    expect(readComponents).toHaveBeenCalledExactlyOnceWith(pimProject.path);
  });

  it.each([
    { project: { ...pimProject, revision: "b".repeat(40) }, projectEntry: pimEntry },
    { project: pimProject, projectEntry: { ...pimEntry, trusted: false } },
    { project: pimProject, projectEntry: { ...pimEntry, repository: "https://example.org/azd-pim" } }
  ])("omits the guide for a different or untrusted source", async (props) => {
    readComponents.mockResolvedValue(result());
    render(ProjectComponentProvenance, props);
    await screen.findByRole("article", { name: "Component deployment-validation" });
    expect(screen.queryByRole("button", { name: "Open update guide" })).not.toBeInTheDocument();
    expect(openExternalUrl).not.toHaveBeenCalled();
  });

  it("reports a browser failure without exposing the underlying error", async () => {
    readComponents.mockResolvedValue(result());
    openExternalUrl.mockRejectedValue(new Error("private browser detail"));
    render(ProjectComponentProvenance, { project: pimProject, projectEntry: pimEntry });
    await fireEvent.click(await screen.findByRole("button", { name: "Open update guide" }));
    expect(await screen.findByText("Could not open the update guide.")).toBeInTheDocument();
    expect(screen.queryByText("private browser detail")).not.toBeInTheDocument();
  });

  it("adds no visible panel when the optional lock is absent", async () => {
    readComponents.mockResolvedValue(absent);
    const view = render(ProjectComponentProvenance, { project });
    await waitFor(() => expect(readComponents).toHaveBeenCalledWith(project.path));
    expect(view.container.childElementCount).toBe(0);
    expect(view.container.textContent).toBe("");
  });

  it("shows exact installed provenance and managed hashes without a source link or sync action", async () => {
    readComponents.mockResolvedValue(result());
    render(ProjectComponentProvenance, { project });
    const component = await screen.findByRole("article", { name: "Component deployment-validation" });
    expect(within(component).getByText("1.2.3-preview")).toBeInTheDocument();
    expect(within(component).getByText("0123456789abcdef0123456789abcdef01234567")).toBeInTheDocument();
    expect(within(component).getByText("a".repeat(64))).toBeInTheDocument();
    expect(within(component).getAllByText("Verified")).toHaveLength(2);
    expect(screen.getByText(/Solution-owned extensions are outside/)).toBeInTheDocument();
    expect(screen.getByText(/does not authenticate its source/)).toBeInTheDocument();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /sync|deploy/i })).not.toBeInTheDocument();
  });

  it.each(["modified", "missing", "unsupported"] as const)("distinguishes %s managed files", async (status) => {
    readComponents.mockResolvedValue(result(status));
    render(ProjectComponentProvenance, { project });
    const component = await screen.findByRole("article", { name: "Component deployment-validation" });
    expect(within(component).getAllByText(status[0].toUpperCase() + status.slice(1))).toHaveLength(2);
    expect(screen.queryByText("Verified")).not.toBeInTheDocument();
  });

  it("keeps local provenance visible while checking, then shows stale breaking information and allows manual refresh", async () => {
    let finish!: (result: ComponentUpdates) => void;
    readUpdates.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    readComponents.mockResolvedValue(result());
    render(ProjectComponentProvenance, { project });

    const button = await screen.findByRole("button", { name: "Check for updates" });
    expect(screen.getByRole("article", { name: "Component deployment-validation" })).toBeInTheDocument();
    expect(button).toBeDisabled();
    await fireEvent.click(button);
    expect(readComponents).toHaveBeenCalledTimes(1);
    expect(readUpdates).toHaveBeenCalledTimes(1);
    await act(() => finish({
      state: "stale", checkedAt: "2026-11-23T10:00:00Z",
      updates: [{ id: "deployment-validation", state: "updateAvailable", version: "2.0.1",
        compatibility: "breaking", complete: false, historyIncomplete: true, breakingVersions: ["2.0.0"],
        migrationNotes: ["Upgrade to PowerShell 7.6."] }]
    }));
    expect(screen.getByText(/Update information is stale/)).toBeInTheDocument();
    expect(screen.getByText("Breaking changes declared in 2.0.0.").querySelector("svg")).toBeInTheDocument();
    expect(screen.getByText("Upgrade to PowerShell 7.6.")).toBeInTheDocument();
    expect(screen.getByText(/Compatibility information is incomplete/)).toBeInTheDocument();
    await fireEvent.click(button);
    expect(readUpdates).toHaveBeenLastCalledWith(result().components, true);
    expect(await screen.findByText("Update information is unavailable for this component.")).toBeInTheDocument();
  });

  it("rereads the installed pin before a manual update check", async () => {
    let resolveLock!: (data: ComponentProvenanceRead) => void;
    const installed = result();
    const updated = result("modified");
    updated.components[0].version = "2.0.1";
    updated.components[0].sourceRevision = "b".repeat(40);
    readComponents.mockResolvedValueOnce(installed);
    readUpdates.mockResolvedValueOnce({
      state: "fresh", checkedAt: new Date().toISOString(),
      updates: [{
        id: installed.components[0].id, state: "updateAvailable", version: "2.0.1",
        compatibility: "breaking", complete: true, historyIncomplete: false,
        breakingVersions: ["2.0.0"], migrationNotes: []
      }]
    });
    render(ProjectComponentProvenance, { project });

    await screen.findByText("Breaking changes declared in 2.0.0.");
    readComponents.mockImplementationOnce(() => new Promise((resolve) => { resolveLock = resolve; }));
    await fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));

    expect(readComponents).toHaveBeenCalledTimes(2);
    expect(readComponents).toHaveBeenLastCalledWith(project.path);
    expect(readUpdates).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("Breaking changes declared in 2.0.0.")).not.toBeInTheDocument();

    await act(() => resolveLock(updated));
    await waitFor(() => expect(readUpdates).toHaveBeenLastCalledWith(updated.components, true));
    const component = screen.getByRole("article", { name: "Component deployment-validation" });
    expect(within(component).getByText("2.0.1")).toBeInTheDocument();
    expect(within(component).getAllByText("Modified")).toHaveLength(2);
    expect(within(component).getByText("b".repeat(40))).toBeInTheDocument();
  });

  it("does not check a cached pin after the lock is removed", async () => {
    readComponents.mockResolvedValueOnce(result());
    render(ProjectComponentProvenance, { project });
    const button = await screen.findByRole("button", { name: "Check for updates" });
    await waitFor(() => expect(button).toBeEnabled());
    readComponents.mockResolvedValueOnce(absent);
    await fireEvent.click(button);

    await waitFor(() => expect(screen.queryByText("Shared components")).not.toBeInTheDocument());
    expect(readComponents).toHaveBeenCalledTimes(2);
    expect(readUpdates).toHaveBeenCalledTimes(1);
  });

  it("rechecks the inspected template binding before using its installed pins", async () => {
    const template = { sourcePath: "C:\\Templates\\fixture", contentDigest: "d".repeat(64) };
    readTemplateComponents.mockResolvedValueOnce(result());
    render(ProjectComponentProvenance, { template });
    const button = await screen.findByRole("button", { name: "Check for updates" });
    await waitFor(() => expect(button).toBeEnabled());

    readTemplateComponents.mockRejectedValueOnce(new Error("stale-source-marker"));
    await fireEvent.click(button);

    expect(await screen.findByText("Unsupported component metadata")).toBeInTheDocument();
    expect(readTemplateComponents.mock.calls).toEqual([[template], [template]]);
    expect(readComponents).not.toHaveBeenCalled();
    expect(readUpdates).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/stale-source-marker/)).not.toBeInTheDocument();
  });

  it("labels future and unknown metadata without inventing update availability", async () => {
    readComponents.mockResolvedValueOnce({ ...absent, state: "unsupported", reason: "manifestVersion", manifestVersion: "2.0" });
    render(ProjectComponentProvenance, { project });
    expect(await screen.findByText("Unsupported component metadata")).toBeInTheDocument();
    expect(screen.getByText("Manifest version: 2.0")).toBeInTheDocument();
    readComponents.mockResolvedValueOnce({ ...result(), unknownMetadata: true });
    await fireEvent.click(screen.getByRole("button", { name: "Refresh components" }));
    expect(await screen.findByText(/Additional metadata is unsupported/)).toBeInTheDocument();
  });

  it("renders untrusted source metadata only as inert text", async () => {
    const data = result();
    data.components[0].sourceRepository = "javascript:alert('<img src=x onerror=alert(1)>')";
    readComponents.mockResolvedValue(data);
    render(ProjectComponentProvenance, { project });
    expect(await screen.findByText(data.components[0].sourceRepository)).toBeInTheDocument();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(document.querySelector("img")).toBeNull();
  });

  it("clears stale provenance immediately on project change and ignores old responses", async () => {
    let resolveOld!: (data: ComponentProvenanceRead) => void;
    readComponents.mockResolvedValueOnce(result());
    const view = render(ProjectComponentProvenance, { project });
    await screen.findByText("Shared components");
    readComponents.mockImplementationOnce(() => new Promise((resolve) => { resolveOld = resolve; }));
    await fireEvent.click(screen.getByRole("button", { name: "Refresh components" }));
    expect(screen.getByRole("button", { name: "Refresh components" })).toBeDisabled();
    readComponents.mockResolvedValueOnce(absent);
    await view.rerender({ project: { ...project, path: "C:\\Projects\\other" } });
    await waitFor(() => expect(readComponents).toHaveBeenLastCalledWith("C:\\Projects\\other"));
    expect(screen.queryByText("Shared components")).not.toBeInTheDocument();
    await act(() => resolveOld(result("modified")));
    expect(screen.queryByText("Shared components")).not.toBeInTheDocument();
  });

  it("ignores update information for the previous project", async () => {
    let finish!: (result: ComponentUpdates) => void;
    readUpdates.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    readComponents.mockResolvedValueOnce(result());
    const view = render(ProjectComponentProvenance, { project });
    await screen.findByText(/Checking shared component updates/);

    readComponents.mockResolvedValueOnce(result("modified"));
    await view.rerender({ project: { ...project, path: "C:\\Projects\\other" } });
    expect(await screen.findByText("Update information is unavailable for this component.")).toBeInTheDocument();
    await act(() => finish({ state: "stale", checkedAt: "2026-11-23T10:00:00Z", updates: [] }));
    expect(screen.queryByText(/Update information is stale/)).not.toBeInTheDocument();
  });

  it("ignores completion after unmount and hides raw read errors", async () => {
    let reject!: (error: Error) => void;
    readComponents.mockImplementationOnce(() => new Promise((_, rejectPromise) => { reject = rejectPromise; }));
    const view = render(ProjectComponentProvenance, { project });
    await waitFor(() => expect(readComponents).toHaveBeenCalled());
    view.unmount();
    await act(() => reject(new Error("secret-path-marker")));
    expect(screen.queryByText(/secret-path-marker/)).not.toBeInTheDocument();
    readComponents.mockRejectedValueOnce(new Error("secret-path-marker"));
    render(ProjectComponentProvenance, { project });
    expect(await screen.findByText("Unsupported component metadata")).toBeInTheDocument();
    expect(screen.queryByText(/secret-path-marker/)).not.toBeInTheDocument();
  });
});
