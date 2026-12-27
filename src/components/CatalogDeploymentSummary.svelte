<script lang="ts">
  import { catalogPin, workspaceInputErrors, type SharedWorkspace } from "../lib/catalog-queue";
  import { deploymentFacts } from "../lib/catalog-deployment-summary";
  import type { CatalogEntry } from "../lib/types";

  interface Props {
    queue: { pin: string; title: string; commit: string }[];
    entries: CatalogEntry[];
    workspace: SharedWorkspace;
    onRemove: (pin: string) => void;
  }

  let { queue, entries, workspace, onRemove }: Props = $props();
  let selected = $derived(queue.map((item) => {
    const entry = entries.find((candidate) => catalogPin(candidate) === item.pin);
    return { ...item, entry, facts: deploymentFacts(entry) };
  }));
  let workspaceErrors = $derived(workspaceInputErrors(workspace));
  let workspaceSelected = $derived(Boolean(workspace.id.trim() && workspace.location.trim() &&
    !workspaceErrors.id && !workspaceErrors.location));
</script>

<section aria-labelledby="catalog-deployment-summary">
  <h3 id="catalog-deployment-summary">Combined pre-deployment summary</h3>
  <p>Based on the selected template pins. Review each saved configuration before deployment. Permissions still need to be checked in the selected tenant.</p>
  {#if selected.some(({ facts }) => facts?.workspace === "existing" || facts?.workspace === "insights")}
    <p><strong>Shared Log Analytics workspace</strong>
      {#if workspaceSelected}
        <code>{workspace.id.trim()}</code> ({workspace.location.trim()}). Confirm each template targets its subscription and uses a dedicated resource group outside the workspace group.
      {:else}
        Select an existing workspace and region to share across supported CLI templates.
      {/if}
    </p>
  {/if}
  <ol class="solutions">
    {#each selected as item (item.pin)}
      <li>
        <article aria-label={item.title}>
          <div class="section-toolbar">
            <h4>{item.title} <code>{item.commit.slice(0, 7)}</code></h4>
            <button class="text-button" aria-label={`Remove ${item.title} from queue`} onclick={() => onRemove(item.pin)}>Remove</button>
          </div>
          <dl class="summary-list">
            <div><dt>Permissions and consent</dt><dd>
              {#if item.facts?.permissions}<p>{item.facts.permissions}</p>{/if}
              {#if item.entry?.manifest}
                {#each item.entry.manifest.connections as connection}
                  <p><strong>{connection.name}</strong>{connection.condition || !connection.required ? " (conditional or optional)" : ""}. {connection.reason}
                    {#if connection.scopes?.length}<small>Declared scopes: <code>{connection.scopes.join(", ")}</code></small>{/if}
                    {#each connection.scopeGroups ?? [] as group}
                      <small>{group.condition ? "Conditional scopes" : "Additional scopes"}: <code>{group.scopes.join(", ")}</code></small>
                    {/each}
                  </p>
                {/each}
                {#each item.entry.manifest.permissionChecks ?? [] as check}
                  <p><strong>{check.name}</strong>{check.condition || !check.required ? " (conditional or optional)" : ""}. {check.description}</p>
                {/each}
                {#if !item.facts?.permissions}
                  <small>The contract can omit hook permissions or consent requirements. Review the configured features before running.</small>
                {/if}
              {:else}
                <p>Permission and consent details are unavailable for this pin.</p>
              {/if}
            </dd></div>
            <div><dt>Workspace and resources</dt><dd>
              {#if item.facts?.workspace === "existing"}
                <p>{workspaceSelected ? "Uses the selected existing workspace when Log Analytics notifications are enabled." : "Needs an existing workspace for Log Analytics notifications."}</p>
              {:else if item.facts?.workspace === "insights"}
                <p>Application Insights can use the selected workspace when the subscription and region match. Leave both fields blank to keep the solution-owned workspace.</p>
              {:else if item.facts?.workspace === "none"}
                <p>Uses no shared workspace from this queue.</p>
              {/if}
              <p>{item.facts?.resources ?? "Resource creation and sharing are unknown for this pin."}</p>
            </dd></div>
            <div><dt>Main cost drivers</dt><dd>{item.facts?.costs ?? "Unknown until the resources, tiers, and usage are reviewed."}</dd></div>
          </dl>
        </article>
      </li>
    {/each}
  </ol>
  <p>Actual costs depend on tier, region, and usage. Remove each installation from its own saved project and environment. Review its Azure deletion scope and tenant cleanup, and keep the shared workspace outside the deletion scope. Removing a queue entry leaves saved projects available.</p>
</section>

<style>
  .solutions { padding-inline-start: 1.25rem; }
  .solutions > li { margin-block: 1rem; }
  h4, dd p { margin-block: 0 .35rem; }
  code { overflow-wrap: anywhere; }
</style>
