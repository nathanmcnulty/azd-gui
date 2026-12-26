<script lang="ts">
  import type { ExternalTerminalLaunch } from '../lib/types';
  import Icon from './Icon.svelte';
  interface Props {
    handoff: ExternalTerminalLaunch;
    busy?: boolean;
    canRetry?: boolean;
    onCopy: (text: string) => void;
    onRetry: () => void;
    onDismiss: () => void;
  }

  let {
    handoff,
    busy = false,
    canRetry = true,
    onCopy,
    onRetry,
    onDismiss
  }: Props = $props();
</script>

<section class="terminal-launch-notice" aria-label="Terminal handoff">
  <Icon name="terminal" size={18} />
  <div>
  <h2>{handoff.opened ? handoff.historical ? 'Last terminal handoff opened' : 'External terminal opened' : 'Terminal not opened'}</h2>
  <p><strong>Prepared, deployment not observed.</strong> Opening a terminal does not run the command or prove deployment.</p>
  {#if handoff.detail}<p>{handoff.detail}</p>{/if}
  <p>Project directory: <code>{handoff.workingDirectory}</code></p>
  <p>Reviewed command: <code>{handoff.command}</code></p>
  <p>Use this directory in your terminal. Review the source, account and selected environment before running the command yourself. {canRetry ? 'Retry opens a terminal only; it does not prepare the project again.' : 'To try again, use Open external terminal after reviewing the current project checks.'}</p>
  </div>
  <div class="terminal-launch-actions">
    <button class="secondary compact" onclick={() => onCopy(handoff.workingDirectory)}>Copy project directory</button>
    <button class="secondary compact" onclick={() => onCopy(handoff.command)}>Copy command</button>
    {#if canRetry}<button class="secondary compact" disabled={busy} onclick={onRetry}>Retry terminal handoff</button>{/if}
    <button class="secondary compact" onclick={onDismiss} aria-label="Dismiss terminal notice">Dismiss</button>
  </div>
</section>

<style>
  .terminal-launch-notice {
    position: static;
    width: auto;
    margin: 24px 32px;
    grid-template-columns: 20px minmax(0, 1fr);
    align-items: start;
  }
  .terminal-launch-actions {
    grid-column: 2;
    flex-wrap: wrap;
  }
  .terminal-launch-notice code {
    overflow: visible;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  h2 { margin: 0; font-size: 16px; }
  p { margin: 6px 0; }
</style>
