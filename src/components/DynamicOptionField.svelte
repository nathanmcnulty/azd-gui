<script lang="ts">
  import { createEventDispatcher, onDestroy } from "svelte";
  import { refreshOptionProvider } from "../lib/bridge";
  import type { ConfigurationField, OptionsProviderView, WizardValues } from "../lib/types";

  export let field: ConfigurationField;
  export let value: WizardValues[string];
  export let tenantId: string | undefined;
  const dispatch = createEventDispatcher<{ change: WizardValues[string] }>();
  let view: OptionsProviderView | null = null;
  let loading = false;
  let expired = false;
  let sequence = 0;
  let expiry: ReturnType<typeof setTimeout> | undefined;
  let query = "";
  let manual = false;

  function reset(_providerContext: string) {
    sequence += 1;
    clearTimeout(expiry);
    loading = false;
    expired = false;
    view = null;
    query = "";
    manual = false;
  }

  $: reset(JSON.stringify([field.id, field.optionsProvider, tenantId]));
  $: selected = (Array.isArray(value) ? value : typeof value === "string" && value ? [value] : []).filter((id) => typeof id === "string").map((id) => id.toLowerCase());
  $: filtered = (view?.options ?? []).filter((option) =>
    `${option.label} ${option.value}`.toLowerCase().includes(query.trim().toLowerCase()));
  $: missing = view?.state === "ready" || view?.state === "empty"
    ? selected.filter((id) => !view?.options.some((option) => option.value === id)) : [];

  async function refresh() {
    if (!tenantId || !field.optionsProvider) return;
    const id = ++sequence;
    clearTimeout(expiry);
    loading = true;
    expired = false;
    view = null;
    try {
      const next = await refreshOptionProvider(tenantId, field.optionsProvider);
      if (id !== sequence) return;
      view = next.tenantId === tenantId.toLowerCase() ? next : { state: "unavailable", tenantId: null, options: [] };
      expiry = setTimeout(() => {
        view = null;
        expired = true;
      }, 5 * 60_000);
    } catch {
      if (id === sequence) view = { state: "error", tenantId: null, options: [] };
    } finally {
      if (id === sequence) loading = false;
    }
  }

  function choose(id: string, checked: boolean) {
    const next = field.type === "multiselect"
      ? (checked ? [...selected, id].sort() : selected.filter((value) => value !== id))
      : id;
    dispatch("change", next);
  }

  function manualChange(raw: string) {
    dispatch("change", field.type === "multiselect"
      ? raw.trim() ? raw.split(",").map((id) => id.trim()) : [] : raw.trim());
  }

  onDestroy(() => { sequence += 1; clearTimeout(expiry); });
</script>

<fieldset class="multiselect-field">
  <legend>{field.label}{#if field.required} <em>Required</em>{/if}</legend>
  {#if field.help}<small>{field.help}</small>{/if}
  <small>Synthetic catalog for offline configuration. Blank selects no roles.</small>
  {#if tenantId}<small>Selected tenant <code>{tenantId}</code></small>{/if}
  <div>
    <button type="button" class="secondary compact" disabled={!tenantId || loading} on:click={refresh}>Refresh options</button>
    <button type="button" class="secondary compact" on:click={() => (manual = !manual)}>{manual ? "Hide manual entry" : "Enter IDs manually"}</button>
    {#if selected.length}
      <button type="button" class="secondary compact" on:click={() => dispatch("change", field.type === "multiselect" ? [] : "")}>Clear selection</button>
    {/if}
  </div>
  {#if loading}
    <small role="status">Reading the option catalog…</small>
  {:else if expired}
    <small role="status">Options expired. Refresh to check these IDs.</small>
  {:else if !tenantId}
    <small>Select a tenant to resolve options.</small>
  {:else if view?.state === "empty"}
    <small role="status">No options match this classification.</small>
  {:else if view?.state === "partial"}
    <small role="status">The option catalog was incomplete. Refresh to retry.</small>
  {:else if view?.state === "error" || view?.state === "unavailable"}
    <small role="status">{view.state === "error" ? "Options could not be loaded. Refresh to retry." : "The option catalog is unavailable for this tenant."}</small>
  {:else if view?.state === "ready"}
    <label><span>Search {field.label}</span><input type="search" bind:value={query} /></label>
    {#each filtered as option (option.value)}
      <label class="option-choice">
        <input type={field.type === "multiselect" ? "checkbox" : "radio"} name={field.id}
          checked={selected.includes(option.value)} on:change={(event) => choose(option.value, event.currentTarget.checked)} />
        <span>{option.label}</span>
      </label>
    {:else}
      <small>No options match the search.</small>
    {/each}
  {:else}
    <small>Refresh to resolve options for this tenant.</small>
  {/if}
  {#if missing.length}
    <small role="status">Some selected IDs are missing or outside this classification. Clear them or enter valid IDs.</small>
  {:else if selected.length && view?.state !== "ready"}
    <small>Selected IDs are awaiting a complete option catalog.</small>
  {/if}
  {#if manual}
    <label>
      <span>{field.type === "multiselect" ? "Role definition IDs, comma-separated" : "Role definition ID"}</span>
      <input type="text" value={Array.isArray(value) ? value.join(",") : typeof value === "string" ? value : ""}
        on:change={(event) => manualChange(event.currentTarget.value)} />
    </label>
  {/if}
</fieldset>
