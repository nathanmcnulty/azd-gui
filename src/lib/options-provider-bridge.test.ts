import { beforeEach, expect, it, vi } from "vitest";
import type { OptionsProviderDeclaration } from "./types";

const native = vi.hoisted(() => ({ enabled: true, invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => native.enabled, invoke: native.invoke }));
import { refreshOptionProvider } from "./bridge";

const tenantId = "f1000000-0000-4000-8000-000000000001";
const declaration: OptionsProviderDeclaration = {
  id: "synthetic-role-definitions", parameters: { classification: "all" }
};
beforeEach(() => { native.enabled = true; native.invoke.mockReset(); });

it("requests one registered provider with its typed parameters and target", async () => {
  const state = { state: "empty", tenantId, options: [] };
  native.invoke.mockResolvedValue(state);
  expect(await refreshOptionProvider(tenantId, declaration)).toEqual(state);
  expect(native.invoke).toHaveBeenCalledExactlyOnceWith("refresh_option_provider", { tenantId, declaration });
});

it("does not fabricate tenant evidence in browser preview", async () => {
  native.enabled = false;
  expect(await refreshOptionProvider(tenantId, declaration)).toEqual({ state: "unavailable", tenantId: null, options: [] });
  expect(native.invoke).not.toHaveBeenCalled();
});
