<script module lang="ts">
  export interface ReleaseTemplate {
    repository: string;
    revision: string;
  }
</script>

<script lang="ts">
  import { invoke, isTauri } from "@tauri-apps/api/core";
  import { openExternalUrl } from "../lib/bridge";

  interface Props {
    projectPath: string;
    onPrepare?: ((template: ReleaseTemplate) => Promise<void>) | undefined;
    prepareDisabled?: boolean;
    cliAssisted?: boolean;
    onCopy?: (command: string) => void;
  }

  let { projectPath, onPrepare = undefined, prepareDisabled = false, cliAssisted = false, onCopy }: Props = $props();

  type PilotUpgrade = { fromTag: string; fromRevision: string; toTag: string; toRevision: string };

  function upgradeCommand(upgrade: PilotUpgrade, apply: boolean) {
    const { fromTag, fromRevision, toTag, toRevision } = upgrade;
    if (![fromTag, toTag].every((tag) => /^v[0-9]+\.[0-9]+\.[0-9]+$/.test(tag)) ||
        ![fromRevision, toRevision].every((revision) => /^[0-9a-f]{40}$/.test(revision))) return null;
    return [
      '& {',
      '    $source = Read-Host "Path to the trusted source clone"',
      '    if (-not $source) { throw "Choose a trusted source clone." }',
      `    $from = git -C $source rev-parse --verify 'refs/tags/${fromTag}^{commit}'`,
      `    if ($LASTEXITCODE -ne 0 -or $from -cne '${fromRevision}') { throw "Installed release tag differs from the reviewed notice." }`,
      `    $to = git -C $source rev-parse --verify 'refs/tags/${toTag}^{commit}'`,
      `    if ($LASTEXITCODE -ne 0 -or $to -cne '${toRevision}') { throw "Target release tag differs from the reviewed notice." }`,
      `    ./scripts/Update-Solution.ps1 -Source $source -From '${fromTag}' -To '${toTag}'${apply ? " -Apply" : ""}`,
      '}'
    ].join("\n");
  }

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
  let exactUpgrade = $derived(cliAssisted && result?.state === "available" ? result.pilotUpgrade : undefined);
  let preview = $derived(exactUpgrade ? upgradeCommand(exactUpgrade, false) : null);
  let apply = $derived(exactUpgrade ? upgradeCommand(exactUpgrade, true) : null);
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
    checking = true;
    result = undefined;
    linkFailed = false;
    preparationFailed = false;
    try {
      result = isTauri()
        ? await invoke<Update>("check_solution_update", { projectPath })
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
    <button class="secondary" disabled={checking || preparing} onclick={check}>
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
          <p>A local commit without a matching published release tag can have an unknown transition. Use the reviewed local upgrade instructions for this project.</p>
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
    {#if onCopy && preview && apply}
      <h3>Preview and apply with PowerShell</h3>
      <p>From this project directory, preview the local patch first. Both commands check the tags in your trusted clone against the reviewed release commits. Run Apply separately after reviewing the preview and release notice. The GUI retains the original preparation pin after a local upgrade.</p>
      <button class="secondary" onclick={() => { if (preview) onCopy?.(preview); }}>Copy upgrade preview command</button>
      <button class="secondary" onclick={() => { if (apply) onCopy?.(apply); }}>Copy upgrade apply command</button>
    {/if}
    {#if preparationFailed}<p role="alert">Could not inspect the exact release template.</p>{/if}
    {#if linkFailed}<p role="alert">Could not open the release page.</p>{/if}
  {/if}
</section>
