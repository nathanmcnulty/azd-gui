import type { ConnectionStatus, ConnectionTarget } from "./types";

// Native Timestamp uses offset-aware RFC3339 and compares expiry inclusively.
// Round a sub-millisecond deadline up to the first representable wall-clock tick.
export function connectionExpiryTime(connection: ConnectionStatus): number {
  if (connection.state !== "connected" || !connection.expiresOn) return Infinity;
  const match = /^(\d{4}-\d{2}-\d{2})[Tt ](\d{2}:\d{2}):(\d{2})(?:\.(\d+))?([Zz]|[+-]\d{2}:\d{2})$/.exec(connection.expiresOn);
  if (!match || match[0] !== connection.expiresOn) return Infinity;
  const [, date, time, second, fraction = "", zone] = match;
  const leap = second === "60";
  const local = `${date}T${time}:${leap ? "59" : second}`;
  const calendarTime = Date.parse(`${local}Z`);
  if (!Number.isFinite(calendarTime) || new Date(calendarTime).toISOString().slice(0, 19) !== local) return Infinity;
  const instant = Date.parse(`${local}${zone.toUpperCase()}`);
  if (!Number.isFinite(instant)) return Infinity;
  // A leap second sorts after every fraction of :59, before the next second.
  return instant + (leap ? 1000 : Math.ceil(Number(fraction.slice(0, 9).padEnd(9, "0")) / 1_000_000));
}

export function expireConnections(connections: ConnectionStatus[], now = Date.now()): ConnectionStatus[] {
  const updated = connections.map(connection => connectionExpiryTime(connection) <= now
    ? { ...connection, state: "expired" as const, grantedScopes: [], detail: "The cached credential has expired. Reconnect before deployment." }
    : connection);
  return updated.some((connection, index) => connection !== connections[index]) ? updated : connections;
}

export function missingRequestedScopes(connection: ConnectionStatus): string[] {
  if (connection.id !== "graphPowerShell" || connection.state !== "connected") return [];
  const granted = new Set(
    (connection.grantedScopes ?? []).map((scope) => scope.toLowerCase())
  );
  return (connection.scopes ?? []).filter(
    (scope) => !granted.has(scope.toLowerCase())
  );
}

export function connectionMeetsRequirements(connection: ConnectionStatus): boolean {
  return connection.state === "connected" && connectionExpiryTime(connection) > Date.now() && !connection.wrongActiveAccount && (!connection.azureCloud || connection.azureCloud === "AzureCloud") && missingRequestedScopes(connection).length === 0;
}

export function connectionMeetsTarget(
  connection: ConnectionStatus,
  target: ConnectionTarget
): boolean {
  if (!connectionMeetsRequirements(connection)) return false;
  if (connection.tenantId?.toLowerCase() !== target.tenantId.toLowerCase()) return false;
  if (["azureCli", "azPowerShell"].includes(connection.id)) {
    return connection.subscriptionId?.toLowerCase() === target.subscriptionId.toLowerCase();
  }
  return true;
}

export function connectionTargetAssessment(
  connection: ConnectionStatus,
  target: ConnectionTarget | null,
  fresh: boolean
): { label: string; action: string } {
  if (!target) return { label: "Target not selected", action: "Choose an Azure tenant and subscription" };
  if (!fresh || connection.state === "checking") return { label: "Unverified", action: "Check this provider for the selected target" };
  if (connection.azureCloud && connection.azureCloud !== "AzureCloud") return { label: "Unsupported cloud", action: "Select the public Azure cloud in this provider, then check again" };
  if (connection.state === "expired") return { label: "Expired", action: "Reconnect this provider" };
  if (connection.wrongActiveAccount) return { label: "Wrong active account", action: "Reconnect this provider with the intended account" };
  if (connection.state === "disconnected") return { label: "No current connection", action: "Connect this provider" };
  if (connection.state !== "connected") return { label: "Unverified", action: "Reconnect this provider, then check again" };
  if (missingRequestedScopes(connection).length) return { label: "Grant update required", action: "Reconnect this provider to update scopes" };
  if (!connectionMeetsTarget(connection, target)) {
    const knownMismatch = Boolean(connection.tenantId && connection.tenantId.toLowerCase() !== target.tenantId.toLowerCase()) ||
      (["azureCli", "azPowerShell"].includes(connection.id) && Boolean(connection.subscriptionId && connection.subscriptionId.toLowerCase() !== target.subscriptionId.toLowerCase()));
    return knownMismatch
      ? { label: "Wrong target", action: "Reconnect this provider with the intended account" }
      : { label: "Unverified", action: "Reconnect this provider, then check again" };
  }
  return ["azureCli", "azPowerShell"].includes(connection.id)
    ? { label: "Verified for target", action: "Continue" }
    : { label: "Verified for tenant", action: "Continue; this provider does not check subscription access" };
}

export function retainGrantedGraphScopes(
  current: ConnectionStatus[],
  refreshed: ConnectionStatus[]
): ConnectionStatus[] {
  const previous = current.find(
    (connection) => connection.id === "graphPowerShell"
  );
  const grantedScopes = previous?.grantedScopes;
  const account = previous?.account?.trim().toLowerCase();
  const tenantId = previous?.tenantId?.trim().toLowerCase();
  if (previous?.state !== "connected" || !grantedScopes?.length || !account || !tenantId) {
    return refreshed;
  }
  return refreshed.map((connection) =>
    connection.id === "graphPowerShell" &&
    connection.state === "connected" &&
    connection.account?.trim().toLowerCase() === account &&
    connection.tenantId?.trim().toLowerCase() === tenantId &&
    !connection.grantedScopes?.length
      ? { ...connection, grantedScopes: [...grantedScopes] }
      : connection
  );
}
