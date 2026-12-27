<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import { getOptionalFeatureAdvisory } from "../lib/bridge";
  import { evidenceBindingDetail } from "../lib/evidence-presentation";
  import type { ConfigurationField, OptionalFeatureAdvisory, RequirementSelection, RequirementSnapshot } from "../lib/types";

  interface Props {
    field: ConfigurationField;
    enabled: boolean;
    review: { selection: RequirementSelection; snapshot: RequirementSnapshot } | null;
    receiptProjectPath: string | undefined;
    contextKey: string;
  }

  let {
    field,
    enabled,
    review,
    receiptProjectPath,
    contextKey
  }: Props = $props();

  let open = $state(false);
  let request = 0;
  let loading = $state(false);
  let advisory = $state.raw<OptionalFeatureAdvisory | null>(null);

  async function load(
    expanded: boolean, reviewed: typeof review, fieldId: string, projectPath: string | undefined, _context: string
  ) {
    const id = ++request;
    advisory = null;
    loading = Boolean(expanded && reviewed);
    if (!expanded || !reviewed) return;
    try {
      const result = await getOptionalFeatureAdvisory(reviewed.selection, reviewed.snapshot.digest, fieldId, projectPath);
      if (id === request) advisory = result;
    } catch {
      // The application may have changed context or lack a native review.
    } finally {
      if (id === request) loading = false;
    }
  }

  $effect.pre(() => {
    const args = [open, review, field.id, receiptProjectPath, contextKey] as const;
    untrack(() => { void load(...args); });
  });
  onDestroy(() => { request += 1; });
</script>

<details bind:open class="optional-feature-advisory">
  <summary>Permission delta for {field.label}</summary>
  <p>{enabled ? "Enabled in these choices." : "Disabled and optional."}</p>
  {#if loading}
    <p role="status">Reading the reviewed requirements…</p>
  {:else if advisory}
    {const receipt = $derived(advisory.receipt)}
    {#if advisory.delta.addedScopes.length}
      <p>Scopes added when enabled</p>
      <ul aria-label="Added scopes">
        {#each advisory.delta.addedScopes as scope}
          <li><code>{scope.scope}</code> · {scope.provider}</li>
        {/each}
      </ul>
    {:else}
      <p>The effective requirement snapshot lists no added scopes for this choice. Additional permission requirements remain unknown.</p>
    {/if}
    {#if advisory.delta.removedScopes.length}
      <p>Scopes omitted from the effective request when enabled</p>
      <ul aria-label="Omitted scopes">
        {#each advisory.delta.removedScopes as scope}
          <li><code>{scope.scope}</code> · {scope.provider}</li>
        {/each}
      </ul>
      <p>Existing consent is unchanged.</p>
    {/if}
    {#if advisory.delta.addedChecks.length}
      <p>Registered checks added when enabled</p>
      <ul aria-label="Added permission checks">
        {#each advisory.delta.addedChecks as check}
          <li>{check.name} · {check.required ? "required when enabled" : "optional"}</li>
        {/each}
      </ul>
    {/if}
    {#if advisory.delta.addedRoles.length}
      <p>Source-declared roles added when enabled</p>
      <ul aria-label="Added roles">
        {#each advisory.delta.addedRoles as role}
          <li><strong>{role.name}</strong> · {role.authority}<br />{role.principal} · {role.scope}<br /><code>{role.sourcePath}</code></li>
        {/each}
      </ul>
      <p>Any other role requirements and granted permissions remain unknown.</p>
    {:else}
      <p>Role deltas and granted permissions remain unknown.</p>
    {/if}
    {#if receipt.state === "contextChanged"}
      <p>The saved receipt context is unavailable or differs from the reviewed choices.</p>
    {:else if receipt.state === "current"}
      <p>
        {receipt.mode === "plan" ? "Historical plan" : "Historical deployment receipt"} · {new Date(receipt.generatedAt).toLocaleString()}
        <br />{evidenceBindingDetail.current} The recorded requirement snapshot also matches.
      </p>
    {:else if receipt.state === "stale"}
      <p>Stale receipt. The recorded requirements changed or a later operation exists.</p>
    {:else if receipt.state === "notFound" || receipt.state === "unavailable"}
      <p>{receipt.state === "notFound" ? "No deployment receipt recorded." : "No usable deployment receipt for these choices."}</p>
    {:else}
      <p>Receipt unavailable for these choices. {evidenceBindingDetail[receipt.state]}</p>
    {/if}
  {:else}
    <p>Reviewed scope, role, and receipt evidence is unavailable.</p>
  {/if}
  <p>Receipt history does not establish deployment success, feature activation, endpoint or recipient delivery, or authorization.</p>
</details>

<style>
  .optional-feature-advisory { grid-column: 1 / -1; color: var(--muted); }
  summary { cursor: pointer; }
</style>
