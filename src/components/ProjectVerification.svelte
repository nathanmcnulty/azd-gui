<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte';
  import { invoke, isTauri } from '@tauri-apps/api/core';
  import { onOperationEvent, cancelOperation } from '../lib/bridge';
  import type { ProjectSummary, OperationEvent } from '../lib/types';
  let target = $state.raw<{ tenant?: string; subscription?: string; resourceGroup?: string; digest?: string }>({});
  interface Props {
    project: ProjectSummary;
    verificationContext?: unknown;
    onFinished?: (event: OperationEvent) => void;
  }

  let { project, verificationContext = null, onFinished }: Props = $props();
  let operation = $state.raw<string | null>(null);
  let starting = $state(false);
  let cancelling = $state(false);
  let completion = $state.raw<OperationEvent | null>(null);
  let listening = $state(false);
  let generation = 0;
  let status = $state('Not checked in this session. Saved validation reports are historical records.');
  let previous = $state('');
  let unlisten = () => {};
  const early = new Map<string, OperationEvent>();
  function invalidate(refresh = true) {
    generation += 1;
    starting = false;
    cancelling = false;
    completion = null;
    early.clear();
    status = 'Stale / not checked for this account, environment, source and configuration.';
    const old = operation; operation = null;
    if (old) void cancelOperation(old).catch(() => {});
    target = {};
    if (refresh) void readTarget(generation);
  }
  async function readTarget(current: number) {
    if (!isTauri() || !project.environment) return;
    try {
      const value = await invoke<typeof target>('get_project_verification_target', { projectPath: project.path, environment: project.environment });
      if (current === generation) target = value;
    } catch { if (current === generation) status = 'Saved target could not be read. Refresh the project configuration before checking.'; }
  }
  function event(value: OperationEvent) {
    if (value.kind !== 'validate' || !['succeeded','failed','cancelled'].includes(value.state)) return;
    if (starting && !operation) { early.set(value.operationId, value); return; }
    if (value.operationId !== operation) return;
    operation = null;
    cancelling = false;
    completion = value;
    status = value.state === 'succeeded' ? 'Read-only validation completed. Review the report for resource group access; this does not prove application behavior.' : value.state === 'cancelled' ? 'Check cancelled. Previous reports remain historical. Retry when ready.' : 'Check failed. Review the report and current account access, then retry. No sign-in was started.';
    onFinished?.(value);
  }
  async function run() {
    if (!target.digest || !listening || !project.environment || starting || operation) return;
    const current = ++generation;
    starting = true; status = 'Starting read-only resource group validation…'; early.clear();
    try {
      if (!isTauri()) throw new Error('Desktop required');
      const id = await invoke<string>('start_project_verification', { projectPath: project.path, environment: project.environment, expectedTargetDigest: target.digest });
      if (current !== generation) {
        await cancelOperation(id).catch(() => {});
        return;
      }
      operation = id;
      starting = false;
      const terminal = early.get(id);
      early.clear();
      if (terminal) {
        event(terminal);
      } else if (cancelling) {
        void requestCancellation(id, current);
      } else {
        status = 'Checking the saved tenant, subscription and resource group using the existing Azure CLI account.';
      }
    } catch {
      if (current === generation) {
        status = cancelling
          ? 'The check did not start. Retry when ready.'
          : 'Check could not start. Confirm the saved target and existing Azure CLI sign-in, then retry. No template hooks were run.';
        cancelling = false;
      }
    } finally {
      if (current === generation) starting = false;
    }
  }

  async function requestCancellation(id: string, current: number) {
    try {
      await cancelOperation(id);
    } catch {
      if (current === generation && operation === id) {
        cancelling = false;
        status = 'Cancellation could not be confirmed. Waiting for the operation to finish.';
      }
    }
  }

  function cancel() {
    if (cancelling || (!starting && !operation)) return;
    cancelling = true;
    status = 'Cancellation requested. Waiting for the operation to finish.';
    if (operation) void requestCancellation(operation, generation);
  }
  onMount(() => { let active = true; void onOperationEvent(event).then(stop => { if (active) { unlisten = stop; listening = true; } else stop(); }).catch(() => { if (active) status = 'Operation updates are unavailable. Reopen the project before checking.'; }); return () => { active = false; unlisten(); }; });
  onDestroy(() => invalidate(false));
  let key = $derived(JSON.stringify([project.path, project.environment, project.templateId, project.revision, verificationContext]));
  $effect.pre(() => {
    const current = key;
    if (untrack(() => previous) !== current) { previous = current; untrack(invalidate); }
  });
</script>
<section class="workspace-panel full" aria-label="Supported verification">
  <h2>Verify the deployment check</h2>
  <p>The project’s saved environment is the verification target. A changed azd default does not select another target.</p>
  <p>Target: {project.environment ?? 'Choose an environment'} · {project.path}</p>
  <dl class="summary-list columns"><div><dt>Tenant</dt><dd>{target.tenant || 'Saved tenant required'}</dd></div><div><dt>Subscription</dt><dd>{target.subscription || 'Saved subscription required'}</dd></div><div><dt>Resource group</dt><dd>{target.resourceGroup || 'Saved deployed group required'}</dd></div></dl>
  <p>Reads the saved tenant, subscription and deployed resource group with the existing Azure CLI account. Writes a private local validation report. No interactive sign-in or project hooks.</p>
  <p role="status">{status}</p>
  {#if completion}
    <dl class="summary-list columns">
      <div><dt>Finished</dt><dd><time datetime={completion.timestamp}>{completion.timestamp}</time></dd></div>
      <div><dt>Process exit code</dt><dd>{completion.exitCode ?? 'Unavailable'}</dd></div>
    </dl>
  {/if}
  <button class="primary" disabled={!target.digest || !listening || !project.environment || starting || !!operation} onclick={run}>Run read-only validation</button>
  <button class="secondary" disabled={cancelling || (!starting && !operation)} onclick={cancel}>Cancel validation</button>
  <p>Next: review each recorded check. Resolve failed access or missing resource group checks before retrying. When finished, review cleanup for the dedicated group; deleting it requires separate approval.</p>
</section>
