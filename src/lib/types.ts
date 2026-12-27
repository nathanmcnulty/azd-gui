export type Platform = "windows" | "macos" | "linux";
export type ToolState = "ready" | "missing" | "outdated" | "checking" | "unknown";
export type ConnectionState = "connected" | "disconnected" | "expired" | "checking" | "unknown";
export type OperationState = "queued" | "running" | "succeeded" | "failed" | "cancelled";

export interface Catalog {
  schemaVersion: "1.0";
  id: string;
  title: string;
  entries: CatalogEntry[];
}

export interface ExternalCatalogPreview {
  catalog: Catalog;
  reviewToken: string;
}

export interface CatalogSourceSummary {
  id: string;
  label: string;
  url: string;
  requiresReview?: boolean;
}

export interface CatalogEntry {
  id: string;
  title: string;
  summary: string;
  description: string;
  repository: string;
  commit: string;
  subdirectory?: string | null;
  tags: string[];
  platforms: Platform[];
  manifest?: TemplateManifest;
  manifestSha256?: string;
  localOnly?: boolean;
  source?: "bundled" | "external" | "local";
  trusted?: boolean;
}

export interface ReportArtifactDeclaration {
  id: string; label: string; path: string;
  format: "json" | "text" | "markdown";
  stage: "plan" | "up" | "provision" | "deploy" | "verify";
  required: boolean; sensitive: boolean;
}

export interface TemplateManifest {
  schemaVersion: "1.0" | "1.1" | "1.2";
  applicationOwnership?: { kind: "verifier"; provider: "entra-application-registration"; objectIdField: string; applicationIdField?: string; enabledBy?: "reviewExistingApplication" };
  postDeployment?: { schemaVersion: "1.0"; artifacts: ReportArtifactDeclaration[] };
  minimumAzdVersion?: string;
  requiresInteractiveTerminal?: boolean;
  prerequisites: Prerequisite[];
  connections: ConnectionRequirement[];
  configuration: {
    groups: ConfigurationGroup[];
  };
  recommendationProfiles?: RecommendationProfile[];
  permissionChecks?: PermissionCheck[];
}

export interface RecommendationProfile {
  id: string;
  title: string;
  description: string;
  values: Record<string, string | boolean | string[]>;
}

export interface Prerequisite {
  condition?: RequirementCondition;
  id: string;
  name: string;
  kind: "tool" | "powershellModule";
  minimumVersion?: string;
  required: boolean;
  installProvider?: "azdTool" | "psResource" | "manual";
  installId?: string;
  documentationUrl?: string;
}

export interface RequirementCondition {
  field: string;
  equals: boolean | string;
}

export interface ToolStatus extends Prerequisite {
  state: ToolState;
  installedVersion?: string;
  executablePath?: string;
  latestVersion?: string;
  updateAvailable?: boolean;
  detail?: string;
  installCommand?: string;
  canInstall?: boolean;
}

export interface ToolInstallPlan {
  id: string;
  toolName: string;
  provider: string;
  action: string;
  source: string;
  scope: string;
  destination: string;
  exactVersion: string;
  command: string;
  documentationUrl: string;
}

export interface ToolInstallApprovalGrant {
  token: string;
}

export interface ConnectionRequirement {
  condition?: RequirementCondition;
  id: "azd" | "azureCli" | "azPowerShell" | "graphPowerShell";
  name: string;
  required: boolean;
  scopes?: string[];
  scopeGroups?: ScopeGroup[];
  reason: string;
}

export interface ScopeGroup {
  id: string;
  scopes: string[];
  condition?: RequirementCondition;
}

export interface ConnectionStatus extends ConnectionRequirement {
  state: ConnectionState;
  grantedScopes?: string[];
  account?: string;
  azureCloud?: string;
  tenantId?: string;
  subscriptionId?: string;
  subscriptionName?: string;
  expiresOn?: string;
  detail?: string;
  wrongActiveAccount?: boolean;
}

export interface ConnectionTarget {
  tenantId: string;
  subscriptionId: string;
}

export type ProfileProvider = "azureCli" | "azPowerShell";

export interface VisibleProfiles {
  providerId: ProfileProvider;
  state: "available" | "unknown";
  profiles: {
    account: string;
    tenantId: string;
    subscriptionId: string;
    subscriptionName?: string | null;
  }[];
  hasMore: boolean;
}

export interface AzureTenant {
  tenantId: string;
  displayName?: string;
  defaultDomain?: string;
}

export interface AzureSubscription {
  id: string;
  name: string;
  tenantId: string;
  tenantDisplayName?: string;
  tenantDefaultDomain?: string;
  isDefault: boolean;
}

export interface AzureLocation {
  name: string;
  displayName: string;
  regionalDisplayName?: string;
}

export interface AzureResourceGroup {
  name: string;
  location: string;
}

export interface AzureDiscovery {
  provider: "azureCli";
  subscriptions: AzureSubscription[];
  tenants: AzureTenant[];
  locations: AzureLocation[];
  resourceGroups: AzureResourceGroup[];
  selectedSubscriptionId?: string;
  warnings: string[];
}

export interface ConfigurationGroup {
  id: string;
  title: string;
  description?: string;
  condition?: FieldCondition;
  fields: ConfigurationField[];
}

export interface FieldCondition {
  field: string;
  equals?: string | boolean;
  notEquals?: string | boolean;
  includes?: string;
}

export type FieldType =
  | "text"
  | "secret"
  | "boolean"
  | "acknowledgement"
  | "select"
  | "multiselect"
  | "tenant"
  | "subscription"
  | "location"
  | "resourceGroup"
  | "entraObject";

export interface FieldOption {
  label: string;
  value: string;
  description?: string;
}

export interface OptionsProviderDeclaration {
  id: "synthetic-role-definitions";
  parameters: { classification: "privileged" | "lessPrivileged" | "all" };
}

export interface OptionsProviderView {
  state: "ready" | "empty" | "partial" | "unavailable" | "error";
  tenantId: string | null;
  options: { value: string; label: string }[];
}

export interface ConfigurationField {
  optionsProvider?: OptionsProviderDeclaration;
  lookup?: "securityGroup";
  validationMessage?: string;
  acknowledgementProvider?: AcknowledgementProvider;
  id: string;
  environmentVariable: string;
  label: string;
  type: FieldType;
  required?: boolean;
  sensitive?: boolean;
  help?: string;
  placeholder?: string;
  default?: string | boolean | string[];
  options?: FieldOption[];
  pattern?: string;
  condition?: FieldCondition;
}

export interface SecurityGroupSearch {
  tenantId: string;
  subscriptionId: string;
  groups: { id: string; displayName: string }[];
  hasMore: boolean;
}

export interface PermissionCheck {
  condition?: RequirementCondition;
  id:
    | "azure-subscription-access"
    | "graph-directory-read"
    | "graph-delegated-scopes"
    | "entra-directory-access";
  name: string;
  provider: "azure" | "graph";
  required: boolean;
  description: string;
}

export interface PermissionCheckRequest {
  checks: PermissionCheck[];
  tenantId: string;
  subscriptionId: string;
  requiredGraphScopes: string[];
}

export interface PermissionCheckResult extends PermissionCheck {
  state: "passed" | "warning" | "failed";
  detail: string;
  blocking: boolean;
}

export type WizardPageKind =
  | "source"
  | "overview"
  | "prerequisites"
  | "connections"
  | "environment"
  | "configuration"
  | "preflight"
  | "review"
  | "deploy";

export interface WizardPage {
  id: string;
  kind: WizardPageKind;
  title: string;
  description: string;
  group?: ConfigurationGroup;
  complete: boolean;
  blockingIssues: string[];
}

export interface WizardPlan {
  requirements?: RequirementSnapshot;
  templateId: string;
  pages: WizardPage[];
  revision: number;
}

export interface WizardValues {
  sourceMode?: "catalog" | "externalCatalog" | "github" | "localTemplate" | "existingProject";
  projectPath?: string;
  environmentName?: string;
  subscriptionId?: string;
  location?: string;
  tenantId?: string;
  [key: string]: string | boolean | string[] | undefined;
}

export interface OperationEvent {
  operationId: string;
  kind: string;
  state: OperationState;
  timestamp: string;
  stream?: "stdout" | "stderr" | "system";
  level: "trace" | "info" | "warning" | "error" | "success";
  message: string;
  progress?: number;
  outcome?: OperationOutcome;
  environmentBinding?: "current" | "other" | "unbound";
  exitCode?: number;
}

export interface OperationOutcome {
  resourceState: "unchanged" | "changed" | "possiblyModified" | "unknown";
  summary: string;
  guidance: string;
  retryable: boolean;
}

export interface ProjectSummary {
  id: string;
  name: string;
  path: string;
  environment?: string;
  templateId?: string;
  revision?: string;
  lastOperation?: string;
  state: "ready" | "attention" | "deploying" | "prepared";
}

export interface ProjectTemplateSnapshot {
  entry: CatalogEntry;
  digest: string;
}

export type ValidationReportState = "available" | "notFound" | "invalid" | "futureVersion" | "unsafePath" | "tooLarge";
export type EvidenceBindingState = "current" | "stale" | "mismatch" | "legacyUnbound" | "insufficientContext";
export type EvidenceActionCode = "reviewWarnings" | "retryOperation" | "verifyResources" | "verifyPermissions" | "proveDelivery" | "completeCleanup";
export type EvidenceActionOwner = "operator" | "subscriptionOwner" | "identityAdmin" | "messagingAdmin" | "applicationOwner" | "templateMaintainer";
export type EvidenceActionPriority = "required" | "recommended";

export interface EvidenceNextAction {
  code: EvidenceActionCode;
  owner: EvidenceActionOwner;
  priority: EvidenceActionPriority;
}

export interface DeploymentReceiptRead {
  state: ValidationReportState;
  receipt?: {
    generatedAt: string;
    mode: "plan" | "enforce";
    summary: { applied: number; unchanged: number; skipped: number; warnings: number; failed: number };
    artifactCount: number;
    outstandingActionCount: number;
    bindingState: EvidenceBindingState;
    nextActions: EvidenceNextAction[];
  };
}
export interface OptionalFeatureAdvisory {
  delta: {
    addedScopes: { provider: string; scope: string }[];
    removedScopes: { provider: string; scope: string }[];
    addedChecks: PermissionCheck[];
    addedRoles: { authority: string; name: string; principal: string; scope: string; sourcePath: string }[];
  };
  receipt:
    | { state: "current"; generatedAt: string; mode: "plan" | "enforce" }
    | { state: Exclude<EvidenceBindingState, "current"> | "contextChanged" | "notFound" | "unavailable" };
}

export type ValidationMode = "plan" | "verify" | "delivery";
export type ValidationOutcome = "planned" | "passed" | "passedWithWarnings" | "failed";
export type ValidationPhase = "context" | "infrastructure" | "identity" | "configuration" | "security" | "runtime" | "delivery";
export type ValidationStatus = "pass" | "fail" | "warning" | "info" | "skipped" | "planned";
export type ValidationSideEffect = "none" | "readOnly" | "negativeProbe" | "syntheticDelivery";
export type ValidationEnvironmentBinding = "environmentMatch" | "environmentMismatch" | "environmentUnbound";

export interface ValidationSummary {
  pass: number;
  fail: number;
  warning: number;
  info: number;
  skipped: number;
  planned: number;
}

/** The native reader uses decimal text above Number.MAX_SAFE_INTEGER. */
export type ValidationDurationMs = number | string;

export interface ValidationCheck {
  id?: string;
  phase: ValidationPhase;
  status: ValidationStatus;
  sideEffect: ValidationSideEffect;
  durationMs: ValidationDurationMs;
}

export interface ValidationReport {
  startedAt: string;
  completedAt: string;
  durationMs: ValidationDurationMs;
  mode: ValidationMode;
  outcome: ValidationOutcome;
  summary: ValidationSummary;
  environmentBinding: ValidationEnvironmentBinding;
  bindingState: EvidenceBindingState;
  nextActions: EvidenceNextAction[];
  checks: ValidationCheck[];
}

export interface ValidationReportRead {
  state: ValidationReportState;
  report?: ValidationReport;
}

export interface ProjectEnvironment {
  name: string;
  dotEnvPath: string;
  hasLocal: boolean;
  hasRemote: boolean;
  isDefault: boolean;
}

export interface ProjectEnvironmentValue {
  name: string;
  value?: string;
  isSet: boolean;
  sensitive: boolean;
  declared: boolean;
  required: boolean;
}

export interface ProjectEnvironmentValueInput {
  name: string;
  value: string;
}

export interface AzdProjectState {
  name?: string;
  services?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface AppSettings {
  theme: "system" | "dark" | "light";
  navigationExpanded: boolean;
}

export interface BootstrapData {
  catalog: Catalog;
  catalogSources: CatalogSourceSummary[];
  tools: ToolStatus[];
  connections: ConnectionStatus[];
  projects: ProjectSummary[];
  settings: AppSettings;
  platform: Platform;
  appVersion: string;
  isNative: boolean;
}

export interface AcknowledgementProvider {
  id: "entra-pim-role-definitions";
  classification: "privileged" | "lessPrivileged" | "all";
  selectedIdsField?: string;
}

export interface AcknowledgementProviderView {
  tenantId: string;
  digest: string;
  revision: string;
  ids: string[];
}

export type AcknowledgementProviderViews = Record<string, AcknowledgementProviderView>;

export interface AcknowledgementProof {
  provider?: {
    id: AcknowledgementProvider["id"];
    classification: AcknowledgementProvider["classification"];
    digest: string;
    revision: string;
    selectedIds: string[];
  };
  fieldId: string;
  tenantId: string;
  controllingValues: Record<string, string | boolean | string[]>;
}

export interface PrepareDeploymentRequest {
  acknowledgementProofs?: AcknowledgementProof[];
  templateId: string;
  sourceMode: string;
  executionApprovalToken: string;
  sourcePath?: string;
  sourceRevision?: string;
  sourceBinding?: LocalSourceBinding;
  reviewedContractDigest: string;
  destination: string;
  environment: string;
  tenant?: string;
  subscription?: string;
  location: string;
  resourceGroup?: string;
  environmentValues: Record<string, string | boolean | string[] | undefined>;
}

export interface ExecutionApprovalRequest {
  requirements?: RequirementSnapshot;
  acknowledgementProofs?: AcknowledgementProof[];
  acknowledgementValues?: Record<string, string | boolean | string[] | undefined>;
  action: "prepare" | "preview" | "up" | "provision" | "deploy" | "down";
  projectPath: string;
  environment: string;
  templateId: string;
  revision?: string;
  snapshotDigest?: string;
  sourceBinding?: LocalSourceBinding;
  target?: ExecutionTarget;
}

export interface ExecutionTarget {
  tenantId?: string;
  subscriptionId?: string;
  location?: string;
  resourceGroup?: string;
}

export interface RequirementSelection {
  reviewedContractDigest?: string;
  projectPath?: string;
  environment: string;
  environmentValues?: Record<string, string>;
  target?: ExecutionTarget;
}

/** Requested requirements; this does not prove authentication, consent or access. */
export interface RequirementSnapshot {
  digest: string;
  requirements: {
    schemaVersion: "1.0";
    contractDigest: string;
    environment: string;
    target: ExecutionTarget;
    controllerValues: Record<string, string>;
    minimumAzdVersion?: string | null;
    prerequisites: Prerequisite[];
    connections: ConnectionRequirement[];
    permissionChecks: PermissionCheck[];
  };
}

export interface ExecutionApprovalGrant {
  token: string;
  projectPath: string;
}

export interface TemplateInspection {
  entry: CatalogEntry;
  sourcePath?: string;
  sourceBinding?: LocalSourceBinding;
  azureYamlFound: boolean;
  manifestSource: "catalog" | "embedded" | "inferred";
  interactiveHooks: boolean;
  warnings: string[];
}

export interface LocalSourceBinding {
  sourcePath: string;
  contentDigest: string;
}

export type PilotTerminalAction = "up" | "down";

export interface ExternalTerminalLaunch {
  action?: PilotTerminalAction;
  projectPath: string;
  environment?: string;
  workingDirectory: string;
  command: string;
  opened: boolean;
  detail?: string;
  historical: boolean;
}
