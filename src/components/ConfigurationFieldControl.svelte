<script lang="ts">
  import type { ConfigurationField, ConnectionTarget, WizardValues } from "../lib/types";
  import { acknowledgementMessage } from "../lib/acknowledgements";
  import DynamicOptionField from "./DynamicOptionField.svelte";
  import SecurityGroupPicker from "./SecurityGroupPicker.svelte";

  interface Props {
    field: ConfigurationField;
    value?: WizardValues[string];
    configuredSensitive?: boolean;
    acknowledgementAvailable?: boolean;
    providerCount?: number | undefined;
    optionsTenantId?: string | undefined;
    lookupTarget?: ConnectionTarget | null;
    onChange?: (value: WizardValues[string]) => void;
    onProviderRefresh?: () => void;
  }

  let {
    field,
    value = "",
    configuredSensitive = false,
    acknowledgementAvailable = true,
    providerCount = undefined,
    optionsTenantId = undefined,
    lookupTarget = null,
    onChange,
    onProviderRefresh
  }: Props = $props();

  let selectedValues = $derived(Array.isArray(value)
    ? value
    : typeof value === "string" && value
      ? value.split(",").map((item) => item.trim()).filter(Boolean)
      : []);
  let selectedOption = $derived(field.options?.find((option) => option.value === value));
  let sensitive = $derived(field.sensitive || field.type === "secret");
  let fallbackPattern = $derived(["tenant", "subscription", "entraObject"].includes(field.type)
    ? "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"
    : field.type === "location"
      ? "[A-Za-z0-9]{1,64}"
      : field.type === "resourceGroup"
        ? "[A-Za-z0-9._()\\-]{1,90}"
        : undefined);
  let placeholder = $derived(configuredSensitive
    ? "Configured — enter to replace"
    : field.placeholder ??
      (field.type === "tenant" || field.type === "subscription" || field.type === "entraObject"
        ? "00000000-0000-0000-0000-000000000000"
        : field.type === "location"
          ? "westus2"
          : field.type === "resourceGroup"
            ? "rg-example"
            : ""));

  function change(value: WizardValues[string]) {
    onChange?.(value);
  }

  function toggleOption(optionValue: string, checked: boolean) {
    const next = checked
      ? [...selectedValues, optionValue]
      : selectedValues.filter((value) => value !== optionValue);
    change(next);
  }
</script>

<div class={["field", { full: field.type === "multiselect" || sensitive || Boolean(field.optionsProvider) }]}>
  {#if field.type === "acknowledgement"}
    <label class="toggle-line card">
      <input type="checkbox" checked={value === true} disabled={!acknowledgementAvailable} required aria-required="true"
        aria-invalid={value !== true} aria-describedby={`acknowledgement-${field.id}-message`}
        onchange={(event) => change(event.currentTarget.checked)} />
      <span><strong>{field.label} <em>Required</em></strong>
        {#if field.help}<small>{field.help}</small>{/if}
      </span>
    </label>
    <small id={`acknowledgement-${field.id}-message`}>{!acknowledgementAvailable ? (field.acknowledgementProvider ? "A complete verified role result and valid selections are required. Refresh tenant roles in the PIM planner." : "Select an available tenant and controlling scope before acknowledging.") : value === true ? "Accepted for the current scope and tenant." : acknowledgementMessage(field)}</small>
    {#if providerCount !== undefined}<small>{providerCount} roles in the complete verified result</small>{/if}
    {#if field.acknowledgementProvider}
      <button type="button" class="secondary compact" onclick={onProviderRefresh}>Recheck local role evidence</button>
    {/if}
  {:else if field.type === "boolean"}
    <label class="toggle-line card">
      <input type="checkbox" checked={Boolean(value)} onchange={(event) => change(event.currentTarget.checked)} />
      <span>
        <strong>{field.label}{#if field.required} <em>Required</em>{/if}</strong>
        {#if field.help}<small>{field.help}</small>{/if}
      </span>
    </label>
  {:else if field.optionsProvider}
    <DynamicOptionField {field} {value} tenantId={optionsTenantId ?? lookupTarget?.tenantId}
      onChange={change} />
  {:else if field.type === "select"}
    <label>
      <span>{field.label}{#if field.required} <em>Required</em>{/if}</span>
      <select value={String(value ?? "")} onchange={(event) => change(event.currentTarget.value)} required={field.required}>
        <option value="">Choose a value</option>
        {#each field.options ?? [] as option}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
      {#if selectedOption?.description}<small class="option-description">{selectedOption.description}</small>{/if}
    </label>
  {:else if field.type === "multiselect"}
    <fieldset class="multiselect-field">
      <legend>{field.label}{#if field.required} <em>Required</em>{/if}</legend>
      {#each field.options ?? [] as option}
        <label class="option-choice">
          <input
            type="checkbox"
            checked={selectedValues.includes(option.value)}
            onchange={(event) => toggleOption(option.value, event.currentTarget.checked)}
          />
          <span>
            <strong>{option.label}</strong>
            {#if option.description}<small>{option.description}</small>{/if}
          </span>
        </label>
      {/each}
      {#if field.help}<small>{field.help}</small>{/if}
    </fieldset>
  {:else}
    <label>
      <span>{field.label}{#if field.required} <em>Required</em>{/if}</span>
      <input
        type={sensitive ? "password" : "text"}
        value={String(value ?? "")}
        placeholder={placeholder}
        autocomplete={sensitive ? "new-password" : "off"}
        oninput={(event) => change(event.currentTarget.value)}
        required={field.required}
        pattern={field.pattern ?? fallbackPattern}
      />
      {#if field.help}<small>{field.help}</small>{/if}
    </label>
  {/if}
  {#if field.type !== "boolean" && sensitive}<small class="sensitive-note">This value is never saved in the app draft or logs.</small>{/if}
  {#if ["entraObject", "tenant", "subscription", "location", "resourceGroup"].includes(field.type)}
    <small class="field-type-note">{field.type === "entraObject" && field.environmentVariable === "AZD_GUI_PIM_REVIEW_APPLICATION_CLIENT_ID" ? "Enter the application (client) ID from the app registration." : field.type === "entraObject" ? "Enter a Microsoft Entra object ID." : field.type === "tenant" ? "Enter a tenant ID." : field.type === "subscription" ? "Enter a subscription ID." : field.type === "location" ? "Enter an Azure region name." : "Enter an Azure resource group name."}</small>
  {/if}
  {#if field.lookup === "securityGroup" && field.type === "entraObject" && !sensitive}
    {#if lookupTarget}
      <SecurityGroupPicker target={lookupTarget} value={String(value ?? "")} onChange={change} />
    {:else}
      <small>Group search is available in the deployment wizard after choosing an Azure tenant and subscription. You can enter the ID manually.</small>
    {/if}
  {/if}
  <small><code>{field.environmentVariable}</code></small>
</div>
