import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import ProjectSolutionUpdate from "./ProjectSolutionUpdate.svelte";

afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

it("checks only on request and displays each publisher-declared change independently", async () => {
  const projectPath = "C:/Projects/fixture";
  const releaseUrl = "https://github.com/example/azd-example/releases/tag/v2.0.0";
  let response: object = {
    state: "available", version: "2.0.0", releaseUrl,
    transition: {
      from: "1.0.0", breaking: true, permissionsChanged: true, configurationChanged: true,
      notes: "Review tenant consent and set the new configuration value."
    }
  };
  const calls = vi.fn((_command: string, _args?: unknown) => response);
  vi.stubGlobal("isTauri", true);
  mockIPC(calls);
  render(ProjectSolutionUpdate, { projectPath });

  const check = screen.getByRole("button", { name: "Check for solution updates" });
  expect(calls).not.toHaveBeenCalled();
  await fireEvent.click(check);
  expect(await screen.findByText("Breaking changes declared")).toBeVisible();
  expect(screen.getByText("Permission changes declared")).toBeVisible();
  expect(screen.getByText("Configuration changes declared")).toBeVisible();
  expect(screen.getByText("Review tenant consent and set the new configuration value.")).toBeVisible();
  expect(screen.getByRole("button", { name: "Open release on GitHub" })).toBeVisible();
  expect(calls.mock.calls).toEqual([["check_solution_update", { projectPath, includeLegacy: true }]]);

  response = { state: "unknown", version: "2.0.0", releaseUrl };
  await fireEvent.click(check);
  expect(await screen.findByText(/transition from this project's saved pin is unknown/)).toBeVisible();
  expect(screen.queryByText("Breaking changes declared")).not.toBeInTheDocument();
  expect(calls.mock.calls).toEqual(Array(2).fill(["check_solution_update", { projectPath, includeLegacy: true }]));
});

it("opens preparation only when explicitly requested and passes the exact release commit", async () => {
  const preparation = { repository: "https://github.com/example/azd-example", revision: "a".repeat(40) };
  const inspect = vi.fn(async (_template: typeof preparation) => {});
  vi.stubGlobal("isTauri", true);
  mockIPC(() => ({
    state: "unknown", version: "2.0.0",
    releaseUrl: "https://github.com/example/azd-example/releases/tag/v2.0.0",
    preparation
  }));
  render(ProjectSolutionUpdate, { projectPath: "C:/Projects/original", onPrepare: inspect });

  await fireEvent.click(screen.getByRole("button", { name: "Check for solution updates" }));
  const configure = await screen.findByRole("button", { name: "Configure release as a new project" });
  expect(inspect).not.toHaveBeenCalled();
  await fireEvent.click(configure);
  expect(inspect).toHaveBeenCalledExactlyOnceWith(preparation);
});

it("shows an untagged CLI pilot transition as unknown and offers local upgrade guidance", async () => {
  vi.stubGlobal("isTauri", true);
  mockIPC(() => ({
    state: "unknown", version: "2.0.0",
    releaseUrl: "https://github.com/example/azd-example/releases/tag/v2.0.0"
  }));
  render(ProjectSolutionUpdate, { projectPath: "C:/Projects/local-pilot", cliAssisted: true });
  await fireEvent.click(screen.getByRole("button", { name: "Check for solution updates" }));
  expect(await screen.findByText(/local commit without a matching published release tag/i)).toBeVisible();
  expect(screen.queryByRole("button", { name: "Configure release as a new project" })).not.toBeInTheDocument();
});

it("previews, discards, and applies only the reviewed upgrade, surfacing conflicts", async () => {
  const upgraded = vi.fn();
  const projectPath = "C:/Projects/local-pilot";
  const project = { id: "pilot", name: "Pilot", path: projectPath, revision: "2".repeat(40), state: "ready" };
  const pilotUpgrade = { fromTag: "v1.0.0", fromRevision: "1".repeat(40), toTag: "v2.0.0", toRevision: project.revision };
  let conflict = true;
  const rpc = vi.fn((command: string) => {
    switch (command) {
      case "check_solution_update": return {
        state: "available", version: "2.0.0", releaseUrl: "https://github.com/example/pilot/releases/tag/v2.0.0",
        transition: { from: "1.0.0", breaking: false, permissionsChanged: true, configurationChanged: false, notes: "Review consent changes." },
        pilotUpgrade
      };
      case "preview_pilot_upgrade":
        if (conflict) throw new Error("Patch does not apply to README.md");
        return { id: "reviewed-upgrade", output: "2 files changed" };
      case "discard_pilot_upgrade": return null;
      case "apply_pilot_upgrade": return { project, version: "2.0.0" };
      default: throw new Error("Unexpected operation");
    }
  });
  vi.stubGlobal("isTauri", true);
  mockIPC(rpc);
  render(ProjectSolutionUpdate, { projectPath, onUpgraded: upgraded });
  await fireEvent.click(screen.getByRole("button", { name: "Check for solution updates" }));
  expect(await screen.findByText("Review consent changes.")).toBeVisible();
  expect(screen.queryByRole("button", { name: "Review and apply upgrade" })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("button", { name: "Preview local upgrade" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Patch does not apply");
  expect(upgraded).not.toHaveBeenCalled();

  conflict = false;
  await fireEvent.click(screen.getByRole("button", { name: "Preview local upgrade" }));
  expect(await screen.findByLabelText("Upgrade preview")).toHaveTextContent("2 files changed");
  await fireEvent.click(screen.getByRole("button", { name: "Discard upgrade preview" }));
  expect(screen.queryByRole("button", { name: "Review and apply upgrade" })).not.toBeInTheDocument();
  expect(rpc).toHaveBeenCalledWith("discard_pilot_upgrade", { previewId: "reviewed-upgrade" });

  await fireEvent.click(screen.getByRole("button", { name: "Preview local upgrade" }));
  await fireEvent.click(await screen.findByRole("button", { name: "Review and apply upgrade" }));
  expect(rpc).toHaveBeenLastCalledWith("apply_pilot_upgrade", { previewId: "reviewed-upgrade" });
  expect(upgraded).toHaveBeenCalledExactlyOnceWith(project, "2.0.0");
  expect(rpc.mock.calls.map(([command]) => command)).toEqual([
    "check_solution_update", "preview_pilot_upgrade", "preview_pilot_upgrade",
    "discard_pilot_upgrade", "preview_pilot_upgrade", "apply_pilot_upgrade"
  ]);
});

it("discards a cancelled in-flight preview as soon as native preparation finishes", async () => {
  vi.stubGlobal("isTauri", true);
  let complete = (_value: { id: string; output: string }) => {};
  const pending = new Promise<{ id: string; output: string }>((resolve) => { complete = resolve; });
  const rpc = vi.fn((command: string) => {
    if (command === "preview_pilot_upgrade") return pending;
    if (command === "discard_pilot_upgrade") return null;
    if (command !== "check_solution_update") throw new Error("Unexpected operation");
    return {
      state: "available", version: "2.0.0", releaseUrl: "https://github.com/example/pilot/releases/tag/v2.0.0",
      transition: { from: "1.0.0", breaking: false, permissionsChanged: false, configurationChanged: false, notes: "Upgrade available." },
      pilotUpgrade: { fromTag: "v1.0.0", fromRevision: "1".repeat(40), toTag: "v2.0.0", toRevision: "2".repeat(40) }
    };
  });
  mockIPC(rpc);
  const upgraded = vi.fn();
  render(ProjectSolutionUpdate, { projectPath: "C:/Projects/cancelled", onUpgraded: upgraded });
  await fireEvent.click(screen.getByRole("button", { name: "Check for solution updates" }));
  await fireEvent.click(await screen.findByRole("button", { name: "Preview local upgrade" }));
  await fireEvent.click(await screen.findByRole("button", { name: "Cancel preview" }));
  complete({ id: "late-preview", output: "This result should be discarded." });
  await screen.findByRole("button", { name: "Preview local upgrade" });
  expect(screen.queryByRole("button", { name: "Review and apply upgrade" })).not.toBeInTheDocument();
  expect(rpc).toHaveBeenLastCalledWith("discard_pilot_upgrade", { previewId: "late-preview" });
  expect(upgraded).not.toHaveBeenCalled();
});
