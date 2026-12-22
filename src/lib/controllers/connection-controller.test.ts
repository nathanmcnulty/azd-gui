import { beforeEach, describe, expect, it, vi } from "vitest";
import { refreshConnections } from "../bridge";
import type { ConnectionStatus } from "../types";
import { verifyConnectionContext } from "./connection-controller";

vi.mock("../bridge", () => ({ refreshConnections: vi.fn() }));

const refresh = vi.mocked(refreshConnections);
const target = {
  tenantId: "11111111-1111-4111-8111-111111111111",
  subscriptionId: "22222222-2222-4222-8222-222222222222"
};
const azure: ConnectionStatus = {
  id: "azureCli", name: "Azure CLI", required: true, reason: "Fixture",
  state: "connected", azureCloud: "AzureCloud", ...target
};
const graph: ConnectionStatus = {
  id: "graphPowerShell", name: "Graph", required: true, reason: "Fixture",
  state: "connected", tenantId: target.tenantId, grantedScopes: ["User.Read"]
};

beforeEach(() => refresh.mockReset());

describe("connection verification after explicit reconnect", () => {
  it("stops retrying when a first probe finishes after the context changes", async () => {
    let current = true;
    refresh.mockImplementation(async () => {
      current = false;
      return [{ ...azure, state: "unknown" }, graph];
    });

    const result = await verifyConnectionContext(azure, [azure, graph], target, [0, 0], () => current);

    expect(result).toBeNull();
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("clears every provider's proof if the final status check fails", async () => {
    refresh.mockResolvedValueOnce([{ ...azure, wrongActiveAccount: true }, graph]);
    refresh.mockRejectedValueOnce(new Error("private response fixture"));

    const result = await verifyConnectionContext(azure, [azure, graph], target, [0, 0]);

    expect(result?.connected).toBe(false);
    expect(result?.connections.map(connection => connection.state)).toEqual(["unknown", "unknown"]);
    expect(result?.connections.every(connection => connection.grantedScopes?.length === 0)).toBe(true);
    expect(JSON.stringify(result)).not.toContain("private response fixture");
  });

  it("keeps a successful retry bound to the selected target", async () => {
    refresh.mockResolvedValueOnce([{ ...azure, wrongActiveAccount: true }, graph]);
    refresh.mockResolvedValueOnce([azure, graph]);

    const result = await verifyConnectionContext(azure, [azure, graph], target, [0, 0]);

    expect(result).toEqual({ connections: [azure, graph], connected: true });
    expect(refresh.mock.calls).toEqual([[target], [target]]);
  });
});
