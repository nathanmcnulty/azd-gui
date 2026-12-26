import { refreshConnections } from "../bridge";
import { connectionMeetsRequirements, connectionMeetsTarget, expireConnections } from "../connections";
import type { ConnectionStatus, ConnectionTarget } from "../types";

export async function refreshConnectionList(
  current: ConnectionStatus[],
  target?: ConnectionTarget
): Promise<ConnectionStatus[]> {
  return expireConnections(await refreshConnections(target));
}

export function unverifiedConnections(connections: ConnectionStatus[]): ConnectionStatus[] {
  return connections.map(connection => ({
    ...connection,
    state: "unknown",
    grantedScopes: [],
    wrongActiveAccount: undefined,
    detail: "Connection status could not be verified."
  }));
}

export async function verifyConnectionContext(
  provider: ConnectionStatus,
  current: ConnectionStatus[],
  target?: ConnectionTarget,
  delays = [0, 400, 1200],
  isCurrent = () => true
): Promise<{ connections: ConnectionStatus[]; connected: boolean } | null> {
  let connections = current;
  for (const [attempt, delay] of delays.entries()) {
    if (!isCurrent()) return null;
    if (delay) await new Promise((resolve) => setTimeout(resolve, delay));
    if (!isCurrent()) return null;
    try {
      connections = await refreshConnectionList(connections, target);
      if (!isCurrent()) return null;
      const refreshed = connections.find((connection) => connection.id === provider.id);
      if (refreshed && (target
        ? connectionMeetsTarget(refreshed, target)
        : connectionMeetsRequirements(refreshed))) {
        return { connections, connected: true };
      }
    } catch {
      if (!isCurrent()) return null;
      if (attempt === delays.length - 1) connections = unverifiedConnections(connections);
    }
  }
  return { connections, connected: false };
}

export function previewConnectedProvider(
  current: ConnectionStatus[],
  provider: ConnectionStatus,
  target?: ConnectionTarget
): ConnectionStatus[] {
  return current.map((connection) =>
    connection.id === provider.id
      ? {
          ...connection,
          state: "connected",
          expiresOn: undefined,
          wrongActiveAccount: undefined,
          account: "preview@example.com",
          tenantId: target?.tenantId ?? "72f988bf-86f1-41af-91ab-2d7cd011db47",
          subscriptionId:
            provider.id === "azureCli" || provider.id === "azPowerShell"
              ? target?.subscriptionId ?? connection.subscriptionId
              : connection.subscriptionId,
          grantedScopes:
            provider.id === "graphPowerShell"
              ? [...(provider.scopes ?? [])]
              : connection.grantedScopes
        }
      : connection
  );
}
