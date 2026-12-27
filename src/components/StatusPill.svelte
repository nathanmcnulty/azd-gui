<script lang="ts">
  import Icon from "./Icon.svelte";
  interface Props {
    tone?: "success" | "warning" | "danger" | "neutral" | "accent";
    label: string;
    dot?: boolean;
  }

  let { tone = "neutral", label, dot = true }: Props = $props();
</script>

<span class={`status-pill ${tone}${dot ? " has-dot" : ""}`}>
  {#if !dot && tone === "success"}<Icon name="check" size={13} />{/if}
  {label}
</span>
