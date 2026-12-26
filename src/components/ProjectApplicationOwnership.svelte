<script lang="ts">
  import { onDestroy } from "svelte";
  import {
    getProjectLegacyApplicationContext, verifyAndSaveLegacyApplication, type LegacyApplicationContext,
    getProjectApplicationReviewContext, selectProjectApplicationDeployment, verifyProjectApplication, confirmProjectApplicationReview,
    adoptProjectApplicationOwnership, getProjectApplicationOwnershipReceipt,
    inspectProjectApplicationOwnershipReceipt, signInForApplicationReview,
    hasPendingApplicationCheckpoint, inspectPendingApplicationCheckpoint, resolvePendingApplicationCheckpoint,
    type ApplicationTarget, type ApplicationReviewContext, type ApplicationVerification, type ApplicationReviewReceipt,
    type HistoricalApplicationOwnershipReceipt, type ApplicationCheckpointInspection
  } from "../lib/application-ownership";

  export let projectPath: string;
  export let environment: string;
  export let sourceContractDigest: string;
  export let context: unknown;
  export let requiresEnabledContext = false;
  export let savedReviewEnabled = false;
  export let inputsSaved = true;
  export let sessionRevision = 0;

  const explanations = {
    unavailable: "A verified application read is unavailable.",
    providerUnavailable: "Application verification requires a verified Graph session that can read without refreshing credentials and an independently verified workflow hostname.",
    accessDenied: "The application read was denied.",
    incomplete: "The application response was incomplete.",
    cancelled: "The application read was cancelled.",
    differentTenant: "The verification used a different tenant.",
    differentOperator: "The verified operator changed.",
    differentObject: "The returned object ID did not match.",
    differentApplication: "The returned application ID did not match.",
    unexpectedProperties: "The application properties did not match the required configuration."
  };
  const bindingKeys = [
    "tenantId", "subscriptionId", "environment", "targetResourceDigest",
    "sourceContractDigest", "inputsDigest", "objectId", "expectedApplicationId"
  ] as const;
  function matchesTarget(binding: ApplicationTarget, target: ApplicationTarget): boolean {
    return bindingKeys.every((key) => binding[key] === target[key]);
  }

  function matchesMigration(record: HistoricalApplicationOwnershipReceipt, saved: ApplicationTarget) {
    return saved?.environment === environment && saved.sourceContractDigest === sourceContractDigest
      && !!saved.tenantId && !!saved.objectId && !!saved.expectedApplicationId
      && record?.kind === "ownershipReceipt" && record.ownershipSource === "verifiedLegacyMigration"
      && record.binding?.provider === "entra-application-registration" && record.binding.cloud === "AzureCloud"
      && record.applicationId === saved.expectedApplicationId && matchesTarget(record.binding, saved)
      && /^[0-9a-f]{64}$/.test(record.receiptDigest);
  }

  let legacy: LegacyApplicationContext | null = null;
  let legacyFinished = false;
  let explicitReview = false;
  const legacyMessages = {
    unsupported: "Legacy verification is unavailable. Before saving, your administrator must confirm this PIM project protects legacy records or update it to an approved version. No files were changed.",
    incomplete: "PIM needs both saved legacy IDs, the application object ID and the client ID. Nothing was changed.",
    blocked: "The saved IDs, state location or project cannot be verified. Leave the project unchanged and inspect its configuration.",
    pending: "A previous save needs independent checkpoint inspection. Do not retry.",
    unproven: "The local PIM checkpoint and its history could not be verified together. Nothing was changed."
  };
  let lastKey = "";
  let generation = 0;
  let busy = false;
  let accepted = false;
  let reviewAccount = "";
  let reviewClient = "";
  let target: ApplicationReviewContext | null = null;
  let result: Extract<ApplicationVerification, { state: "verified" }> | null = null;
  let receipt: ApplicationReviewReceipt | null = null;
  let status = "";
  let historical: HistoricalApplicationOwnershipReceipt | null = null;
  let receiptStatus = "";
  let recoveryPending = false;
  let inspection: ApplicationCheckpointInspection | null = null;
  const ownershipSources = {
    created: "Created",
    verifiedLegacyMigration: "Verified legacy migration",
    explicitlyAdopted: "Explicit adoption"
  };
  $: key = JSON.stringify([projectPath, environment, sourceContractDigest, context, inputsSaved, requiresEnabledContext, requiresEnabledContext ? sessionRevision : 0]);
  $: if (key !== lastKey) reset(key);

  function reset(value: string) {
    const changed = lastKey !== "" && (target !== null || busy);
    lastKey = value;
    legacy = null;
    legacyFinished = false;
    explicitReview = false;
    generation += 1;
    busy = false;
    clearEvidence();
    target = null;
    if (inputsSaved && environment) {
      void loadContext(changed ? "The saved context changed. Verify again." : undefined);
    } else {
      status = changed ? "The saved context changed. Save your inputs before verifying." : "Save the target and stable application IDs before verifying.";
    }
  }

  function clearEvidence() {
    accepted = false;
    result = null;
    receipt = null;
    historical = null;
    receiptStatus = "";
    recoveryPending = false;
    inspection = null;
  }

  function showRecovery() {
    legacy = null;
    recoveryPending = true;
    status = "Inspect the pending application checkpoint to continue. Sign in for review to renew the session if needed.";
  }

  async function loadContext(message?: string) {
    const current = ++generation;
    clearEvidence();
    target = null;
    busy = true;
    status = "Loading the saved application target.";
    try {
      if (requiresEnabledContext) {
        // The native probe excludes migration fences. A matching explicit
        // recovery must not depend on migration eligibility or writer support.
        const pending = await hasPendingApplicationCheckpoint(projectPath, environment);
        if (current !== generation) return;
        if (pending) {
          showRecovery();
          return;
        }
      }
      if (requiresEnabledContext && !explicitReview) {
        const local = await getProjectLegacyApplicationContext(projectPath, environment);
        if (current !== generation) return;
        legacy = local;
        if (local) {
          if (local.state === "complete") {
            if (!matchesMigration(local.historicalReceipt, local.target)) {
              legacy = { state: "unproven" };
              status = legacyMessages.unproven;
              return;
            }
            historical = local.historicalReceipt;
            status = "Historical receipt verified against the saved target and local checkpoint. It does not grant ownership.";
            return;
          }
          if (local.state !== "eligible") {
            status = legacyMessages[local.state];
            return;
          }
          const saved = local.target;
          if (saved.environment !== environment || saved.sourceContractDigest !== sourceContractDigest
            || !saved.expectedApplicationId || !saved.objectId || !saved.tenantId) {
            legacy = { state: "blocked" };
            status = legacyMessages.blocked;
            return;
          }
          target = saved;
          status = !local.available ? "Legacy verification is unavailable in this build. Nothing has changed."
            : !local.enabled ? "Enable and save read-only application review first. The legacy IDs are already saved."
            : message ?? "Select your existing deployment to verify the application. Review the result in the native window before saving locally.";
          return;
        }
      }
      const saved = await getProjectApplicationReviewContext(projectPath, environment);
      if (current !== generation) return;
      if (saved.sourceContractDigest !== sourceContractDigest || saved.environment !== environment) {
        status = "The saved project source or environment changed. Reopen the project to review it.";
        return;
      }
      target = saved;
      status = message ?? "Verify the saved application ID to review its properties.";
    } catch {
      if (current !== generation) return;
      const pending = requiresEnabledContext && await hasPendingApplicationCheckpoint(projectPath, environment).catch(() => false);
      if (current !== generation) return;
      if (pending) showRecovery();
      else status = "The saved application target is unavailable. Save the tenant, subscription, resource group and stable IDs, then reload.";
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function signIn() {
    if ((!target && !recoveryPending) || !inputsSaved || busy || !reviewAccount.trim() || !reviewClient.trim()) return;
    const current = ++generation;
    busy = true;
    clearEvidence();
    try {
      await signInForApplicationReview(projectPath, environment, reviewAccount, reviewClient);
      if (current === generation) await loadContext("Review session verified. Select an existing deployment to continue.");
    } catch {
      if (current === generation) await loadContext("Review sign-in failed or was cancelled.");
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function verifyLegacy() {
    if (legacy?.state !== "eligible" || !legacy.enabled || !legacy.available || legacyFinished
      || !target?.reviewSignInVerified || !inputsSaved || busy) return;
    const displayed = target;
    const current = ++generation;
    busy = true;
    status = "Verifying the existing deployment and application. Review the result in the native window.";
    try {
      const next = await verifyAndSaveLegacyApplication({ projectPath, environment, contextDigest: displayed.contextDigest });
      if (current !== generation) return;
      legacyFinished = true;
      if (next.outcome === "declined" || next.outcome === "failedBeforeCommit") {
        status = next.outcome === "declined" ? "Save cancelled. Ownership is unchanged."
          : "The project or application could not be verified. Nothing was saved.";
        return;
      }
      if (next.outcome !== "ownershipRecorded") throw new Error();
      const record = next.historicalReceipt;
      if (!matchesMigration(record, displayed)) throw new Error();
      historical = record;
      status = "Application verified. PIM saved ownership in the local checkpoint.";
    } catch {
      if (current === generation) {
        legacyFinished = true;
        status = "The save could not be confirmed. Inspect the local checkpoint before continuing. Do not retry.";
      }
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function verify() {
    if (!target || !inputsSaved || busy || recoveryPending || (requiresEnabledContext && target.reviewSignInVerified !== true)) return;
    let displayed = target;
    const current = ++generation;
    busy = true;
    clearEvidence();
    status = "Checking the saved application.";
    try {
      if (requiresEnabledContext) {
        status = "Select an existing deployment in the native window.";
        const selection = await selectProjectApplicationDeployment({ projectPath, environment, contextDigest: displayed.contextDigest });
        if (current !== generation) return;
        if (selection.state === "cancelled") {
          await loadContext("Deployment selection cancelled. Ownership is unchanged.");
          return;
        }
        const fresh = await getProjectApplicationReviewContext(projectPath, environment);
        if (current !== generation) return;
        if (selection.state !== "selected" || fresh.contextDigest !== selection.contextDigest
          || fresh.contextDigest === displayed.contextDigest || fresh.reviewSignInVerified !== true
          || !matchesTarget(fresh, displayed) || fresh.resourceGroup !== displayed.resourceGroup) {
          await loadContext("The saved review changed. Select the deployment again.");
          return;
        }
        target = fresh;
        displayed = fresh;
        status = "Checking the saved application.";
      }
      const next = await verifyProjectApplication({ projectPath, environment, contextDigest: displayed.contextDigest });
      if (current !== generation) return;
      if (next.state !== "verified") {
        status = explanations[next.reason];
      } else if (!matchesTarget(next.binding, displayed) || next.properties.objectId !== displayed.objectId
        || (displayed.expectedApplicationId && next.properties.applicationId !== displayed.expectedApplicationId)) {
        await loadContext("The returned application or target did not match this review. Verify again.");
      } else {
        result = next;
        status = "Application properties verified. Review the comparison before recording a decision.";
      }
    } catch {
      if (current === generation) await loadContext("The review target could not be verified. Review the saved target and verify again.");
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function review() {
    if (!target || !inputsSaved || busy || !accepted || !result) return;
    const displayed = target;
    const verification = result;
    const current = ++generation;
    busy = true;
    accepted = false;
    try {
      const next = await confirmProjectApplicationReview(
        { projectPath, environment, contextDigest: displayed.contextDigest }, verification.verificationDigest
      );
      if (current !== generation) return;
      if (!matchesTarget(next.binding, displayed) || next.binding.operatorDigest !== verification.binding.operatorDigest
        || next.verificationDigest !== verification.verificationDigest || next.verifiedAt !== verification.checkedAt
        || next.applicationId !== verification.properties.applicationId) {
        throw new Error("Stale review response");
      }
      receipt = next;
      result = null;
      status = "Review decision recorded for this session. Ownership is unchanged.";
    } catch {
      if (current === generation) await loadContext("The review could not be recorded. Review the saved target and verify again.");
    } finally {
      if (current === generation) busy = false;
    }
  }
  async function adopt() {
    if (!target || !inputsSaved || busy || !receipt || !requiresEnabledContext) return;
    const displayed = target;
    const approvedReview = receipt;
    const current = ++generation;
    busy = true;
    try {
      const next = await adoptProjectApplicationOwnership(
        { projectPath, environment, contextDigest: displayed.contextDigest }, approvedReview.receiptDigest
      );
      if (current !== generation) return;
      receipt = null;
      if (next.outcome === "ownershipRecorded") {
        historical = next.historicalReceipt;
        status = "Explicit ownership was recorded in the local PIM checkpoint.";
      } else if (next.outcome === "commitUncertain") {
        recoveryPending = true;
        status = "The checkpoint outcome is uncertain. Inspect the saved checkpoint before any new adoption attempt.";
      } else if (next.outcome === "declined") {
        status = "The native adoption decision was declined. Verify again to start a new review.";
      } else {
        status = "Application ownership could not be recorded. Verify the target again.";
      }
    } catch {
      if (current === generation) {
        receipt = null;
        status = "The reviewed adoption runtime or session is unavailable. Verify the target again.";
      }
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function inspectCheckpoint() {
    if (!recoveryPending || busy || !inputsSaved) return;
    const current = ++generation;
    busy = true;
    inspection = null;
    try {
      const next = await inspectPendingApplicationCheckpoint(projectPath, environment);
      if (current !== generation) return;
      inspection = next;
      status = next ? "The pending checkpoint was inspected." : "Checkpoint inspection was cancelled.";
    } catch {
      if (current === generation) status = "The pending checkpoint could not be verified. Check the saved target and review sign-in.";
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function resolveCheckpoint() {
    if (!inspection || busy || !inputsSaved) return;
    const current = ++generation;
    busy = true;
    inspection = null;
    try {
      const result = await resolvePendingApplicationCheckpoint(projectPath, environment);
      if (current !== generation) return;
      if (result) await loadContext("The pending marker was cleared after native confirmation.");
      else status = "The marker remains pending. Inspect the checkpoint again to resolve it.";
    } catch {
      if (current === generation) status = "The pending marker could not be resolved. Inspect the checkpoint again.";
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function loadRecordedReceipt() {
    if (!target || !inputsSaved || busy) return;
    const displayed = target;
    const current = ++generation;
    busy = true;
    historical = null;
    try {
      const saved = await getProjectApplicationReviewContext(projectPath, environment);
      if (current !== generation) return;
      if (!matchesTarget(saved, displayed)) throw new Error("Stale receipt target");
      const next = await getProjectApplicationOwnershipReceipt({ projectPath, environment, contextDigest: saved.contextDigest });
      if (current !== generation) return;
      if (next && !matchesTarget(next.binding, saved)) throw new Error("Stale receipt response");
      historical = next;
      receiptStatus = next ? "Recorded ownership receipt loaded." : "There is no recorded receipt for this target.";
    } catch {
      if (current === generation) receiptStatus = "The recorded receipt is unavailable for this saved target.";
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function inspectReceipt(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file || !target || !inputsSaved || busy) return;
    historical = null;
    if (file.size > 16 * 1024) {
      receiptStatus = "The ownership receipt exceeds 16 KiB.";
      return;
    }
    const displayed = target;
    const current = ++generation;
    busy = true;
    receiptStatus = "Checking the ownership receipt.";
    try {
      const document = await file.text();
      if (current !== generation) return;
      const next = await inspectProjectApplicationOwnershipReceipt(
        { projectPath, environment, contextDigest: displayed.contextDigest }, document
      );
      if (current !== generation) return;
      if (!matchesTarget(next.binding, displayed)) throw new Error("Stale receipt response");
      historical = next;
      receiptStatus = "Historical receipt loaded. It does not grant ownership.";
    } catch {
      if (current === generation) receiptStatus = "The receipt is invalid or belongs to a different saved target.";
    } finally {
      if (current === generation) busy = false;
    }
  }

  async function exportReceipt() {
    if (!historical || busy || !inputsSaved) return;
    if (legacy) {
      const displayed = historical;
      const current = ++generation;
      busy = true;
      try {
        const fresh = await getProjectLegacyApplicationContext(projectPath, environment);
        if (current !== generation) return;
        if (fresh?.state !== "complete" || !matchesMigration(fresh.historicalReceipt, fresh.target)
          || !matchesTarget(displayed.binding, fresh.target)
          || displayed.receiptDigest !== fresh.historicalReceipt.receiptDigest) throw new Error();
        historical = fresh.historicalReceipt;
      } catch {
        if (current === generation) {
          historical = null;
          target = null;
          legacy = { state: "unproven" };
          status = legacyMessages.unproven;
        }
        return;
      } finally {
        if (current === generation) busy = false;
      }
    }
    const blob = new Blob([JSON.stringify(historical, null, 2) + "\n"], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const download = document.createElement("a");
    download.href = url;
    download.download = "application-ownership-receipt.json";
    document.body.append(download);
    download.click();
    download.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  onDestroy(() => { generation += 1; });
</script>

{#if legacy || !requiresEnabledContext || target || recoveryPending || (savedReviewEnabled && inputsSaved && environment)}
<section class="workspace-panel full" aria-label="Application ownership review">
  <h2>{legacy ? "Saved legacy application" : "Review an existing application registration"}</h2>
  {#if target}
    <dl class="summary-list columns">
      <div><dt>Saved tenant</dt><dd>{target.tenantId}</dd></div>
      <div><dt>Saved subscription</dt><dd>{target.subscriptionId}</dd></div>
      <div><dt>Saved resource group</dt><dd>{target.resourceGroup}</dd></div>
      <div><dt>Saved object ID</dt><dd>{target.objectId}</dd></div>
      <div><dt>Expected application ID</dt><dd>{target.expectedApplicationId ?? "Read by object ID"}</dd></div>
    </dl>
  {/if}
  {#if requiresEnabledContext && (target || recoveryPending) && (!legacy || (legacy.state === "eligible" && legacy.enabled && legacy.available && !legacyFinished))}
    <p aria-label="Review sign-in">
      {target?.reviewSignInVerified === true
        ? "The last local check found a verified Graph sign-in for this application review."
        : "The last local check found no verified Graph sign-in for this application review."}
    </p>
    {#if !legacy && target?.reviewSignInVerified && !recoveryPending && !result && !receipt}
      <p>Verification opens a native window to select an existing ARM deployment. Reviewing it leaves ownership unchanged.</p>
    {/if}
    {#if !target?.reviewSignInVerified}
      <label>Delegated operator account <input type="email" bind:value={reviewAccount} disabled={busy} /></label>
      <label>Approved sign-in client ID <input bind:value={reviewClient} disabled={busy} /></label>
      <button class="secondary" disabled={busy || !inputsSaved || !reviewAccount.trim() || !reviewClient.trim()} on:click={signIn}>Sign in for application review</button>
    {/if}
    {#if !result && !receipt}
      <button class="secondary" disabled={busy} on:click={() => loadContext()}>Recheck review sign-in locally</button>
    {/if}
  {/if}
  <p role="status">{status}</p>
  {#if legacy}
    {#if legacy.state === "eligible" && !legacyFinished}
      {#if legacy.available && legacy.enabled}
        <button disabled={busy || !inputsSaved || target?.reviewSignInVerified !== true} on:click={verifyLegacy}>Verify and save</button>
      {/if}
      {#if legacy.explicitReview}
        <button class="secondary" disabled={busy} on:click={() => { explicitReview = true; legacy = null; void loadContext(); }}>Open separate application review</button>
      {/if}
    {/if}
    {#if historical}
      <details>
        <summary>Historical ownership receipt</summary>
        <dl class="summary-list columns">
          <div><dt>Tenant</dt><dd>{historical.binding.tenantId}</dd></div>
          <div><dt>Object ID</dt><dd>{historical.binding.objectId}</dd></div>
          <div><dt>Application ID</dt><dd>{historical.applicationId}</dd></div>
          <div><dt>Recorded ownership source</dt><dd>{ownershipSources[historical.ownershipSource]}</dd></div>
          <div><dt>Recorded at</dt><dd>{historical.recordedAt}</dd></div>
        </dl>
        <button class="secondary" disabled={busy || !inputsSaved} on:click={exportReceipt}>Export historical receipt</button>
      </details>
    {/if}
  {:else}
  <button class="secondary" disabled={!target || !inputsSaved || busy || recoveryPending || (requiresEnabledContext && target.reviewSignInVerified !== true)} on:click={verify}>Verify existing application</button>
  {#if recoveryPending}
    <button class="secondary" disabled={busy || !inputsSaved} on:click={inspectCheckpoint}>Inspect pending checkpoint</button>
    {#if inspection}
      <p>{inspection.result === "unchanged" ? "Original state unchanged" : "Checkpoint matches the expected adoption update"}</p>
      <button class="secondary" disabled={busy || !inputsSaved} on:click={resolveCheckpoint}>Resolve pending marker</button>
    {/if}
  {/if}
  {#if !target && inputsSaved && environment && !busy}
    <button class="secondary" on:click={() => loadContext()}>Reload saved application target</button>
  {/if}
  {#if result}
    <dl class="summary-list columns">
      <div><dt>Verified application ID</dt><dd>{result.properties.applicationId}</dd></div>
      <div><dt>Audience</dt><dd>Single tenant</dd></div>
      <div><dt>Identifier URI</dt><dd>Matches the expected URI</dd></div>
      <div><dt>Access-token version</dt><dd>{result.properties.accessTokenVersion}</dd></div>
      <div><dt>Verified at</dt><dd><time datetime={result.checkedAt}>{result.checkedAt}</time></dd></div>
    </dl>
    <label><input type="checkbox" bind:checked={accepted} /> I reviewed this exact verified application</label>
    <button class="secondary" disabled={!accepted || busy} on:click={review}>Record review decision</button>
  {/if}
  {#if receipt}
    <details><summary>Review receipt</summary><pre>{JSON.stringify(receipt, null, 2)}</pre></details>
    {#if requiresEnabledContext}
      <button class="secondary" disabled={!inputsSaved || busy} on:click={adopt}>Request ownership adoption</button>
    {/if}
  {/if}
  {#if target}
    <details>
      <summary>Historical ownership receipt</summary>
      <button class="secondary" disabled={!inputsSaved || busy} on:click={loadRecordedReceipt}>Load recorded receipt</button>
      <label>Open a receipt <input type="file" accept=".json,application/json" disabled={!inputsSaved || busy} on:change={inspectReceipt} /></label>
      {#if receiptStatus}<p role="status">{receiptStatus}</p>{/if}
      {#if historical}
        <dl class="summary-list columns">
          <div><dt>Application ID</dt><dd>{historical.applicationId}</dd></div>
          <div><dt>Recorded ownership source</dt><dd>{ownershipSources[historical.ownershipSource]}</dd></div>
          <div><dt>Recorded at</dt><dd><time datetime={historical.recordedAt}>{historical.recordedAt}</time></dd></div>
        </dl>
        <button class="secondary" disabled={busy} on:click={exportReceipt}>Export historical receipt</button>
      {/if}
    </details>
  {/if}
  {/if}
</section>
{/if}
