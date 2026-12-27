<script module lang="ts">
  export interface ReleaseTemplate {
    repository: string;
    revision: string;
  }
</script>

<script lang="ts">
  import { onDestroy } from "svelte";
  import type { ProjectSummary } from "../lib/types";
  import { invoke, isTauri } from "@tauri-apps/api/core";
  import { openExternalUrl } from "../lib/bridge";

  interface Props {
    projectPath: string;
    onPrepare?: ((template: ReleaseTemplate) => Promise<void>) | undefined;
    prepareDisabled?: boolean;
    cliAssisted?: boolean;
    onUpgraded?: (project: ProjectSummary, version: string) => void;
  }

  let { projectPath, onPrepare = undefined, prepareDisabled = false, cliAssisted = false, onUpgraded }: Props = $props();

  type PilotUpgrade = { fromTag: string; fromRevision: string; toTag: string; toRevision: string };

  type Update =
    | { state: "sourceUnavailable" }
    | { state: "releaseUnavailable" }
    | { state: "unknown"; version: string; releaseUrl: string; preparation?: ReleaseTemplate | null }
    | { state: "current"; version: string; releaseUrl: string }
    | { state: "ahead"; version: string; installedVersion: string; releaseUrl: string }
    | { state: "available"; version: string; releaseUrl: string; preparation?: ReleaseTemplate | null; pilotUpgrade?: PilotUpgrade; transition: {
        from: string;
        breaking: boolean;
        permissionsChanged: boolean;
        configurationChanged: boolean;
        notes: string;
      } };

  let result = $state<Update>();
  let exactUpgrade = $derived(result?.state === "available" ? result.pilotUpgrade : undefined);
  let preview = $state<{ id: string; output: string } | null>(null);
  let phase = $state<"preview" | "apply" | null>(null);
  let upgradeStatus = $state("");
  let previewGeneration = 0;
  let mounted = true;

  async function discard(id: string) {
    await invoke("discard_pilot_upgrade", { previewId: id }).catch(() => {});
  }

  function cancelPreview() {
    previewGeneration += 1;
    const old = preview;
    preview = null;
    if (old) void discard(old.id);
  }

  onDestroy(() => {
    mounted = false;
    cancelPreview();
  });

  async function previewUpgrade(upgrade: PilotUpgrade) {
    if (phase) return;
    cancelPreview();
    const generation = previewGeneration;
    const path = projectPath;
    phase = "preview";
    upgradeStatus = "";
    try {
      const prepared = await invoke<{ id: string; output: string }>("preview_pilot_upgrade", { projectPath: path, upgrade });
      if (!mounted || generation !== previewGeneration || path !== projectPath) {
        await discard(prepared.id);
        return;
      }
      preview = prepared;
    } catch (error) {
      if (mounted && generation === previewGeneration) upgradeStatus = String(error);
    } finally {
      if (mounted) phase = null;
    }
  }

  async function applyUpgrade() {
    if (!preview || phase) return;
    const id = preview.id;
    preview = null;
    phase = "apply";
    upgradeStatus = "";
    try {
      const { project, version } = await invoke<{ project: ProjectSummary; version: string }>("apply_pilot_upgrade", { previewId: id });
      if (mounted) result = undefined;
      onUpgraded?.(project, version);
    } catch (error) {
      if (mounted) upgradeStatus = String(error);
    } finally {
      if (mounted) phase = null;
    }
  }
  let checking = $state(false);
  let linkFailed = $state(false);
  let preparing = $state(false);
  let preparationFailed = $state(false);

  async function prepare(template: ReleaseTemplate) {
    preparing = true;
    preparationFailed = false;
    try {
      await onPrepare?.(template);
    } catch {
      preparationFailed = true;
    } finally {
      preparing = false;
    }
  }

  async function check() {
    cancelPreview();
    upgradeStatus = "";
    checking = true;
    result = undefined;
    linkFailed = false;
    preparationFailed = false;
    try {
      result = isTauri()
        ? await invoke<Update>("check_solution_update", { projectPath, includeLegacy: true })
        : { state: "releaseUnavailable" };
    } catch {
      result = { state: "releaseUnavailable" };
    } finally {
      checking = false;
    }
  }

  async function openRelease(url: string) {
    linkFailed = false;
    try {
      await openExternalUrl(url);
    } catch {
      linkFailed = true;
    }
  }
</script>

<section class="workspace-panel full" aria-label="Solution updates" aria-busy={checking}>
  <div class="section-toolbar">
    <div>
      <h2>Solution updates</h2>
      <p>Compare this project's saved source pin with its latest stable GitHub release.</p>
    </div>
    <button class="secondary" disabled={checking || preparing || Boolean(phase)} onclick={check}>
      {checking ? "Checking solution updates…" : "Check for solution updates"}
    </button>
  </div>

  {#if result}
    <div role="status">
      {#if result.state === "sourceUnavailable"}
        <p>This project has no supported saved GitHub source pin. Update status is unknown.</p>
      {:else if result.state === "releaseUnavailable"}
        <p>Could not read a stable versioned release. Update status is unknown.</p>
      {:else if result.state === "unknown"}
        <p>Release {result.version} is published. The transition from this project's saved pin is unknown.</p>
        {#if cliAssisted}
          <p>A local commit without a matching published release tag can have an unknown transition.</p>
        {/if}
      {:else if result.state === "current"}
        <p>The saved source pin matches release {result.version}.</p>
      {:else if result.state === "ahead"}
        <p>The saved source pin is version {result.installedVersion}, newer than the published release {result.version}.</p>
      {:else if result.state === "available"}
        <p>Release {result.version} is available for saved version {result.transition.from}.</p>
        <ul>
          <li>{result.transition.breaking ? "Breaking changes declared" : "No breaking changes declared"}</li>
          <li>{result.transition.permissionsChanged ? "Permission changes declared" : "No permission changes declared"}</li>
          <li>{result.transition.configurationChanged ? "Configuration changes declared" : "No configuration changes declared"}</li>
        </ul>
        <p>{result.transition.notes}</p>
      {/if}
    </div>
    {#if "releaseUrl" in result}
      {const url = $derived(result.releaseUrl)}
      <button class="text-button" onclick={() => openRelease(url)}>Open release on GitHub</button>
    {/if}
    {#if onPrepare && "preparation" in result && result.preparation}
      {const template = $derived(result.preparation)}
      <button class="secondary" disabled={preparing || prepareDisabled} onclick={() => prepare(template)}>
        {preparing ? "Inspecting release…" : "Configure release as a new project"}
      </button>
    {/if}
    {#if exactUpgrade && onUpgraded}
      <h3>Local solution upgrade</h3>
      <p>{exactUpgrade.fromTag} → {exactUpgrade.toTag} · <code>{exactUpgrade.toRevision}</code></p>
      {#if preview}
        <pre aria-label="Upgrade preview">{preview.output}</pre>
        <button class="primary" disabled={prepareDisabled || Boolean(phase)} onclick={applyUpgrade}>Review and apply upgrade</button>
        <button class="secondary" onclick={cancelPreview}>Discard upgrade preview</button>
      {:else}
        <button class="secondary" disabled={prepareDisabled || Boolean(phase)} onclick={() => {
          if (exactUpgrade) void previewUpgrade(exactUpgrade);
        }}>{phase === "preview" ? "Previewing upgrade…" : "Preview local upgrade"}</button>
        {#if phase === "preview"}<button class="secondary" onclick={cancelPreview}>Cancel preview</button>{/if}
        {#if phase === "apply"}<p role="status">Applying reviewed patch…</p>{/if}
      {/if}
    {/if}
    {#if upgradeStatus}<p role="alert">{upgradeStatus}</p>{/if}
    {#if preparationFailed}<p role="alert">Could not inspect the exact release template.</p>{/if}
    {#if linkFailed}<p role="alert">Could not open the release page.</p>{/if}
  {/if}
</section>


<style>
  pre { white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
