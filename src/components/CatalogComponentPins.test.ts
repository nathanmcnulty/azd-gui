import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import CatalogComponentPins from "./CatalogComponentPins.svelte";
import * as bridge from "../lib/bridge";
import * as componentUpdates from "../lib/component-updates";
import { bundledCatalog } from "../lib/mock-data";
import type { CatalogEntry } from "../lib/types";

const deploymentCheck = bundledCatalog.entries.find(({ id }) => id === "deployment-check")!;

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

it("shows the bundled lock declaration for the exact reviewed template", () => {
  render(CatalogComponentPins, { entry: deploymentCheck });
  const panel = screen.getByRole("region", { name: "Declared template components" });
  expect(panel).toHaveTextContent("deployment-validation");
  expect(panel).toHaveTextContent("0.3.2");
  expect(panel).toHaveTextContent("eb8340a433cf1fe4ab75251ce369e3d58a9bd636");
  expect(panel).toHaveTextContent("Local file integrity requires checking a registered project");
  expect(panel).not.toHaveTextContent("Verified");
});

it("switches to Maester's exact lock and clears it for a different template path", async () => {
  const maester = bundledCatalog.entries.find(({ id }) => id === "maester-automation")!;
  const { rerender } = render(CatalogComponentPins, { entry: deploymentCheck });
  await rerender({ entry: maester });

  const panel = screen.getByRole("region", { name: "Declared template components" });
  const declarations = [
    ["graph-delegated-authentication", "1.3.0"],
    ["maester-azd-hooks", "1.1.0"],
    ["maester-caddy-viewer", "1.0.0"],
    ["maester-report-webapp", "0.2.0"]
  ];
  expect(within(panel).getAllByRole("article")).toHaveLength(declarations.length);
  for (const [name, version] of declarations) {
    expect(within(panel).getByRole("article", { name })).toHaveTextContent(version);
  }
  expect(maester.commit).toBe("065d4caa99e02281a8480c99a450defb9ad0d2ea");
  expect(within(panel).getByRole("article", { name: "maester-caddy-viewer" }))
    .toHaveTextContent("60eed63d9df704d3405548f7ad28ccb9756bb019");
  expect(panel).not.toHaveTextContent("0.3.2");
  expect(panel).not.toHaveTextContent("Verified");

  const job = bundledCatalog.entries.find(({ id }) => id === "maester-containerappjob")!;
  expect(job.commit).toBe("402a999d7cfdfb1e90f269b1f3fbd7855088a4df");
  await rerender({ entry: job });
  const jobViewer = within(panel).getByRole("article", { name: "maester-caddy-viewer" });
  expect(jobViewer).toHaveTextContent("2.0.0");
  expect(jobViewer).toHaveTextContent("8ad18001486bb4bb4eb96de73cc97f91d43b885d");

  await rerender({ entry: { ...job, commit: "8af8e1074ef01f56de458fce9e7f22f5925d5df4" } });
  expect(within(panel).getByRole("article", { name: "maester-caddy-viewer" }))
    .toHaveTextContent("97adb207ac9dfc3410223e1815f018847daa2138");

  await rerender({ entry: { ...maester, commit: "5c17b3b92711df7cd6669648894aa205b731540b" } });
  expect(within(panel).getByRole("article", { name: "maester-caddy-viewer" }))
    .toHaveTextContent("bda2dbc1aa249b4447b2a422862b98845f942da9");

  await rerender({ entry: { ...maester, commit: "691100f37460b36df45109d03468769762ce1955" } });
  expect(within(panel).getByRole("article", { name: "maester-caddy-viewer" })).toHaveTextContent("0.2.2");

  await rerender({ entry: { ...maester, commit: "b0e2c791e567dde86cff5effb903b040fc663b06" } });
  expect(within(panel).getByRole("article", { name: "maester-azd-hooks" })).toHaveTextContent("1.0.0");

  await rerender({ entry: { ...maester, subdirectory: "container-app-job" } });
  expect(screen.queryByRole("region", { name: "Declared template components" })).not.toBeInTheDocument();
});

it("withholds the PIM guide when the selected source is no longer the reviewed artifact", async () => {
  const pilot = bundledCatalog.entries.find(({ id }) => id === "pim-pilot")!;
  const { rerender } = render(CatalogComponentPins, { entry: pilot });
  expect(screen.getByRole("button", { name: "Open update guide" })).toBeInTheDocument();

  for (const entry of [
    { ...pilot, source: "external" as const },
    { ...pilot, trusted: false },
    { ...pilot, commit: "0".repeat(40) },
    { ...pilot, subdirectory: "another-solution" },
    deploymentCheck
  ]) {
    await rerender({ entry });
    expect(screen.queryByRole("button", { name: "Open update guide" })).not.toBeInTheDocument();
  }
});

it("reports a browser opening failure in the current guide panel", async () => {
  const pilot = bundledCatalog.entries.find(({ id }) => id === "pim-pilot")!;
  vi.spyOn(bridge, "openExternalUrl").mockRejectedValue(new Error("Browser unavailable"));
  render(CatalogComponentPins, { entry: pilot });

  await fireEvent.click(screen.getByRole("button", { name: "Open update guide" }));

  expect(await screen.findByRole("alert")).toHaveTextContent("Could not open the update guide.");
});

const mismatches: [string, Partial<CatalogEntry>][] = [
  ["an external entry with matching repository and revision", { source: "external" }],
  ["an unreviewed entry", { trusted: false }],
  ["another catalog entry", { id: "another-example" }],
  ["a different repository", { repository: "https://github.com/nathanmcnulty/azd-myworkid" }],
  ["a different revision", { commit: "0000000000000000000000000000000000000000" }],
  ["a different template path", { subdirectory: "examples/other-template" }]
];

it.each(mismatches)("withholds the declaration for %s", (_scenario, fields) => {
  render(CatalogComponentPins, { entry: { ...deploymentCheck, ...fields } });
  expect(screen.queryByRole("region", { name: "Declared template components" })).not.toBeInTheDocument();
});

it("checks the exact Maester pins on open and supports a live breaking-update refresh", async () => {
  const maester = bundledCatalog.entries.find(({ id }) => id === "maester-automation")!;
  const fresh: componentUpdates.ComponentUpdates = {
    state: "fresh",
    checkedAt: new Date().toISOString(),
    updates: [
      { id: "graph-delegated-authentication", state: "noNewer", version: null, compatibility: "unknown",
        complete: true, historyIncomplete: false, breakingVersions: [], migrationNotes: [] },
      { id: "maester-azd-hooks", state: "updateAvailable", version: "2.0.0", compatibility: "breaking",
        complete: true, historyIncomplete: false, breakingVersions: ["2.0.0"],
        migrationNotes: ["Upgrade the host to PowerShell 7.6 before adopting this version."] },
      { id: "maester-caddy-viewer", state: "noNewer", version: null, compatibility: "unknown",
        complete: true, historyIncomplete: false, breakingVersions: [], migrationNotes: [] },
      { id: "maester-report-webapp", state: "noNewer", version: null, compatibility: "unknown",
        complete: true, historyIncomplete: false, breakingVersions: [], migrationNotes: [] }
    ]
  };
  const check = vi.spyOn(componentUpdates, "checkComponentUpdates").mockResolvedValue(fresh);
  const { rerender } = render(CatalogComponentPins, { entry: maester });
  expect(await screen.findByText("Breaking changes declared in 2.0.0.")).toBeInTheDocument();
  expect(screen.getByText("Upgrade the host to PowerShell 7.6 before adopting this version.")).toBeInTheDocument();
  expect(check).toHaveBeenNthCalledWith(1, expect.arrayContaining([
    expect.objectContaining({ id: "maester-azd-hooks", version: "1.1.0",
      sourceRevision: "867ff96cf4fa2eff930ed5dedc46f9cb3b952047" })
  ]), false);
  await fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
  await waitFor(() => expect(check).toHaveBeenNthCalledWith(2, expect.any(Array), true));
  await rerender({ entry: { ...maester, trusted: false } });
  expect(screen.queryByText("Breaking changes declared in 2.0.0.")).not.toBeInTheDocument();
  expect(check).toHaveBeenCalledTimes(2);
});
it("ignores an update result after leaving the reviewed template", async () => {
  const maester = bundledCatalog.entries.find(({ id }) => id === "maester-automation")!;
  let resolve!: (value: componentUpdates.ComponentUpdates) => void;
  vi.spyOn(componentUpdates, "checkComponentUpdates").mockReturnValueOnce(
    new Promise((done) => { resolve = done; })
  ).mockResolvedValue({ state: "unavailable", checkedAt: null, updates: [] });
  const { rerender } = render(CatalogComponentPins, { entry: maester });
  await rerender({ entry: deploymentCheck });
  resolve({
    state: "fresh", checkedAt: new Date().toISOString(), updates: [{
      id: "deployment-validation", state: "updateAvailable", version: "99.0.0",
      compatibility: "breaking", complete: true, historyIncomplete: false,
      breakingVersions: ["99.0.0"], migrationNotes: []
    }]
  });
  await waitFor(() => expect(screen.getByText("Update information is unavailable.")).toBeInTheDocument());
  expect(screen.queryByText("99.0.0")).not.toBeInTheDocument();
});
