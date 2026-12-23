import { describe, expect, it } from "vitest";
import {
  connectionExpiryTime,
  connectionMeetsRequirements,
  connectionMeetsTarget,
  connectionTargetAssessment,
  missingRequestedScopes,
  retainGrantedGraphScopes
} from "./connections";
import type { ConnectionStatus } from "./types";

function graphConnection(overrides: Partial<ConnectionStatus> = {}): ConnectionStatus {
  return {
    id: "graphPowerShell",
    name: "Microsoft Graph PowerShell",
    required: true,
    reason: "Graph operations.",
    state: "connected",
    account: "admin@example.test",
    tenantId: "11111111-1111-1111-1111-111111111111",
    scopes: ["Application.ReadWrite.All", "RoleManagement.ReadWrite.Directory"],
    grantedScopes: ["application.readwrite.all"],
    ...overrides
  };
}

describe("credential deadline", () => {
  it.each([
    ["2026-11-22t12:34:56.123400z", "2026-11-22T12:34:56.124Z"],
    ["2026-11-22 12:34:56.1234567-00:30", "2026-11-22T13:04:56.124Z"],
    ["2026-11-22T12:34:56.000000001+05:30", "2026-11-22T07:04:56.001Z"],
    ["2016-12-31T23:59:60.1Z", "2017-01-01T00:00:00Z"],
    ["2017-01-01T05:29:60.1+05:30", "2017-01-01T00:00:00Z"]
  ])("uses the first observable millisecond at or after %s", (expiresOn, expected) => {
    expect(connectionExpiryTime(graphConnection({ expiresOn }))).toBe(Date.parse(expected));
  });

  it.each(["2026-11-22X12:34:56Z", "2026-11-31T12:34:56Z", "2026-11-22T12:34:56+24:00", "2026-11-22T12:34:56Z\n"])(
    "does not use an invalid native timestamp %s", expiresOn => {
      expect(connectionExpiryTime(graphConnection({ expiresOn }))).toBe(Infinity);
    }
  );
});

describe("connection scope requirements", () => {
  const target = { tenantId: "11111111-1111-1111-1111-111111111111", subscriptionId: "22222222-2222-2222-2222-222222222222" };

  it("names the current-account target result and next action without treating stale proof as ready", () => {
    const connection = graphConnection({ id: "azureCli", scopes: [], grantedScopes: [], subscriptionId: target.subscriptionId });
    expect(connectionTargetAssessment(connection, target, false).label).toBe("Unverified");
    expect(connectionTargetAssessment(connection, target, true).label).toBe("Verified for target");
    expect(connectionTargetAssessment({ ...connection, id: "azd", subscriptionId: undefined }, target, true)).toEqual({
      label: "Verified for tenant", action: "Continue; this provider does not check subscription access"
    });
    expect(connectionTargetAssessment({ ...connection, subscriptionId: "other" }, target, true)).toEqual({ label: "Wrong target", action: "Reconnect this provider with the intended account" });
    expect(connectionTargetAssessment({ ...connection, state: "expired" }, target, true).label).toBe("Expired");
    expect(connectionTargetAssessment({ ...connection, state: "disconnected", wrongActiveAccount: true }, target, true).label).toBe("Wrong active account");
    expect(connectionTargetAssessment({ ...connection, state: "unknown", account: undefined }, target, true).label).toBe("Unverified");
  });
  it("compares Graph scopes case-insensitively and reports missing grants", () => {
    const connection = graphConnection();

    expect(missingRequestedScopes(connection)).toEqual([
      "RoleManagement.ReadWrite.Directory"
    ]);
    expect(connectionMeetsRequirements(connection)).toBe(false);
  });

  it("accepts a connected Graph context with every requested scope", () => {
    const connection = graphConnection({
      grantedScopes: ["Application.ReadWrite.All", "RoleManagement.ReadWrite.Directory"]
    });

    expect(missingRequestedScopes(connection)).toEqual([]);
    expect(connectionMeetsRequirements(connection)).toBe(true);
  });

  it("does not infer grant requirements for providers without inspectable scopes", () => {
    const connection = graphConnection({
      id: "azureCli",
      scopes: ["https://graph.microsoft.com/.default"],
      grantedScopes: []
    });

    expect(missingRequestedScopes(connection)).toEqual([]);
    expect(connectionMeetsRequirements(connection)).toBe(true);
  });

  it("requires reconnecting an expired provider", () => {
    expect(connectionMeetsRequirements(graphConnection({ state: "expired" }))).toBe(false);
  });

  it("requires tenant alignment and provider-specific subscription alignment", () => {
    const target = {
      tenantId: "11111111-1111-1111-1111-111111111111",
      subscriptionId: "22222222-2222-2222-2222-222222222222"
    };
    const grantedScopes = ["Application.ReadWrite.All", "RoleManagement.ReadWrite.Directory"];
    expect(
      connectionMeetsTarget(graphConnection({ tenantId: target.tenantId, grantedScopes }), target)
    ).toBe(true);
    expect(
      connectionMeetsTarget(graphConnection({ tenantId: "different", grantedScopes }), target)
    ).toBe(false);
    expect(
      connectionMeetsTarget(
        graphConnection({
          id: "azureCli",
          tenantId: target.tenantId,
          subscriptionId: target.subscriptionId
        }),
        target
      )
    ).toBe(true);
    expect(
      connectionMeetsTarget(
        graphConnection({
          id: "azureCli",
          tenantId: target.tenantId,
          subscriptionId: "different"
        }),
        target
      )
    ).toBe(false);
  });

  it("retains confirmed Graph scopes when refresh finds the persisted user context", () => {
    const current = [graphConnection()];
    const refreshed = [graphConnection({ account: "ADMIN@example.test", grantedScopes: [] })];

    expect(retainGrantedGraphScopes(current, refreshed)[0].grantedScopes).toEqual([
      "application.readwrite.all"
    ]);
  });

  it("does not retain Graph scopes for a disconnected refresh", () => {
    const current = [graphConnection()];
    const refreshed = [graphConnection({ state: "disconnected", grantedScopes: [] })];

    expect(retainGrantedGraphScopes(current, refreshed)[0].grantedScopes).toEqual([]);
  });

  it("does not carry grants to another account or tenant", () => {
    const current = [graphConnection({ grantedScopes: ["Application.ReadWrite.All", "RoleManagement.ReadWrite.Directory"] })];
    const target = {
      tenantId: "22222222-2222-2222-2222-222222222222",
      subscriptionId: "33333333-3333-3333-3333-333333333333"
    };
    const [connection] = retainGrantedGraphScopes(current, [graphConnection({
      account: "other@example.test",
      grantedScopes: []
    })]);
    expect(connection.grantedScopes).toEqual([]);
    expect(connectionMeetsTarget(connection, {
      ...target,
      tenantId: "11111111-1111-1111-1111-111111111111"
    })).toBe(false);
    expect(retainGrantedGraphScopes(current, [graphConnection({
      tenantId: target.tenantId,
      grantedScopes: []
    })])[0].grantedScopes).toEqual([]);
  });

  it("does not carry grants when either identity is unknown or the old session is expired", () => {
    const current = [graphConnection()];
    expect(retainGrantedGraphScopes(current, [graphConnection({ account: undefined, grantedScopes: [] })])[0].grantedScopes).toEqual([]);
    expect(retainGrantedGraphScopes(current, [graphConnection({ tenantId: undefined, grantedScopes: [] })])[0].grantedScopes).toEqual([]);
    expect(retainGrantedGraphScopes([graphConnection({ account: undefined })], [graphConnection({ grantedScopes: [] })])[0].grantedScopes).toEqual([]);
    expect(retainGrantedGraphScopes([graphConnection({ state: "expired" })], [graphConnection({ grantedScopes: [] })])[0].grantedScopes).toEqual([]);
  });
});
