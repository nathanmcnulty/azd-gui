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
  expect(calls.mock.calls).toEqual([["check_solution_update", { projectPath }]]);

  response = { state: "unknown", version: "2.0.0", releaseUrl };
  await fireEvent.click(check);
  expect(await screen.findByText(/transition from this project's saved pin is unknown/)).toBeVisible();
  expect(screen.queryByText("Breaking changes declared")).not.toBeInTheDocument();
  expect(calls.mock.calls).toEqual(Array(2).fill(["check_solution_update", { projectPath }]));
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
