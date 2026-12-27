import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./lib/bridge", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./lib/bridge")>();
  const { mockBootstrap } = await import("./lib/mock-data");
  const entry = structuredClone(mockBootstrap.catalog.entries[0]);
  entry.id = "github-private-project";
  entry.manifest = {
    schemaVersion: "1.0", prerequisites: [], connections: [],
    configuration: { groups: [{ id: "custom", title: "Custom settings", fields: [{
      id: "customRegion", environmentVariable: "DEPLOY_REGION", label: "Custom deployment region", type: "text", required: true
    }] }] }
  };
  return {
    ...actual,
    bootstrap: async () => ({ ...structuredClone(mockBootstrap), isNative: true,
      catalog: { ...mockBootstrap.catalog, entries: [] },
      projects: [{ ...mockBootstrap.projects[0], templateId: entry.id, name: "Saved GitHub deployment" }]
    }),
    inspectGitHubTemplate: vi.fn(async (repository: string, revision: string) => ({
      entry: { ...entry, title: "Updated GitHub deployment", repository, commit: revision, trusted: false, source: "external" },
      azureYamlFound: true, manifestSource: "embedded", interactiveHooks: false, warnings: []
    })),
    getProjectTemplate: async () => ({ entry, digest: "saved-contract-digest" }),
    getProjectEnvironmentValues: async () => [{
      name: "DEPLOY_REGION", value: "westus2", isSet: true, sensitive: false, declared: true, required: true
    }]
  };
});

import App from "./App.svelte";
import { inspectGitHubTemplate } from "./lib/bridge";

afterEach(() => { cleanup(); clearMocks(); vi.unstubAllGlobals(); window.localStorage.clear(); });

describe("saved project template contract", () => {
  it("reopens guided configuration without the original template in a catalog", async () => {
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: /^Projects,/ }));
    await fireEvent.click(await screen.findByRole("button", { name: /Saved GitHub deployment/ }));
    await screen.findByText("Active environment");
    await fireEvent.click(screen.getByRole("button", { name: "environments" }));
    expect(await screen.findByLabelText(/Custom deployment region/)).toHaveValue("westus2");
    expect(screen.queryByText("No manifest-defined fields")).not.toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: "overview" }));
    expect(await screen.findByText("Current path")).toBeInTheDocument();
    expect(screen.getByText("saved-contract-digest")).toBeInTheDocument();
    expect(screen.getByText(/not a publisher signature or a hash of current files/i)).toBeInTheDocument();
    expect(screen.getByText(/current files are not compared with the saved contract/i)).toBeInTheDocument();
  });

  it("inspects a selected release commit and asks for a fresh project destination", async () => {
    const preparation = { repository: "https://github.com/example/azd-example", revision: "b".repeat(40) };
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: /^Projects,/ }));
    await fireEvent.click(await screen.findByRole("button", { name: /Saved GitHub deployment/ }));
    await screen.findByText("Active environment");
    vi.stubGlobal("isTauri", true);
    mockIPC((command) => {
      if (command === "check_solution_update") return {
        state: "unknown", version: "2.0.0",
        releaseUrl: "https://github.com/example/azd-example/releases/tag/v2.0.0",
        preparation
      };
      throw new Error(`Unexpected IPC in this test: ${command}`);
    });
    await fireEvent.click(screen.getByRole("button", { name: "Check for solution updates" }));
    const configure = await screen.findByRole("button", { name: "Configure release as a new project" });
    expect(inspectGitHubTemplate).not.toHaveBeenCalled();
    await fireEvent.click(configure);
    expect(inspectGitHubTemplate).toHaveBeenCalledExactlyOnceWith(preparation.repository, preparation.revision);
    const destination = await screen.findByLabelText(/New project destination/);
    expect(destination).toHaveValue("");
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    await fireEvent.input(destination, { target: { value: "C:/Projects/fresh-release" } });
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(await screen.findByRole("heading", { name: "Updated GitHub deployment" })).toBeVisible();
    expect(screen.getByRole("checkbox", { name: /I reviewed this source/ })).not.toBeChecked();
    expect(inspectGitHubTemplate).toHaveBeenCalledTimes(1);
  });
});
