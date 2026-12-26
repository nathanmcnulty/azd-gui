<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import Icon from "./Icon.svelte";
  import StatusPill from "./StatusPill.svelte";
  import { getProjectDeploymentReceipt } from "../lib/bridge";
  import { evidenceActionText, evidenceBindingDetail } from "../lib/evidence-presentation";
  import type { DeploymentReceiptRead, ProjectSummary } from "../lib/types";

  interface Props {
    project: ProjectSummary;
    reportContext?: unknown;
  }

  let { project, reportContext = null }: Props = $props();
  let result = $state.raw<DeploymentReceiptRead>({ state: "notFound" });
  let loading = $state(false);
  let request = 0;

  async function refresh() {
    const requestId = ++request;
    result = { state: "notFound" };
    loading = true;
    try {
      const next = await getProjectDeploymentReceipt(project.path);
      if (requestId === request) result = next;
    } catch {
      if (requestId === request) result = { state: "invalid" };
    } finally {
      if (requestId === request) loading = false;
    }
  }

  let projectKey = $derived(JSON.stringify([project, reportContext]));
  $effect.pre(() => {
    if (projectKey) untrack(() => { void refresh(); });
  });
  let receipt = $derived(result.receipt);
  let needsReview = $derived(Boolean(receipt && (receipt.bindingState !== "current" || receipt.summary.failed || receipt.summary.warnings || receipt.outstandingActionCount || receipt.nextActions.length)));
  onDestroy(() => { request += 1; });
</script>

<section class="workspace-panel full" aria-label="Deployment receipt">
  <div class="section-toolbar">
    <div><h2>Deployment receipt</h2><p>Actions and follow-up work recorded by the template.</p></div>
    {#if loading}
      <StatusPill tone="accent" label="Reading" />
    {:else if result.state === "available" && receipt}
      <StatusPill tone={needsReview ? "warning" : "neutral"} label={receipt.mode === "plan" ? "Plan recorded" : needsReview ? "Needs review" : "Actions recorded"} />
    {/if}
  </div>

  {#if loading}
    <p class="muted-copy">Reading the selected project's receipt…</p>
  {:else if result.state === "available" && receipt}
    <p>{receipt.mode === "plan" ? "This is a plan. No applied actions are recorded." : "These counts describe recorded actions; they do not establish deployment or verification success."}</p>
    <dl class="summary-list columns">
      <div><dt>Recorded</dt><dd>{new Date(receipt.generatedAt).toLocaleString()}</dd></div>
      <div><dt>Applied</dt><dd>{receipt.summary.applied}</dd></div>
      <div><dt>Unchanged</dt><dd>{receipt.summary.unchanged}</dd></div>
      <div><dt>Skipped</dt><dd>{receipt.summary.skipped}</dd></div>
      <div><dt>Warnings</dt><dd>{receipt.summary.warnings}</dd></div>
      <div><dt>Failed</dt><dd>{receipt.summary.failed}</dd></div>
      <div><dt>Follow-up actions</dt><dd>{receipt.outstandingActionCount}</dd></div>
      <div><dt>Referenced reports</dt><dd>{receipt.artifactCount}</dd></div>
      <div><dt>Correlation</dt><dd>{receipt.bindingState}</dd></div>
    </dl>
    {#if receipt.outstandingActionCount > 0}
      <p>Review the template's reports for the outstanding actions before considering this deployment complete.</p>
    {/if}
    <p class="muted-copy">{evidenceBindingDetail[receipt.bindingState]}</p>
    {#if receipt.nextActions.length > 0}
      <ul aria-label="Receipt next actions">
        {#each receipt.nextActions as action}
          <li>{evidenceActionText(action)}</li>
        {/each}
      </ul>
    {/if}
    <p class="muted-copy">This local receipt is not independently authenticated and does not itself prove Azure state, delivery, or cleanup.</p>
  {:else if result.state === "notFound"}
    <p class="muted-copy">No receipt yet. Templates that support receipts write <code>reports/deployment-receipt.json</code>.</p>
  {:else}
    <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Receipt unavailable</strong><p>{result.state === "tooLarge" ? "The receipt exceeds the 1 MiB read limit." : result.state === "unsafePath" ? "The receipt path contains a link or reparse point and was not read." : result.state === "futureVersion" ? "The receipt uses a newer contract than this app supports." : "The file is not a supported receipt."}</p></div></div>
  {/if}
  <div class="project-deployment-actions">
    <button class="secondary compact" disabled={loading} onclick={refresh}><Icon name="refresh" size={14} /> Refresh receipt</button>
  </div>
</section>
