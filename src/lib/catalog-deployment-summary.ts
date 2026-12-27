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
    revision: "88dd0144e76477ce8cb5136f505b2c4f476603a8",
    workspace: "existing",
    permissions: "Plan uses delegated Graph reads for roles, PIM policies, authentication contexts, and Conditional Access. Opt-in enforcement requires delegated writes to PIM rules, authentication contexts, and Conditional Access. Review Graph consent in the CLI and authorize the Teams Workflow destination separately.",
    resources: "Plan starts with notifications off. Sentinel notifications add a scheduled query alert, action group, and Logic App in the PIM resource group.",
    costs: "When notifications are enabled, alert evaluations and Logic App actions. Workspace ingestion and retention are managed with the shared workspace."
  },
  "risk-based-ca-cli": {
    revision: "cb514b902879b34be5f329b5082d78b316df9a34",
    workspace: "existing",
    permissions: "Report-only still writes Conditional Access policies. The CLI requires delegated Graph access to Conditional Access, directory roles, and the exclusion group. It may require Graph consent and separate Teams connector authorization. The notification identity receives Azure Blob Data Contributor for its own storage.",
    resources: "Adds its own scheduled query alert, action group, Logic App, managed identity, and checkpoint and dead-letter storage. Teams connector delivery adds a separate connection and workflow.",
    costs: "Alert evaluations, Logic App actions, and storage capacity and operations. Workspace ingestion and retention are managed with the shared workspace."
  },
  "maester-automation": {
    revision: "b0e2c791e567dde86cff5effb903b040fc663b06",
    workspace: "none",
    permissions: "Setup grants Graph application roles to the Automation managed identity. Selected features can add Exchange and Teams roles, Azure Reader, Mail.Send, or delegated consent for the App Service dashboard.",
    resources: "Creates an Automation Account, runbook, schedule, and report storage. An App Service dashboard is optional.",
    costs: "Automation job runtime, report storage, and the selected App Service tier if the dashboard is enabled."
  },
  myworkid: {
    revision: "0a6f0aedbfd2bc3fee47b10f37fda47ed744286c",
    workspace: "own",
    resources: "Creates its own resource group, Log Analytics workspace, Application Insights, Key Vault, and App Service resources.",
    costs: "App Service tier and runtime, telemetry ingestion and retention, and Key Vault operations."
  },
  "entra-health-monitoring": {
    revision: "6bc4790be80fb902072d164b9d91268922cd5195",
    workspace: "none",
    resources: "Creates Logic Apps and a Teams connection in its deployment scope.",
    costs: "Logic App executions and connector actions."
  },
  "auth-notifications": {
    revision: "4adb274597481ca1e1035d7dbca755306964707f",
    workspace: "insights",
    permissions: "Review Graph application roles for the notification identity and the configured Exchange or Teams delivery permissions in the terminal.",
    resources: "A Flex Consumption Function, storage, Insights, and optional Teams bot in the solution group.",
    costs: "Function executions, storage capacity and requests, and telemetry ingestion and retention."
  },
  "device-notifications": {
    revision: "443bcd2b7879ded227e44937cc1e3c881063724f",
    workspace: "insights",
    permissions: "Review Graph and Intune permissions for the selected monitoring scope, and authorize the configured delivery routes separately.",
    resources: "A Flex Consumption Function, storage, Insights, and optional Teams bot in the solution group.",
    costs: "Function executions, queue and state storage, and telemetry ingestion and retention."
  },
  "emergency-access": {
    revision: "664c00fb3fa7f47f1480f4e49513863497c6b832",
    permissions: "Review Entra access for the existing emergency group and the permissions for the selected Azure Monitor or Sentinel delivery mode.",
    resources: "The chosen mode determines the Automation, Functions, Azure Monitor, and Sentinel resources. Existing alert workspaces are configured in the CLI.",
    costs: "Automation and Functions use, alert evaluations, and workspace ingestion and retention where enabled."
  },
  sysmon: {
    revision: "93a23d11c88276951b781e5a8e2174cb7882bfa9",
    permissions: "Review Azure resource permissions and any additional Intune publishing or Azure VM Run Command authority before selecting endpoints.",
    resources: "Can create a data collection rule and endpoint associations for an existing workspace selected in the terminal.",
    costs: "Sysmon event ingestion and retention when Azure Monitor routing is enabled."
  },
  "maester-azuredevops": {
    revision: "f15bf7a672fef33b2a31000bce916cefa1a558e4",
    permissions: "Review Azure DevOps project and service connection access, and the assessment identity's selected Graph roles.",
    resources: "An Azure DevOps pipeline and service connection with Azure report storage and an optional viewer.",
    costs: "Pipeline usage, report storage and requests, and any selected viewer hosting."
  },
  "maester-containerappjob": {
    revision: "5238ec331594d30de23b991dc9a200acad3452ef",
    permissions: "Review the job identity's Graph roles and any selected registry and Azure access.",
    resources: "A Container Apps job and environment, report storage, and an optional registry and viewer.",
    costs: "Job execution, storage and network usage, and any selected registry or viewer."
  },
  "maester-functionapp": {
    revision: "0455a6e2aec66dd054c2a4b69f00d6e06c13af98",
    permissions: "Review Graph application roles for the Function identity and additional grants for selected assessments.",
    resources: "A timer-triggered Function App, report and runtime storage, and an optional viewer.",
    costs: "The selected Function hosting plan, storage capacity and requests, and any selected viewer."
  },
  "deployment-check": {
    revision: "abc6e896620990e68360a63dd14efda66a3f75cd",
    workspace: "none",
    resources: "Creates a resource group for deployment validation.",
    costs: "The reviewed template declares no metered workload resources."
  },
  "pim-pilot": {
    revision: "88dd0144e76477ce8cb5136f505b2c4f476603a8",
    workspace: "none",
    permissions: "The selected-role plan uses read-only Graph scopes. Enforcement has its own existing review and delegated Graph permission requirements.",
    resources: "Native selected-role PIM operates on Entra role rules and Conditional Access. Notification resources belong to the separate CLI-assisted entry.",
    costs: "No Azure notification meters in this workflow. Entra licensing still applies."
  },
  "pim-application-adoption": {
    revision: "88dd0144e76477ce8cb5136f505b2c4f476603a8",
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
