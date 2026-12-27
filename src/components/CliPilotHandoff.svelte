<script lang="ts">
  import type { PilotTerminalAction } from "../lib/types";
  import { cliPilotKind } from "../lib/cli-pilot";

  interface Props {
    templateId: string;
    directory: string;
    environment: string;
    onCopy: (value: string) => void;
    onLaunch?: (action: PilotTerminalAction) => void;
    launchDisabled?: boolean;
  }

  let { templateId, directory, environment, onCopy, onLaunch, launchDisabled = false }: Props = $props();
  let kind = $derived(cliPilotKind(templateId));
  let target = $derived(/^(?!\.{1,2}$)[a-z0-9_.()-]{1,64}$/i.test(environment) ? `"${environment}"` : "");
  let deploy = $derived(target ? `azd up --environment ${target}` : "");
  let remove = $derived(target ? `azd down --environment ${target}` : "");
  let workspaceVariable = $derived(kind === "pim" ? "AZD_PIM_SENTINEL_WORKSPACE_RESOURCE_ID" : "AZD_CA_LOG_ANALYTICS_WORKSPACE_RESOURCE_ID");
  let workspacePreview = $derived(target && kind ? [
    `$workspaceId = azd env get-value ${workspaceVariable} --environment ${target} --no-prompt`,
    'if ($LASTEXITCODE -ne 0 -or -not $workspaceId) { throw "The saved workspace ID could not be read." }',
    `./scripts/Select-SharedWorkspace.ps1 -Environment ${target} -ResourceId $workspaceId`
  ].join("\n") : "");
</script>

<section class="workspace-panel full" aria-label="CLI pilot handoff">
  <h2>Continue in your terminal</h2>
  {#if onLaunch}<p>Review the saved scope to launch interactive azd. The terminal handles sign-in and azd prompts.</p>{/if}
  <p>For manual use, open your terminal in <code>{directory}</code> and use the selected azd environment. Confirm the tenant and subscription in azd and Azure CLI. Use the template's standard Microsoft Graph PowerShell sign-in, consent and approval prompts.</p>
  <button class="secondary compact" onclick={() => onCopy(directory)}>Copy project directory</button>

  {#if target}
    <h3>Preview the shared workspace</h3>
    <p>Run this in PowerShell 7.6 from the project directory. Check that the selector returns the intended workspace and region.</p>
    <pre><code>{workspacePreview}</code></pre>
    <button class="secondary compact" onclick={() => onCopy(workspacePreview)}>Copy workspace preview command</button>

    <h3>Deploy</h3>
    <p>Run <code>{deploy}</code> after review.</p>
    {#if kind === "pim"}
      <p>Start in plan mode with notifications disabled and review the selected roles. For notifications, confirm the shared workspace receives Entra AuditLogs, set <code>AZD_PIM_NOTIFICATION_MODE=sentinel</code> and supply the private Teams Workflow callback in the local azd environment. Set <code>AZD_PIM_MODE=enforced</code> only after reviewing the role and policy changes. Rerun the command and confirm the tenant at the CLI prompt. Leave session revocation off for this pilot.</p>
    {:else}
      <p>Confirm the workspace receives <code>AADRiskyUsers</code> and <code>AADUserRiskEvents</code>, and verify the saved emergency-access group. Keep Conditional Access in report-only mode. Report-only setup still writes policies to Entra. Supply the administrator Teams channel link when prompted or set <code>AZD_CA_ADMIN_TEAMS_CHANNEL_LINK</code> in the selected local environment first. Complete Teams connector authorization in the CLI flow. The first Log Analytics invocation seeds state before delivery.</p>
    {/if}
    {#if onLaunch}<button class="primary" disabled={launchDisabled} onclick={() => onLaunch?.("up")}>Review and launch deployment</button>{/if}
    <button class="secondary compact" onclick={() => onCopy(deploy)}>Copy azd up command</button>

    <h3>Upgrade</h3>
    <p>Use Solution updates to review and apply a verified release locally. For a manual upgrade, run <code>scripts/Update-Solution.ps1</code> from the reviewed target checkout while keeping your working directory in the installed project. Pass the trusted source clone and explicit stable release tags. Preview the patch before applying it. The GUI records the installed pin after a verified GUI upgrade. Preserve ownership checkpoints and the workspace binding. Review the local changes and rerun the standard CLI flow only after approval.</p>

    <h3>Remove</h3>
    <p>Before running <code>{remove}</code>, verify the exact Azure deletion scope. Keep the shared workspace and the other pilot's resource group outside the deletion scope. Review tenant cleanup against saved ownership records separately.</p>
    {#if kind === "pim"}
      <p>Default removal preserves Entra configuration. The optional Conditional Access cleanup leaves PIM rules and authentication contexts for separate review.</p>
    {:else}
      <p>Default removal preserves Conditional Access. Review any opt-in cleanup separately and retain Teams connector grants used by other deployments.</p>
    {/if}
    {#if onLaunch}<button class="danger" disabled={launchDisabled} onclick={() => onLaunch?.("down")}>Review and launch removal</button>{/if}
    <button class="secondary compact" onclick={() => onCopy(remove)}>Copy azd down command</button>
  {:else}
    <p>Select a saved environment to get the exact CLI commands.</p>
  {/if}
</section>

<style>
  code { overflow-wrap: anywhere; }
  pre { white-space: pre-wrap; }
</style>
