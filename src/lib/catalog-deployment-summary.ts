import bundledCatalog from "../../catalog/azd-gui.catalog.json";
import { catalogPin } from "./catalog-queue";
import type { CatalogEntry } from "./types";

type DeploymentFacts = {
  revision: string;
  workspace?: "existing" | "insights" | "own" | "none";
  permissions?: string;
  resources: string;
  costs: string;
};

// These deployment facts describe the reviewed source revisions. Catalog
// connections and permission checks remain the source of declared requirements.
const reviewed: Record<string, DeploymentFacts> = {
  "pim-notifications-cli": {
    revision: "13e2a5a9e6e672d26db5995de7dd397e1fce0a6c",
    workspace: "existing",
    permissions: "Plan uses delegated Graph reads for roles, PIM policies, authentication contexts, and Conditional Access. Opt-in enforcement requires delegated writes to PIM rules, authentication contexts, and Conditional Access. Review Graph consent in the CLI and authorize the Teams Workflow destination separately.",
    resources: "Plan starts with notifications off. Sentinel notifications add a scheduled query alert, action group, and Logic App in the PIM resource group.",
    costs: "When notifications are enabled, alert evaluations and Logic App actions. Workspace ingestion and retention are managed with the shared workspace."
  },
  "risk-based-ca-cli": {
    revision: "dafc3e929c51715614e6b80554c747a482368d8d",
    workspace: "existing",
    permissions: "Report-only still writes Conditional Access policies. The CLI requires delegated Graph access to Conditional Access, directory roles, and the exclusion group. It may require Graph consent and separate Teams connector authorization. The notification identity receives Azure Blob Data Contributor for its own storage.",
    resources: "Adds its own scheduled query alert, action group, Logic App, managed identity, and checkpoint and dead-letter storage. Teams connector delivery adds a separate connection and workflow.",
    costs: "Alert evaluations, Logic App actions, and storage capacity and operations. Workspace ingestion and retention are managed with the shared workspace."
  },
  "maester-automation": {
    revision: "065d4caa99e02281a8480c99a450defb9ad0d2ea",
    workspace: "none",
    permissions: "Setup grants Graph application roles to the Automation managed identity. Selected features can add Exchange and Teams roles, Azure Reader, Mail.Send, or delegated consent for the App Service dashboard.",
    resources: "Creates an Automation Account, runbook, schedule, and report storage. An App Service dashboard is optional.",
    costs: "Automation job runtime, report storage, and the selected App Service tier if the dashboard is enabled."
  },
  myworkid: {
    revision: "00f38a41eb0a80308ca630688cf73188794e24a5",
    workspace: "own",
    resources: "Creates its own resource group, Log Analytics workspace, Application Insights, Key Vault, and App Service resources.",
    costs: "App Service tier and runtime, telemetry ingestion and retention, and Key Vault operations."
  },
  "entra-health-monitoring": {
    revision: "d6e3926f9c68d2ee976ce44fa37a2858d5873961",
    workspace: "none",
    resources: "Creates Logic Apps and a Teams connection in its deployment scope.",
    costs: "Logic App executions and connector actions."
  },
  "auth-notifications": {
    revision: "5f0ac58d2d9f59b21eded9c064e37c34c1c41a24",
    workspace: "insights",
    permissions: "Review Graph application roles for the notification identity and the configured Exchange or Teams delivery permissions in the terminal.",
    resources: "A Flex Consumption Function, storage, Insights, and optional Teams bot in the solution group.",
    costs: "Function executions, storage capacity and requests, and telemetry ingestion and retention."
  },
  "device-notifications": {
    revision: "2aab1f30d171823488aeb49a90319af4f0c2521a",
    workspace: "insights",
    permissions: "Review Graph and Intune permissions for the selected monitoring scope, and authorize the configured delivery routes separately.",
    resources: "A Flex Consumption Function, storage, Insights, and optional Teams bot in the solution group.",
    costs: "Function executions, queue and state storage, and telemetry ingestion and retention."
  },
  "emergency-access": {
    revision: "776e1af880e0adbf22b95550c09f28ed0ed7850a",
    permissions: "Review Entra access for the existing emergency group and the permissions for the selected Azure Monitor or Sentinel delivery mode.",
    resources: "The chosen mode determines the Automation, Functions, Azure Monitor, and Sentinel resources. Existing alert workspaces are configured in the CLI.",
    costs: "Automation and Functions use, alert evaluations, and workspace ingestion and retention where enabled."
  },
  sysmon: {
    revision: "5a6ed9652b9cf5b8328f701c82494908916cff8f",
    permissions: "Review Azure resource permissions and any additional Intune publishing or Azure VM Run Command authority before selecting endpoints.",
    resources: "Can create a data collection rule and endpoint associations for an existing workspace selected in the terminal.",
    costs: "Sysmon event ingestion and retention when Azure Monitor routing is enabled."
  },
  "maester-azuredevops": {
    revision: "0d4c405ef96ffc4c623ac5d5bc4bb3432086fef8",
    permissions: "Review Azure DevOps project and service connection access, and the assessment identity's selected Graph roles.",
    resources: "An Azure DevOps pipeline and service connection with Azure report storage and an optional viewer.",
    costs: "Pipeline usage, report storage and requests, and any selected viewer hosting."
  },
  "maester-containerappjob": {
    revision: "402a999d7cfdfb1e90f269b1f3fbd7855088a4df",
    permissions: "Review the job identity's Graph roles and any selected registry and Azure access.",
    resources: "A Container Apps job and environment, report storage, and an optional registry and viewer.",
    costs: "Job execution, storage and network usage, and any selected registry or viewer."
  },
  "maester-functionapp": {
    revision: "65472c3e4fa94e4b85f5c59698bd6f0689afdb2f",
    permissions: "Review Graph application roles for the Function identity and additional grants for selected assessments.",
    resources: "A timer-triggered Function App, report and runtime storage, and an optional viewer.",
    costs: "The selected Function hosting plan, storage capacity and requests, and any selected viewer."
  },
  "advanced-auditing": {
    revision: "1946fb58b67a0b3eb3b1707e4ee0054e99660041",
    permissions: "Review Graph consent and the Exchange and Purview authority required for tenant-wide audit and retention changes.",
    resources: "Creates Azure Automation and can configure monitoring and alert rules.",
    costs: "Automation job runtime and enabled alert evaluations."
  },
  "device-cleanup": {
    revision: "c209015881563e70dd4b4352a7fb00d2c14db76b",
    permissions: "Review the template’s deployment plan and workload permissions before provisioning. Discovery defaults still grant permissions and create or reuse tenant groups.",
    resources: "Creates Azure Automation, Key Vault, and a Logic App. Tenant groups and previously applied device actions require separate cleanup.",
    costs: "Automation runtime, Logic App actions, and Key Vault operations."
  },
  "cloud-pc-recommendations": {
    revision: "75d47badc9275503f1cdb48dcf5442f5c27b6346",
    permissions: "Review CloudPC.Read.All and DeviceManagementManagedDevices.Read.All. Optional recommendation reports require CloudPC.ReadWrite.All.",
    resources: "Creates a timer Function with managed identity, storage, Application Insights and Log Analytics. Dry run suppresses delivery by default.",
    costs: "Function executions, storage, log ingestion and retention."
  },
  "defender-reporting": {
    revision: "1d79c49bcfb4504e0f2f3858066730c4a1fdd85e",
    permissions: "Review Defender data permissions and report access. Without a group restriction, managed hosted authentication allows all authenticated tenant users.",
    resources: "Choose Functions or Automation, review storage and the optional hosted dashboard, and protect retained report data.",
    costs: "Compute, storage, monitoring and any hosted dashboard resources."
  },
  "entra-iga": {
    revision: "8dc8d9b8cd9769c40c1e5cd3687b76cbfbd4fac0",
    permissions: "Review the reconciler’s Graph application grants, Azure roles, and selected governance policy scope.",
    resources: "Creates a Function App, storage, and monitoring. Some configurations also use Logic Apps.",
    costs: "Function executions, storage, telemetry, and any enabled Logic App actions."
  },
  "global-secure-access": {
    revision: "1e558024c7522c66d1123849dab296102f8071dc",
    permissions: "Review the applicable administrator roles and Graph consent for any enabled features. GSA or Intune licensing may apply.",
    resources: "The default creates an Azure resource group. Customer-managed TLS can add Key Vault and CRL storage.",
    costs: "Key Vault operations and storage when customer-managed TLS is enabled."
  },
  "verified-id": {
    revision: "3ab2f46d8f6f92788effd8dadf4267702302ad9f",
    permissions: "Review Entra Verified ID administrator access and Key Vault permissions. Domain verification is part of the configured path.",
    resources: "Creates a Key Vault and can deploy a static site for domain verification.",
    costs: "Key Vault operations and any selected static-site hosting."
  },
  "santa": {
    revision: "efff414ca669dab0204a0076ba69686fd9feee43",
    permissions: "The opted-in Intune path requires approved Graph access and exact pilot group and managed-device scope.",
    resources: "The default AZD path provisions an empty resource group. The opt-in Intune path stages profiles and the Santa PKG for a pilot Mac.",
    costs: "Intune licensing applies to the managed deployment. The reviewed default does not deploy Azure compute."
  },
  "deployment-check": {
    revision: "043a564f4f3382a2e199e19dc072404252022b2b",
    workspace: "none",
    resources: "Creates a resource group for deployment validation.",
    costs: "The reviewed template declares no metered workload resources."
  },
  "pim-pilot": {
    revision: "13e2a5a9e6e672d26db5995de7dd397e1fce0a6c",
    workspace: "none",
    permissions: "The selected-role plan uses read-only Graph scopes. Enforcement has its own existing review and delegated Graph permission requirements.",
    resources: "Native selected-role PIM operates on Entra role rules and Conditional Access. Notification resources belong to the separate CLI-assisted entry.",
    costs: "No Azure notification meters in this workflow. Entra licensing still applies."
  },
  "pim-application-adoption": {
    revision: "13e2a5a9e6e672d26db5995de7dd397e1fce0a6c",
    workspace: "none",
    resources: "Reviews existing application and workflow identity evidence and records local ownership.",
    costs: "The adoption review creates no Azure resources."
  }
};

export function deploymentFacts(entry: CatalogEntry | undefined): DeploymentFacts | undefined {
  if (!entry?.trusted || entry.source !== "bundled") return;
  const fact = reviewed[entry.id];
  const bundled = bundledCatalog.entries.find(({ id }) => id === entry.id);
  if (fact?.revision === entry.commit && bundled && catalogPin(bundled) === catalogPin(entry)) return fact;
}
