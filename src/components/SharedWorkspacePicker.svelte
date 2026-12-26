<script lang="ts">
  import { onDestroy } from "svelte";
  import { listLogAnalyticsWorkspaces } from "../lib/bridge";
  import { workspaceInputErrors, workspaceSubscription, type SharedWorkspace } from "../lib/catalog-queue";

  interface Props {
    workspace: SharedWorkspace;
  }

  let { workspace = $bindable() }: Props = $props();

  let subscription = $state("");
  let workspaces = $state.raw<SharedWorkspace[]>([]);
  let loading = $state(false);
  let status = $state("");
  let request = 0;
  let errors = $derived(workspaceInputErrors(workspace));
  let validSubscription = $derived(/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(subscription.trim())
    && subscription.trim() !== "00000000-0000-0000-0000-000000000000");

  function changeSubscription(value: string) {
    subscription = value;
    request += 1;
    workspaces = [];
    loading = false;
    status = "";
  }

  async function list() {
    if (loading || !validSubscription) return;
    const current = ++request;
    const scope = subscription.trim().toLowerCase();
    loading = true;
    workspaces = [];
    status = "";
    try {
      const results = await listLogAnalyticsWorkspaces(scope);
      if (request !== current) return;
      workspaces = results.filter((item) =>
        workspaceSubscription(item.id) === scope && item.location && !workspaceInputErrors(item).location);
      if (!workspaces.length) status = "No workspaces were found in this subscription. You can enter a workspace manually.";
    } catch {
      if (request === current) status = "Could not list workspaces in this subscription. You can enter a workspace manually.";
    } finally {
      if (request === current) loading = false;
    }
  }

  function select(id: string) {
    const selected = workspaces.find((item) => item.id === id);
    if (selected) workspace = { ...selected };
  }

  function editId(id: string) {
    const sameWorkspace = id.trim().toLowerCase() === workspace.id.trim().toLowerCase();
    workspace = { id, location: sameWorkspace ? workspace.location : "" };
  }

  onDestroy(() => { request += 1; });
</script>

<div class="form-grid">
  <label class="field">
    <span>Workspace discovery subscription ID</span>
    <input value={subscription} oninput={(event) => changeSubscription(event.currentTarget.value)} placeholder="Azure subscription UUID" />
  </label>
  <div>
    <button class="secondary" disabled={loading || !validSubscription} onclick={list}>
      {loading ? "Listing workspaces…" : "List workspaces"}
    </button>
  </div>
  {#if workspaces.length}
    <label class="field full">
      <span>Discovered Log Analytics workspace</span>
      <select value={workspaces.some((item) => item.id === workspace.id && item.location === workspace.location) ? workspace.id : ""}
        onchange={(event) => select(event.currentTarget.value)}>
        <option value="">Choose a workspace</option>
        {#each workspaces as item (item.id)}
          <option value={item.id}>{item.id.split("/")[4]} / {item.id.split("/").at(-1)} · {item.location}</option>
        {/each}
      </select>
    </label>
  {/if}
  <label class="field">
    <span>Shared Log Analytics workspace resource ID</span>
    <input value={workspace.id} oninput={(event) => editId(event.currentTarget.value)}
      aria-invalid={errors.id} aria-describedby={errors.id ? "shared-workspace-id-error" : undefined} />
  </label>
  <label class="field">
    <span>Shared workspace location</span>
    <input bind:value={workspace.location} disabled={!workspaceSubscription(workspace.id)}
      aria-invalid={errors.location} aria-describedby={errors.location ? "shared-workspace-location-error" : undefined} placeholder="westus2" />
  </label>
</div>
{#if status}<p role="status">{status}</p>{/if}
{#if errors.id}<p id="shared-workspace-id-error">Enter the full Azure resource ID for a Log Analytics workspace.</p>{/if}
{#if errors.location}<p id="shared-workspace-location-error">Enter an Azure region code using letters and numbers.</p>{/if}
