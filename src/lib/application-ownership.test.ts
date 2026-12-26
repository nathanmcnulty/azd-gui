import { invoke, isTauri } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import {
  getProjectLegacyApplicationContext, verifyAndSaveLegacyApplication, confirmProjectApplicationReview, getProjectApplicationReviewContext, selectProjectApplicationDeployment, verifyProjectApplication
} from "./application-ownership";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
afterEach(() => { vi.resetAllMocks(); });

it("passes only the displayed request to the picker and the refreshed digest to review", async () => {
  const projectPath = "C:\\Projects\\fixture";
  const environment = "dev";
  const contextDigest = "c".repeat(64);
  const verificationDigest = "a".repeat(64);
  const request = { projectPath, environment, contextDigest };
  vi.mocked(isTauri).mockReturnValue(true);
  vi.mocked(invoke).mockResolvedValueOnce({ contextDigest });
  const saved = await getProjectApplicationReviewContext(projectPath, environment);
  expect(saved.contextDigest).toBe(contextDigest);
  const fresh = { ...request, contextDigest: "d".repeat(64) };
  vi.mocked(invoke).mockResolvedValueOnce({ state: "selected", contextDigest: fresh.contextDigest });
  expect(await selectProjectApplicationDeployment(request)).toEqual({ state: "selected", contextDigest: fresh.contextDigest });
  await verifyProjectApplication(fresh);
  await confirmProjectApplicationReview(fresh, verificationDigest);
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["get_project_application_review_context", { projectPath, environment }],
    ["select_project_application_deployment", { request }],
    ["verify_project_application_ownership", { request: fresh }],
    ["confirm_project_application_review", { request: fresh, verificationDigest }]
  ]);
});

it("passes only a saved selection and opaque context to the native migration action", async () => {
  vi.mocked(isTauri).mockReturnValue(true);
  const request = { projectPath: "/project", environment: "dev", contextDigest: "a".repeat(64) };
  await getProjectLegacyApplicationContext(request.projectPath, request.environment);
  await verifyAndSaveLegacyApplication(request);
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["get_project_legacy_application_context", { projectPath: "/project", environment: "dev" }],
    ["verify_and_save_legacy_application", { request }]
  ]);
});
