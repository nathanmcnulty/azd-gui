<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { OperationEvent } from "../lib/types";

  interface Props {
    events: OperationEvent[];
    activeOperationId: string | null;
    activeOperationKind: string | null;
    maximized: boolean;
    height: number;
    minimumHeight: number;
    maximumHeight: number;
    onCancel: () => void | Promise<void>;
    onClear: () => void;
    onClose: () => void;
    onResizeStart: (event: PointerEvent) => void;
    onResizeKeydown: (event: KeyboardEvent) => void;
    onToggleMaximize: () => void;
  }

  let {
    events,
    activeOperationId,
    activeOperationKind,
    maximized,
    height,
    minimumHeight,
    maximumHeight,
    onCancel,
    onClear,
    onClose,
    onResizeStart,
    onResizeKeydown,
    onToggleMaximize
  }: Props = $props();
</script>

<section class={["output-panel", { maximized: maximized }]} aria-label="Operation output">
  <!-- Keyboard-focusable separators are interactive under the WAI-ARIA separator pattern. -->
  <!-- A focusable separator supports both pointer and keyboard resizing. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div
    class="output-resize-handle"
    role="separator"
    aria-label="Resize output"
    aria-orientation="horizontal"
    aria-valuemin={minimumHeight}
    aria-valuemax={maximumHeight}
    aria-valuenow={height}
    aria-valuetext={`${height} pixels high`}
    aria-describedby="output-resize-instructions"
    title="Drag, use Up and Down, or press Home and End to resize output"
    tabindex={maximized ? -1 : 0}
    onpointerdown={onResizeStart}
    onkeydown={onResizeKeydown}
  ></div>
  <span id="output-resize-instructions" class="visually-hidden">Use Up and Down to resize. Home sets the minimum height; End sets the maximum height.</span>
  <header>
    <div><Icon name="terminal" size={15} /><strong>OUTPUT</strong><span>azd</span></div>
    <div>
      {#if activeOperationId}<button class="output-cancel" onclick={onCancel}>Cancel {activeOperationKind ?? "operation"}</button>{/if}
      <button title="Clear output" onclick={onClear}>Clear</button>
      <button
        class="output-maximize"
        aria-label={maximized ? "Restore output size" : "Maximize output"}
        title={maximized ? "Restore output size" : "Maximize output"}
        onclick={onToggleMaximize}
      ><Icon name="maximize" size={14} /></button>
      <button aria-label="Close output" onclick={onClose}><Icon name="close" size={15} /></button>
    </div>
  </header>
  <div class="output-lines" role="log" aria-live="polite">
    {#if events.length === 0}<div class="empty-output">Run a check or deployment to see output.</div>{/if}
    {#each events as event}
      <div class={[`output-line ${event.level}`, { system: event.stream === "system" }]}>
        {#if event.stream === "system"}<time>{new Date(event.timestamp).toLocaleTimeString([], { hour12: false })}</time>{/if}
        <span class="output-message">{event.message}</span>
      </div>
    {/each}
  </div>
</section>
