import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App.svelte";
import * as bridge from "./lib/bridge";
import { mockBootstrap } from "./lib/mock-data";
import * as pimPlan from "./lib/pim-plan";
import * as pimRoles from "./lib/pim-roles";
import type { CatalogEntry } from "./lib/types";

const nativeSource = vi.hoisted(() => ({ commitOverride: "" }));
vi.mock("../src-tauri/pim-template/source.json", async (importOriginal) => {
  const { default: source } = await importOriginal<{ default: typeof import("../src-tauri/pim-template/source.json") }>();
  return { default: { ...source, get commit() { return nativeSource.commitOverride || source.commit; } } };
});

const pilot = mockBootstrap.catalog.entries.find(({ id }) => id === "pim-pilot")!;

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  nativeSource.commitOverride = "";
  window.localStorage.clear();
});

async function openCatalog(entry: CatalogEntry) {
  vi.spyOn(bridge, "bootstrap").mockResolvedValue({
    ...structuredClone(mockBootstrap),
    catalog: { ...mockBootstrap.catalog, entries: [entry] }
  });
  vi.spyOn(bridge, "onOperationEvent").mockResolvedValue(() => {});
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: /browse catalog/i }));
}

async function openPilot(entry: CatalogEntry) {
  await openCatalog(entry);
  await fireEvent.click(await screen.findByRole("button", { name: /configure pim pilot/i }));
  await screen.findByRole("heading", { name: "Selected-role PIM pilot" });
}

it.each([null, undefined])("shows the reviewed source template's PIM pins before sign-in (root=%s)", async (subdirectory) => {
  const connect = vi.spyOn(pimPlan, "connectPimPlan");
  const refreshRoles = vi.spyOn(pimRoles, "refreshPimRoles");
  const provenance = vi.spyOn(bridge, "getProjectComponentProvenance");

  await openPilot({ ...pilot, subdirectory });

  const panel = screen.getByRole("region", { name: "Declared template components" });
  expect(panel).toHaveTextContent("graph-delegated-authentication");
  expect(panel).toHaveTextContent("flex-scheduled-poller-host");
  expect(panel).toHaveTextContent("Local file integrity requires checking a registered project");
  expect(panel).not.toHaveTextContent("Verified");
  const effects = screen.getByRole("region", { name: "Native PIM planning effects" });
  expect(effects).toHaveTextContent("uses Microsoft Graph reads and skips saved deployment state");
  expect(effects).toHaveTextContent("whether retrying a previous application is safe");
  expect(effects).toHaveTextContent("Live tenant state is unknown");
  expect(effects.querySelector("a, button, form")).toBeNull();
  expect(effects.compareDocumentPosition(screen.getByRole("group", { name: "Graph identity" })))
    .toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  expect(connect).not.toHaveBeenCalled();
  expect(refreshRoles).not.toHaveBeenCalled();
  expect(provenance).not.toHaveBeenCalled();
});

it("opens only the pinned producer guide on explicit action", async () => {
  const open = vi.spyOn(bridge, "openExternalUrl").mockResolvedValue(undefined);
  const connect = vi.spyOn(pimPlan, "connectPimPlan");
  const refreshRoles = vi.spyOn(pimRoles, "refreshPimRoles");

  await openPilot(pilot);
  const guideButton = screen.getByRole("button", { name: "Open update guide" });
  expect(open).not.toHaveBeenCalled();

  await fireEvent.click(guideButton);
  expect(open).toHaveBeenCalledExactlyOnceWith(
    "https://github.com/nathanmcnulty/azd-pim/blob/9fd616afe7b278df7a91faa015b6cb6bb32d57dc/docs/component-updates.md"
  );
  expect(connect).not.toHaveBeenCalled();
  expect(refreshRoles).not.toHaveBeenCalled();
});

it("withholds the declaration when the catalog and native PIM pins differ", async () => {
  nativeSource.commitOverride = "0".repeat(40);
  await openPilot(pilot);

  expect(screen.queryByRole("region", { name: "Declared template components" })).not.toBeInTheDocument();
  expectUnknownPlanningEffects();
});

function expectUnknownPlanningEffects() {
  const effects = screen.getByRole("region", { name: "Native PIM planning effects" });
  expect(effects).toHaveTextContent("Reviewed planning effects are unavailable for this source");
  expect(effects).toHaveTextContent("Live tenant state is unknown");
  expect(effects).not.toHaveTextContent("uses Microsoft Graph reads");
}

it.each([
  { commit: "0".repeat(40) },
  { repository: "https://github.com/example/azd-pim" },
  { subdirectory: "examples/pim" },
  { trusted: false }
])("withholds reviewed planning effects for catalog mismatch %j", async (override) => {
  await openPilot({ ...pilot, ...override });
  expectUnknownPlanningEffects();
});

it("withholds the warning when both sources advance to the same unreviewed pin", async () => {
  nativeSource.commitOverride = "0".repeat(40);
  await openPilot({ ...pilot, commit: nativeSource.commitOverride });
  expectUnknownPlanningEffects();
});

it("keeps an external entry with the same source coordinates on the generic route", async () => {
  await openCatalog({ ...pilot, source: "external" });
  await fireEvent.click(await screen.findByRole("button", { name: /configure deployment/i }));
  expect(screen.queryByRole("region", { name: "Native PIM planning effects" })).not.toBeInTheDocument();
});
