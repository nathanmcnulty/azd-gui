<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import { trapFocus } from "../lib/trap-focus";

  interface Command {
    label: string;
    action: () => void;
  }

  interface Props {
    query: string;
    commands: Command[];
    onClose: () => void;
  }

  let { query = $bindable(), commands, onClose }: Props = $props();

  let dialog = $state<HTMLDialogElement | undefined>();
  let queryInput = $state<HTMLInputElement | undefined>();
  let selectedIndex = $state(0);
  let matchingCommands = $derived(commands.filter((command) =>
    command.label.toLowerCase().includes(query.toLowerCase())
  ));
  $effect.pre(() => {
    if (selectedIndex >= matchingCommands.length) selectedIndex = 0;
  });

  onMount(() => {
    const mountedDialog = dialog;
    if (!mountedDialog) return;
    const previousFocus = document.activeElement as HTMLElement | null;
    if (typeof mountedDialog.showModal === "function") mountedDialog.showModal();
    else mountedDialog.setAttribute("open", "");
    queryInput?.focus();
    return () => {
      if (mountedDialog.open && typeof mountedDialog.close === "function") mountedDialog.close();
      queueMicrotask(() => previousFocus?.isConnected && previousFocus.focus());
    };
  });

  function run(command: Command) {
    command.action();
    query = "";
    onClose();
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    if (!matchingCommands.length) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      selectedIndex = (selectedIndex + 1) % matchingCommands.length;
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      selectedIndex = (selectedIndex - 1 + matchingCommands.length) % matchingCommands.length;
    } else if (event.key === "Enter") {
      event.preventDefault();
      run(matchingCommands[selectedIndex]);
    }
  }
</script>

<dialog bind:this={dialog} {@attach trapFocus} class="command-palette" aria-label="Command palette" aria-modal="true" onkeydown={handleKeydown}>
  <label><Icon name="search" size={17} /><input bind:this={queryInput} bind:value={query} oninput={() => (selectedIndex = 0)} placeholder="Type a command" role="combobox" aria-label="Search commands" aria-expanded="true" aria-controls="command-results" aria-activedescendant={matchingCommands.length ? `command-result-${selectedIndex}` : undefined} /></label>
  <div id="command-results" role="listbox" aria-label="Commands">
    {#each matchingCommands as command, index}
      <button id={`command-result-${index}`} role="option" tabindex="-1" aria-selected={index === selectedIndex} onmouseenter={() => (selectedIndex = index)} onclick={() => run(command)}>
        <Icon name="chevron" size={14} /><span>{command.label}</span>
      </button>
    {/each}
  </div>
  <footer><span><kbd>↑↓</kbd> navigate</span><span><kbd>Enter</kbd> select</span><span><kbd>Esc</kbd> close</span></footer>
</dialog>
