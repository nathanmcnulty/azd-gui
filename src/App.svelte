<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { isTauri } from "@tauri-apps/api/core";
  import AppSidebar from "./components/AppSidebar.svelte";
  import { checkComponentUpdates, type ComponentUpdate } from "./lib/component-updates";
  import PimPlan from "./components/PimPlan.svelte";
  import CatalogSourceDialog from "./components/CatalogSourceDialog.svelte";
  import CommandPalette from "./components/CommandPalette.svelte";
  import ConfigurationFieldControl from "./components/ConfigurationFieldControl.svelte";
  import Icon from "./components/Icon.svelte";
  import InstallReviewDialog from "./components/InstallReviewDialog.svelte";
  import OutputPanel from "./components/OutputPanel.svelte";
  import ProjectApplicationOwnership from "./components/ProjectApplicationOwnership.svelte";
  import ProjectVerification from "./components/ProjectVerification.svelte";
  import TerminalHandoff from "./components/TerminalHandoff.svelte";
  import ProjectValidationReport from "./components/ProjectValidationReport.svelte";
  import ProjectDeploymentReceipt from "./components/ProjectDeploymentReceipt.svelte";
  import OptionalFeatureAdvisory from "./components/OptionalFeatureAdvisory.svelte";
  import ProjectReportArtifacts from "./components/ProjectReportArtifacts.svelte";
  import ProjectComponentProvenance from "./components/ProjectComponentProvenance.svelte";
  import ProjectSolutionUpdate, { type ReleaseTemplate } from "./components/ProjectSolutionUpdate.svelte";
  import CatalogDeploymentSummary from "./components/CatalogDeploymentSummary.svelte";
  import SharedWorkspacePicker from "./components/SharedWorkspacePicker.svelte";
  import { cliPilotKind, isCliPilot } from "./lib/cli-pilot";
  import CliPilotHandoff from "./components/CliPilotHandoff.svelte";
  import { catalogPin, cliPilotWorkspaceError, notificationWorkspaceError, syncSharedWorkspace, usesNotificationWorkspace, workspaceInputErrors, type SharedWorkspace, type WorkspaceFields } from "./lib/catalog-queue";
  import CatalogComponentPins from "./components/CatalogComponentPins.svelte";
  import StatusPill from "./components/StatusPill.svelte";
  import VisibleProfiles from "./components/VisibleProfiles.svelte";
  import WizardConfigurationReview from "./components/WizardConfigurationReview.svelte";
  import {
    bootstrap,
    cancelOperation,
    checkRequirementPrerequisites,
    checkRequirementPermissions,
    reviewWizardRequirements,
    requestGraphSession,
    disposeGraphSession,
    clearLocalAppData,
    chooseFolder,
    getExternalTerminalHandoff,
    getOperationHistory,
    createProjectEnvironment,
    discoverAzureScope,
    inspectGitHubTemplate,
    inspectLocalTemplate,
    installTool,
    listProjects,
    onOperationEvent,
    openExternalTerminal,
    openExternalUrl,
    previewToolInstall,
    requestToolInstallApproval,
    refreshTools,
    login,
    previewExternalCatalog,
    removeCatalogSource,
    saveCatalogSource,
    loadWizardDraft,
    saveWizardDraft,
    getProjectState,
    getProjectComponentProvenance,
    getProjectTemplate,
    refreshProjectTemplate,
    getProjectEnvironmentValues,
    listProjectEnvironments,
    saveAppSettings,
    selectProjectEnvironment,
    setProjectEnvironmentValues
  } from "./lib/bridge";
  import { mockBootstrap } from "./lib/mock-data";
  import { classifyAzureQuotaEvidence, type ConfirmedQuotaErrorCode } from "./lib/regional-recovery";
  import { effectiveRequirements, effectiveConnectionRequirements, requirementEnvironmentValues } from "./lib/requirements";
  import { toolReadiness } from "./lib/readiness";
  import WizardReadiness from "./components/WizardReadiness.svelte";
  import {
    connectionBlockingGuidance,
    hasKnownTargetMismatch,
    toolBlockingGuidance
  } from "./lib/admin-guidance";
  import type {
    AzureDiscovery,
    AzdProjectState,
    BootstrapData,
    Catalog,
    CatalogEntry,
    CatalogSourceSummary,
    ConfigurationField,
    ConnectionStatus,
    ConnectionTarget,
    ExternalCatalogPreview,
    ExternalTerminalLaunch,
    PilotTerminalAction,
    OperationEvent,
    PermissionCheckResult,
    ProjectEnvironment,
    ProjectEnvironmentValue,
    ProjectSummary,
    ProjectTemplateSnapshot,
    RecommendationProfile,
    TemplateInspection,
    ToolInstallPlan,
    ToolStatus,
    WizardPlan,
    WizardValues,
    AcknowledgementProof
  } from "./lib/types";
  import {
    connectionMeetsRequirements,
    connectionMeetsTarget,
    connectionTargetAssessment,
    missingRequestedScopes
  } from "./lib/connections";
  import {
    previewConnectedProvider,
    refreshConnectionList,
    unverifiedConnections,
    verifyConnectionContext
  } from "./lib/controllers/connection-controller";
  import {
    materializeDeployment as materializeDeploymentProject,
    startApprovedDeploymentOperation
  } from "./lib/controllers/deployment-controller";
  import {
    isReviewedDeploymentCheck,
    loadProjectWorkspace,
    startProjectOperation,
    type ProjectAction
  } from "./lib/controllers/project-operation-controller";
  import { projectServices } from "./lib/project-state";
  import {
    calculateWizardPlan,
    conditionMatches,
    environmentValuesForPlan,
    sensitiveFieldIds,
    validateField,
    valuesRemovedByPlan,
    visibleFields
  } from "./lib/wizard";

  import type { AcknowledgementProviderViews } from "./lib/types";
  import { providerKey, readAcknowledgementProviderViews } from "./lib/acknowledgement-providers";
  import { acknowledgementControllerFields, acknowledgementFields, acknowledgementIssues, acknowledgementMatches, assertAcknowledgements, canAcknowledge, changeAcknowledgementValues, withAcknowledgementControllerValues, withoutAcknowledgements } from "./lib/acknowledgements";

  type NavId = "home" | "catalog" | "projects" | "connections" | "tools" | "settings" | "pimPlan";
  type IconName = "home" | "catalog" | "projects" | "connections" | "tools" | "settings";
  type ProjectDeploymentResult = {
    event: OperationEvent;
    projectPath: string;
    environment?: string;
    refreshState: "loading" | "ready" | "failed";
    state?: AzdProjectState;
    refreshError?: string;
  };
  type RegionalFailureReport = {
    templateId: string;
    environment: string;
    location: string;
    subscriptionId: string;
    classification: "quota-reported" | "quota-unconfirmed";
    azureCode?: ConfirmedQuotaErrorCode;
    regionalMessageReported?: boolean;
    recordedAt: string;
  };

  const navigation: { id: NavId; label: string; icon: IconName }[] = [
    { id: "home", label: "Home", icon: "home" },
    { id: "catalog", label: "Catalog", icon: "catalog" },
    { id: "projects", label: "Projects", icon: "projects" },
    { id: "connections", label: "Connections", icon: "connections" },
    { id: "tools", label: "Tools", icon: "tools" },
    { id: "settings", label: "Settings", icon: "settings" }
  ];

  const defaultOutputHeight = 210;
  const minimumOutputHeight = 120;
  const minimumWorkspaceHeight = 120;
  const nativeRuntime = isTauri();

  let data = $state.raw<BootstrapData>(structuredClone(mockBootstrap));
  let startupUpdates = $state.raw<Record<string, ComponentUpdate[]>>({});
  let loading = $state(true);
  let bootstrapFailure = $state("");
  let activeNav = $state<NavId>("home");
  let catalogQueue = $state.raw<{ pin: string; title: string; commit: string }[]>([]);
  let sharedWorkspace = $state<SharedWorkspace>({ id: "", location: "" });
  let queuedPin = $state.raw<string | null>(null);
  let wizardWorkspace: SharedWorkspace | undefined;
  let appliedWorkspaceFields: WorkspaceFields[] = [];
  let editedWorkspaceFields = new Set<string>();
  let pinnedRelease = $state.raw<ReleaseTemplate | null>(null);
  let navigationExpanded = $state(true);
  let outputOpen = $state(false);
  let outputHeight = $state.raw(defaultOutputHeight);
  let outputMaximized = $state(false);
  let stopOutputResize: (() => void) | null = null;
  let commandPaletteOpen = $state(false);
  let commandQuery = $state("");
  let catalogQuery = $state("");
  let selectedEntry = $state.raw<CatalogEntry | null>(null);
  let reviewedCatalogFallback = $state.raw<{ entry: CatalogEntry; values: WizardValues } | null>(null);
  let evaluatedRequiredTools = $state.raw<ToolStatus[] | null>(null);
  let prerequisiteEvaluationKey = $state("");
  let prerequisiteEvaluationRequest = $state(0);
  let graphExpectedAccount = $state("");
  let graphSessionDisposal = Promise.resolve();
  let graphSessionOpening = $state(false);
  let graphSessionEpoch = 0;
  function invalidateGraphSession() {
    const graphInUse = graphSessionOpening || requiredConnections.some((connection) => connection.id === "graphPowerShell");
    graphSessionEpoch += 1;
    graphSessionOpening = false;
    if (graphInUse) {
      connectionCheckRequest += 1;
      verifiedConnectionTargetKey = "";
    }
    data = { ...data, connections: data.connections.map((connection) => connection.id === "graphPowerShell" ? { ...connection, grantedScopes: [] } : connection) };
    graphSessionDisposal = graphSessionDisposal.then(disposeGraphSession).catch(() => {}).finally(reviewSessionChanged);
  }
  let requirementReview = $state.raw<Awaited<ReturnType<typeof reviewWizardRequirements>> | null>(null);
  let selectedInspection = $state.raw<TemplateInspection | null>(null);
  let selectedInspectionPath = $state("");
  let wizardPlan = $state.raw<WizardPlan | null>(null);
  let wizardValues = $state.raw<WizardValues>({});
  let wizardAcknowledgements = $state.raw<AcknowledgementProof[]>([]);
  let providerViews = $state.raw<AcknowledgementProviderViews>({});
  let providerContext = $state("");
  let providerRequest = 0;
  let readingProvider = false;
  let providerPoll: ReturnType<typeof setInterval> | undefined;
  let projectAcknowledgements = $state.raw<AcknowledgementProof[]>([]);
  let activeStep = $state(0);
  let removedValueWarning = $state.raw<string[]>([]);
  let preflightRan = $state(false);
  let preflightStarting = $state(false);
  let permissionChecksRunning = $state(false);
  let permissionCheckResults = $state.raw<PermissionCheckResult[]>([]);
  let preflightOperationId: string | null = null;
  let preflightContext: { session: number; generation: number } | null = null;
  let activeOperationId = $state.raw<string | null>(null);
  let activeOperationKind = $state.raw<string | null>(null);
  let operationEvents = $state.raw<OperationEvent[]>([]);
  let operationState = $state<"idle" | "running" | "succeeded" | "failed" | "cancelled">("idle");
  let wizardDeployment = $state.raw<{
    session: number;
    projectPath: string;
    environment: string;
    operationId: string | null;
    state: "running" | "succeeded" | "failed" | "cancelled";
    event: OperationEvent | null;
    error?: string;
  } | null>(null);
  let theme = $state<"system" | "dark" | "light">("system");
  let projectPrepared = $state(false);
  let preparedEnvironmentName: string | null = null;
  let preparedEnvironmentVariables = new Map<string, Set<string>>();
  let terminalLaunch = $state.raw<ExternalTerminalLaunch | null>(null);
  let terminalFailureEvidence = $state("");
  let regionalFailureReport = $state.raw<RegionalFailureReport | null>(null);
  let terminalRequest = 0;
  let terminalOpening = $state(false);
  let interactivePreparing = $state(false);
  let installPlan = $state.raw<ToolInstallPlan | null>(null);
  let installingToolId = $state.raw<string | null>(null);
  let selectedProject = $state.raw<ProjectSummary | null>(null);
  let selectedProjectTemplate = $state.raw<ProjectTemplateSnapshot | null>(null);
  let nativePimTemplateAbsent = $state(false);
  let verificationRefresh = $state(0);
  let applicationOwnershipRefresh = $state(0);
  // The generic connection list may be byte-identical after a refresh.
  // Invalidate only the saved-review panel, which queries its own native context.
  let reviewSessionRevision = $state(0);
  function reviewSessionChanged() { reviewSessionRevision += 1; }
  let projectTab = $state<"overview" | "environments" | "operations" | "resources">("overview");
  let projectState = $state.raw<AzdProjectState | null>(null);
  let projectEnvironments = $state.raw<ProjectEnvironment[]>([]);
  let projectOperationHistory = $state.raw<OperationEvent[]>([]);
  let projectPreview = $state.raw<{ projectPath: string; environment?: string; event: OperationEvent } | null>(null);
  let projectDeploymentResult = $state.raw<ProjectDeploymentResult | null>(null);
  let projectExecutionAccepted = $state(false);
  let projectLoading = $state(false);
  let projectWaitingForEnvironment = $state(false);
  let projectWorkspaceRequest = 0;
  let environmentReadRequest = 0;
  const projectEnvironmentWrites = new Map<string, Promise<unknown>>();
  let environmentEditorOpen = $state(false);
  let environmentBusy = $state(false);
  let environmentError = $state("");
  const environmentNamePattern = String.raw`(?!\.{1,2}$)[A-Za-z0-9_.\(\)\-]{1,64}`;
  let environmentName = $state("");
  let environmentSubscription = $state("");
  let environmentLocation = $state("");
  let projectEnvironmentValues = $state.raw<ProjectEnvironmentValue[]>([]);
  let environmentConfigurationValues = $state.raw<Record<string, string>>({});
  let environmentConfigurationDirty = $state.raw<string[]>([]);
  let environmentConfigurationState = $state<"idle" | "loading" | "ready" | "error">("idle");
  let environmentConfigurationBusy = $state(false);
  let environmentConfigurationError = $state("");
  let rawVariableName = $state("");
  let rawVariableValue = $state("");
  let projectEditsNotice = $state(false);
  let catalogSourceOpen = $state(false);
  let catalogSourceUrl = $state("");
  let catalogPreview = $state.raw<ExternalCatalogPreview | null>(null);
  let catalogSourceError = $state("");
  let pendingCatalogRemovalId = $state.raw<string | null>(null);
  let pendingLocalDataClear = $state(false);
  let localDataClearing = $state(false);
  let localDataClearError = $state("");
  let draftTimer: ReturnType<typeof setTimeout> | null = null;
  let wizardSession = $state(0);
  let azureDiscoveryRequest = 0;
  let connectionCheckRequest = $state(0);
  let checkedConnectionTargetKey = $state("");
  let verifiedConnectionTargetKey = $state("");
  let azureTargetGeneration = 0;
  let wizardEditGeneration = $state(0);
  let draftNotice = $state.raw<{ kind: "restored" | "loadError" | "saveError"; message: string } | null>(null);
  let pendingDraft: { templateId: string; identity: CatalogEntry; values: WizardValues; session: number } | null = null;
  let draftSaveQueue = Promise.resolve();
  let azureDiscovery = $state.raw<AzureDiscovery | null>(null);
  let azureDiscoveryLoading = $state(false);
  let azureDiscoveryError = $state("");
  let manualAzureScope = $state(false);
  let sourceTrustAccepted = $state(false);
  let hookExecutionAccepted = $state(false);
  const operationResolvers = new Map<
    string,
    { resolve: (event: OperationEvent) => void; reject: (error: Error) => void }
  >();
  const completedOperations = new Map<string, OperationEvent>();
  const operationProjectPaths = new Map<string, string>();
  const operationEnvironments = new Map<string, string | undefined>();



  function updateProviderViews(next: AcknowledgementProviderViews) {
    const retain = (manifest: typeof providerManifest, values: WizardValues, proofs: AcknowledgementProof[]) =>
      proofs.filter((proof) => !proof.provider || acknowledgementFields(manifest).some(({field, group}) =>
        field.id === proof.fieldId && acknowledgementMatches(field, group, values, [proof], next)));
    providerViews = next;
    wizardAcknowledgements = retain(selectedEntry?.manifest, wizardValues, wizardAcknowledgements);
    projectAcknowledgements = retain(selectedProjectTemplate?.entry.manifest, projectConfigurationWizardValues, projectAcknowledgements);
    if (selectedEntry && wizardPlan) {
      wizardPlan = calculateWizardPlan(selectedEntry, wizardValues, wizardPlan, wizardAcknowledgements, providerViews);
    }
  }

  function resetProviderContext(key: string) {
    providerContext = key;
    providerRequest += 1;
    readingProvider = false;
    updateProviderViews({});
    clearInterval(providerPoll);
    if (key) {
      providerPoll = setInterval(() => void refreshProviderViews(), 2_000);
      void refreshProviderViews();
    }
  }

  async function refreshProviderViews() {
    if (!providerContext || readingProvider) return;
    const current = ++providerRequest;
    readingProvider = true;
    const next = await readAcknowledgementProviderViews(providerTenant, providerDeclarations);
    if (current !== providerRequest) return;
    readingProvider = false;
    const keys = Object.keys(next);
    if (keys.length !== Object.keys(providerViews).length || keys.some((key) => next[key].revision !== providerViews[key]?.revision)) {
      updateProviderViews(next);
    }
  }

  async function checkStartupUpdates(projects: ProjectSummary[], isMounted: () => boolean) {
    const locks = await Promise.all(projects.slice(0, 20).map(async ({ path }) => {
      try {
        const lock = await getProjectComponentProvenance(path);
        return lock?.state === "available" ? lock.components.map((component) => ({ path, component })) : [];
      } catch {
        return [];
      }
    }));
    if (!isMounted()) return;
    const pins = locks.flat().slice(0, 128);
    if (!pins.length) return;
    const result = await checkComponentUpdates(pins.map(({ component }) => component));
    if (!isMounted() || result.state !== "fresh") return;
    const byProject: Record<string, ComponentUpdate[]> = Object.create(null);
    result.updates.forEach((update, index) => {
      const pin = pins[index];
      if (pin && update.id === pin.component.id && update.state === "updateAvailable") {
        (byProject[pin.path] ??= []).push(update);
      }
    });
    startupUpdates = byProject;
  }

  onMount(() => {
    void checkComponentUpdates();
    let mounted = true;
    document.addEventListener("keydown", handleGlobalKeydown);
    window.addEventListener("resize", constrainOutputHeight);
    let unlisten: () => void = () => {};
    void (async () => {
      try {
        unlisten = await onOperationEvent(handleOperationEvent);
        data = await bootstrap();
        if (nativeRuntime && mounted) void checkStartupUpdates(data.projects, () => mounted);
        theme = data.settings.theme;
        navigationExpanded = data.settings.navigationExpanded;
        applyTheme(theme);
      } catch (error) {
        bootstrapFailure = String(error);
      } finally {
        loading = false;
      }
    })();
    return () => {
      mounted = false;
      clearInterval(providerPoll);
      providerRequest += 1;
      document.removeEventListener("keydown", handleGlobalKeydown);
      window.removeEventListener("resize", constrainOutputHeight);
      stopOutputResize?.();
      flushDraftSave();
      wizardSession += 1;
      unlisten();
    };
  });

  function handleGlobalKeydown(event: KeyboardEvent) {
    if ((nativeRuntime && loading) || bootstrapFailure) return;
    if ((event.ctrlKey || event.metaKey) && (event.key === "p" || event.key === "k")) {
      event.preventDefault();
      commandPaletteOpen = true;
    }
  }

  function navigate(id: NavId) {
    if (id !== "projects" && !canLeaveProjectEdits()) return;
    activeNav = id;
    closeWizard();
    if (id !== "projects") closeProjectWorkspace();
  }

  function toggleNavigation() {
    navigationExpanded = !navigationExpanded;
    void persistAppSettings();
  }

  function maximumOutputHeight() {
    return Math.max(
      minimumOutputHeight,
      window.innerHeight - 35 - 22 - minimumWorkspaceHeight
    );
  }

  function setOutputHeight(height: number) {
    outputHeight = Math.min(maximumOutputHeight(), Math.max(minimumOutputHeight, height));
  }

  function constrainOutputHeight() {
    if (!outputMaximized) setOutputHeight(outputHeight);
  }

  function startOutputResize(event: PointerEvent) {
    if (outputMaximized) return;
    event.preventDefault();
    stopOutputResize?.();
    const startY = event.clientY;
    const startHeight = outputHeight;
    const move = (moveEvent: PointerEvent) => {
      setOutputHeight(startHeight + startY - moveEvent.clientY);
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.documentElement.classList.remove("resizing-output");
      stopOutputResize = null;
    };
    stopOutputResize = stop;
    document.documentElement.classList.add("resizing-output");
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  }

  function resizeOutputWithKeyboard(event: KeyboardEvent) {
    if (outputMaximized) return;
    const nextHeight =
      event.key === "ArrowUp"
        ? outputHeight + 16
        : event.key === "ArrowDown"
          ? outputHeight - 16
          : event.key === "Home"
            ? minimumOutputHeight
            : event.key === "End"
              ? maximumOutputHeight()
              : null;
    if (nextHeight === null) return;
    event.preventDefault();
    setOutputHeight(nextHeight);
  }

  function toggleOutputMaximized() {
    outputMaximized = !outputMaximized;
  }

  function closeOutput() {
    outputOpen = false;
    outputMaximized = false;
  }

  function toggleOutput() {
    if (outputOpen) closeOutput();
    else outputOpen = true;
  }

  function initializeValues(entry: CatalogEntry): WizardValues {
    const values: WizardValues = {
      sourceMode: "catalog",
      projectPath: "",
      sourcePath: "",
      environmentName: "dev",
      subscriptionId: "",
      location: "westus2",
      tenantId: ""
    };
    if (entry.source === "external") values.sourceMode = "externalCatalog";
    for (const group of entry.manifest?.configuration.groups ?? []) {
      for (const field of group.fields) {
        if (field.type !== "acknowledgement" && field.default != null) values[field.id] = field.default;
      }
    }
    return withAcknowledgementControllerValues(entry.manifest, values);
  }

  function configureCatalogEntry(entry: CatalogEntry) {
    if (entry.localOnly) return;
    if (entry.id === "pim-pilot" && entry.source === "bundled") navigate("pimPlan");
    else startWizard(entry);
  }

  function toggleQueuedEntry(entry: CatalogEntry) {
    const pin = catalogPin(entry);
    if (catalogQueue.some((item) => item.pin === pin)) removeQueuedEntry(pin);
    else if (!entry.localOnly) catalogQueue = [...catalogQueue, { pin, title: entry.title, commit: entry.commit }];
  }

  function removeQueuedEntry(pin: string) {
    catalogQueue = catalogQueue.filter((item) => item.pin !== pin);
  }

  function startQueuedEntry() {
    if (!queueHead || queueBusy || workspaceErrors.id || workspaceErrors.location) return;
    const pin = catalogPin(queueHead);
    if (queueHead.id === "pim-pilot" && queueHead.source === "bundled") {
      navigate("pimPlan");
      if (activeNav !== "pimPlan") return;
    } else {
      startWizard(queueHead, sharedWorkspace);
    }
    queuedPin = pin;
  }

  function returnToQueue(done: boolean) {
    if (!queuedPin || queueBusy) return;
    if (done) removeQueuedEntry(queuedPin);
    navigate("catalog");
  }

  async function prepareRelease(template: ReleaseTemplate) {
    if (!selectedProject || queueBusy || !canLeaveProjectEdits()) return;
    const request = projectWorkspaceRequest;
    const session = wizardSession;
    const inspection = await inspectGitHubTemplate(template.repository, template.revision);
    if (request !== projectWorkspaceRequest || session !== wizardSession || queueBusy || !canLeaveProjectEdits()) return;
    if (inspection.entry.commit !== template.revision) throw new Error("The inspected commit changed.");
    startWizard(inspection.entry, undefined, template);
    selectedInspection = inspection;
    selectedInspectionPath = template.repository;
    for (const warning of inspection.warnings) addSystemLog(warning, "warning");
  }

  function startWizard(entry: CatalogEntry, workspace?: SharedWorkspace, release?: ReleaseTemplate) {
    invalidateGraphSession();
    graphExpectedAccount = "";
    flushDraftSave();
    const session = ++wizardSession;
    queuedPin = null;
    pinnedRelease = release ?? null;
    wizardWorkspace = workspace?.id.trim() && workspace.location.trim() ? { ...workspace } : undefined;
    appliedWorkspaceFields = [];
    editedWorkspaceFields = new Set();
    wizardEditGeneration = 0;
    draftNotice = null;
    selectedEntry = entry;
    reviewedCatalogFallback = null;
    selectedInspection = null;
    sourceTrustAccepted = Boolean(entry.trusted);
    hookExecutionAccepted = false;
    clearTerminalHandoff();
    terminalFailureEvidence = "";
    regionalFailureReport = null;
    wizardAcknowledgements = [];
    wizardValues = initializeValues(entry);
    if (release) wizardValues = { ...wizardValues, sourceMode: "github", sourcePath: release.repository };
    wizardPlan = calculateWizardPlan(entry, wizardValues);
    activeStep = 0;
    removedValueWarning = [];
    preflightRan = false;
    permissionChecksRunning = false;
    permissionCheckResults = [];
    operationEvents = [];
    operationState = "idle";
    activeOperationKind = null;
    projectPrepared = false;
    preparedEnvironmentName = null;
    preparedEnvironmentVariables = new Map();
    azureDiscovery = null;
    azureDiscoveryLoading = false;
    azureDiscoveryError = "";
    manualAzureScope = false;
    if (release) return;
    const draftIdentity = structuredClone(entry);
    void draftSaveQueue.then(() => loadWizardDraft(entry.id, draftIdentity)).then((draft) => {
      if (session !== wizardSession || selectedEntry?.id !== entry.id || wizardEditGeneration !== 0 || activeStep !== 0) return;
      if (!draft || Object.keys(draft).length === 0) return;
      const restored = { ...draft };
      if (workspace) {
        if (restored.sourceMode !== wizardValues.sourceMode) delete restored.projectPath;
        delete restored.sourceMode;
        delete restored.sourcePath;
      }
      wizardValues = withAcknowledgementControllerValues(entry.manifest, withoutAcknowledgements(entry.manifest, { ...wizardValues, ...restored }));
      updateSharedWorkspace();
      wizardPlan = calculateWizardPlan(entry, wizardValues, wizardPlan ?? undefined);
      draftNotice = { kind: "restored", message: "Saved choices restored. Review them before preparation and enter any secrets again." };
    }).catch(() => {
      if (session === wizardSession && selectedEntry?.id === entry.id) {
        draftNotice = { kind: "loadError", message: "Saved choices could not be loaded. You can continue with the choices in this window." };
      }
    });
  }

  function updateSharedWorkspace(changedField?: string) {
    if (!selectedEntry || !wizardWorkspace) return;
    const next = syncSharedWorkspace(selectedEntry, wizardValues, wizardWorkspace, appliedWorkspaceFields, editedWorkspaceFields, changedField);
    if (appliedWorkspaceFields.length !== next.applied.length) wizardAcknowledgements = [];
    wizardValues = next.values;
    appliedWorkspaceFields = next.applied;
  }

  function closeWizard() {
    queuedPin = null;
    pinnedRelease = null;
    clearTerminalHandoff();
    terminalFailureEvidence = "";
    regionalFailureReport = null;
    invalidateGraphSession();
    flushDraftSave();
    wizardWorkspace = undefined;
    wizardSession += 1;
    selectedEntry = null;
    reviewedCatalogFallback = null;
    wizardAcknowledgements = [];
    draftNotice = null;
  }

  function setWizardValue(id: string, value: string | boolean | string[]) {
    const currentCatalogMode = selectedEntry?.source === "external" ? "externalCatalog" : "catalog";
    if (
      id === "sourceMode" &&
      selectedEntry &&
      selectedEntry.source !== "local" &&
      wizardValues.sourceMode === currentCatalogMode &&
      value !== currentCatalogMode
    ) {
      reviewedCatalogFallback = {
        entry: structuredClone(selectedEntry),
        values: structuredClone(wizardValues)
      };
    }
    if (id === "sourceMode" && (value === "catalog" || value === "externalCatalog") && selectedEntry?.source === "local") {
      if (!reviewedCatalogFallback) return;
      selectedEntry = reviewedCatalogFallback.entry;
      wizardValues = structuredClone(reviewedCatalogFallback.values);
      reviewedCatalogFallback = null;
      selectedInspection = null;
      wizardAcknowledgements = [];
      sourceTrustAccepted = Boolean(selectedEntry.trusted);
      value = selectedEntry.source === "external" ? "externalCatalog" : "catalog";
    }
    clearTerminalHandoff();
    terminalFailureEvidence = "";
    invalidateGraphSession();
    wizardEditGeneration += 1;
    if (["tenantId", "subscriptionId", "location"].includes(id)) azureTargetGeneration += 1;
    hookExecutionAccepted = false;
    if ((id === "tenantId" || id === "subscriptionId") && wizardValues[id] !== value) {
      connectionCheckRequest += 1;
      verifiedConnectionTargetKey = "";
      data = { ...data, connections: data.connections.map((connection) => ({ ...connection, grantedScopes: [] })) };
      const groupFields = selectedEntry?.manifest?.configuration.groups.flatMap((group) => group.fields)
        .filter((field) => field.lookup === "securityGroup") ?? [];
      wizardValues = { ...wizardValues, ...Object.fromEntries(groupFields.map((field) => [field.id, ""])) };
    }
    if (id === "tenantId" && String(wizardValues.tenantId ?? "").toLowerCase() !== String(value).toLowerCase()) {
      const fields = selectedEntry?.manifest?.configuration.groups.flatMap((group) => group.fields) ?? [];
      wizardValues = { ...wizardValues, ...Object.fromEntries(fields
        .filter((field) => field.optionsProvider)
        .map((field) => [field.id, field.type === "multiselect" ? [] : ""])) };
    }
    if (
      id === "sourceMode" ||
      id === "sourcePath" ||
      id === "projectPath"
    ) {
      projectPrepared = false;
      preparedEnvironmentName = null;
      preparedEnvironmentVariables = new Map();
    }
    if (
      id === "sourceMode" ||
      id === "sourcePath" ||
      (id === "projectPath" && wizardValues.sourceMode === "existingProject")
    ) {
      sourceTrustAccepted = false;
    }
    const edited = wizardValues[id] !== value;
    const changed = changeAcknowledgementValues(selectedEntry?.manifest, wizardValues,
      ["sourceMode", "sourcePath", "projectPath", "environmentName", "subscriptionId"].includes(id) && wizardValues[id] !== value ? [] : wizardAcknowledgements, id, value, providerViews);
    wizardValues = changed.values;
    wizardAcknowledgements = changed.proofs;
    if (wizardWorkspace && edited) {
      editedWorkspaceFields.add(id);
      updateSharedWorkspace(id);
    }
    preflightRan = false;
    permissionCheckResults = [];
    if (!selectedEntry || !wizardPlan) return;
    const nextPlan = calculateWizardPlan(selectedEntry, wizardValues, wizardPlan, wizardAcknowledgements, providerViews);
    const removed = valuesRemovedByPlan(wizardPlan, nextPlan);
    removedValueWarning = removed.filter((field) => wizardValues[field] !== undefined && wizardValues[field] !== "");
    const pageId = activePage?.id;
    wizardPlan = nextPlan;
    const nextIndex = wizardPlan.pages.findIndex((page) => page.id === pageId);
    activeStep = nextIndex >= 0 ? nextIndex : Math.min(activeStep, wizardPlan.pages.length - 1);
    scheduleDraftSave();
  }

  function applyRecommendationProfile(profile: RecommendationProfile) {
    for (const [id, value] of Object.entries(profile.values)) {
      if (!acknowledgementFields(selectedEntry?.manifest).some(({ field }) => field.id === id)) setWizardValue(id, value);
    }
    addSystemLog(`Applied the '${profile.title}' template recommendation. Review the resulting choices before continuing.`, "info");
  }

  function serializeConfigurationValue(value: WizardValues[string], field?: ConfigurationField): string {
    if (Array.isArray(value)) {
      return field?.optionsProvider ? value.map((id) => id.toLowerCase()).sort().join(",") : value.join(",");
    }
    if (typeof value === "boolean") return value ? "true" : "false";
    return field?.optionsProvider ? value?.toLowerCase() ?? "" : value ?? "";
  }

  function scheduleDraftSave() {
    if (!selectedEntry || pinnedRelease) return;
    const sharedFields = new Set(appliedWorkspaceFields.flatMap(({ id, location }) => [id, location]));
    const values = Object.fromEntries(
      Object.entries(withoutAcknowledgements(selectedEntry.manifest, wizardValues)).filter(
        ([key, value]) => !sensitiveWizardFields.has(key) && !sharedFields.has(key) && value !== undefined
      )
    );
    pendingDraft = { templateId: selectedEntry.id, identity: structuredClone(selectedEntry), values: structuredClone(values), session: wizardSession };
    if (draftTimer) clearTimeout(draftTimer);
    draftTimer = setTimeout(flushDraftSave, 500);
  }

  function flushDraftSave() {
    if (draftTimer) clearTimeout(draftTimer);
    draftTimer = null;
    const draft = pendingDraft;
    pendingDraft = null;
    if (!draft) return;
    draftSaveQueue = draftSaveQueue.then(async () => {
      try {
        await saveWizardDraft(draft.templateId, draft.values, draft.identity);
        if (draft.session === wizardSession && draftNotice?.kind === "saveError") draftNotice = null;
      } catch {
        addSystemLog("Wizard choices could not be saved locally. Recent changes may need to be entered again when reopening the template.", "warning");
        if (draft.session !== wizardSession) outputOpen = true;
        if (draft.session === wizardSession && selectedEntry?.id === draft.templateId) {
          draftNotice = { kind: "saveError", message: "Your latest choices could not be saved locally. They are still available in this window." };
        }
      }
    });
  }

  async function nextStep() {
    if (!wizardPlan) return;
    const session = wizardSession;
    const generation = wizardEditGeneration;
    if (activePage?.kind === "source" && pinnedRelease && !selectedInspection) return;
    if (activePage?.kind === "source" && ["github", "localTemplate", "existingProject"].includes(String(wizardValues.sourceMode))) {
      try {
        const sourcePath = String(
          wizardValues.sourceMode === "existingProject"
            ? wizardValues.projectPath
            : wizardValues.sourcePath
        );
        const cachedInspection =
          ((wizardValues.sourceMode !== "github" && selectedInspection?.sourcePath === sourcePath) ||
            (pinnedRelease?.repository === sourcePath && selectedInspection?.entry.commit === pinnedRelease.revision))
            ? selectedInspection
            : null;
        const inspectionAlreadyReported = Boolean(cachedInspection);
        const inspection =
          cachedInspection ??
          (wizardValues.sourceMode === "github"
            ? await inspectGitHubTemplate(sourcePath)
            : await inspectLocalTemplate(sourcePath));
        if (session !== wizardSession || generation !== wizardEditGeneration) return;
        wizardAcknowledgements = [];
        wizardValues = withoutAcknowledgements(inspection.entry.manifest, wizardValues);
        selectedEntry = inspection.entry;
        selectedInspection = inspection;
        selectedInspectionPath = sourcePath;
        sourceTrustAccepted = false;
        for (const group of selectedEntry.manifest?.configuration.groups ?? []) {
          for (const field of group.fields) {
            if (field.type !== "acknowledgement" && wizardValues[field.id] === undefined && field.default != null) {
              wizardValues = { ...wizardValues, [field.id]: field.default };
            }
          }
        }
        wizardValues = withAcknowledgementControllerValues(selectedEntry.manifest, wizardValues);
        wizardPlan = calculateWizardPlan(selectedEntry, wizardValues, wizardPlan, wizardAcknowledgements, providerViews);
        if (!inspectionAlreadyReported) {
          inspection.warnings.forEach((warning) => addSystemLog(warning, "warning"));
          if (inspection.warnings.length) outputOpen = true;
        }
        activeStep = Math.max(
          0,
          wizardPlan.pages.findIndex((page) => page.id === "overview")
        );
        return;
      } catch (error) {
        if (session !== wizardSession || generation !== wizardEditGeneration) return;
        addSystemLog(`Source inspection failed: ${String(error)}`, "error");
        outputOpen = true;
        return;
      }
    }
    activeStep = Math.min(activeStep + 1, wizardPlan.pages.length - 1);
    if (wizardPlan.pages[activeStep]?.kind === "environment" && !azureDiscovery && !manualAzureScope) {
      void loadAzureDiscovery();
    }
  }

  function editReviewSection(pageId: string) {
    if (!wizardPlan || activePage?.kind !== "review") return;
    const index = wizardPlan.pages.findIndex((page) => page.id === pageId);
    if (index < 0 || index >= activeStep) return;
    hookExecutionAccepted = false;
    activeStep = index;
  }

  async function loadAzureDiscovery(subscriptionId?: string, refresh = false) {
    const session = wizardSession;
    const request = ++azureDiscoveryRequest;
    const targetGeneration = azureTargetGeneration;
    const isCurrent = () => session === wizardSession && request === azureDiscoveryRequest && targetGeneration === azureTargetGeneration;
    azureDiscoveryLoading = true;
    azureDiscoveryError = "";
    try {
      let result = await discoverAzureScope(subscriptionId, refresh);
      if (!isCurrent()) return;
      let preferredSubscriptionId = subscriptionId;
      if (!subscriptionId) {
        const current = result.subscriptions.find(
          (subscription) => subscription.id.toLowerCase() === String(wizardValues.subscriptionId).toLowerCase()
        );
        const preferred = current ?? result.subscriptions.find((subscription) => subscription.isDefault) ?? result.subscriptions[0];
        if (preferred) {
          preferredSubscriptionId = preferred.id;
          result = await discoverAzureScope(preferred.id);
          if (!isCurrent()) return;
        }
      }
      azureDiscovery = result;
      const selected = result.subscriptions.find(
        (subscription) =>
          subscription.id.toLowerCase() ===
          String(result.selectedSubscriptionId ?? preferredSubscriptionId ?? wizardValues.subscriptionId).toLowerCase()
      );
      if (selected) {
        setWizardValue("subscriptionId", selected.id);
        setWizardValue("tenantId", selected.tenantId);
      }
      if (
        result.locations.length > 0 &&
        !result.locations.some((location) => location.name === wizardValues.location)
      ) {
        setWizardValue("location", result.locations[0].name);
      }
      result.warnings.forEach((warning) => addSystemLog(warning, "warning"));
    } catch (error) {
      if (!isCurrent()) return;
      azureDiscoveryError = String(error);
      if (!azureDiscovery) manualAzureScope = true;
    } finally {
      if (session === wizardSession && request === azureDiscoveryRequest) azureDiscoveryLoading = false;
    }
  }

  function selectAzureSubscription(subscriptionId: string) {
    const selected = azureDiscovery?.subscriptions.find(
      (subscription) => subscription.id.toLowerCase() === subscriptionId.toLowerCase()
    );
    setWizardValue("subscriptionId", subscriptionId);
    if (selected) setWizardValue("tenantId", selected.tenantId);
    void loadAzureDiscovery(subscriptionId);
  }

  function selectAzureTenant(tenantId: string) {
    setWizardValue("tenantId", tenantId);
    const candidates = azureDiscovery?.subscriptions.filter(
      (subscription) => subscription.tenantId.toLowerCase() === tenantId.toLowerCase()
    ) ?? [];
    const currentIsValid = candidates.some(
      (subscription) => subscription.id.toLowerCase() === String(wizardValues.subscriptionId).toLowerCase()
    );
    if (!currentIsValid) {
      const preferred = candidates.find((subscription) => subscription.isDefault) ?? candidates[0];
      if (preferred) selectAzureSubscription(preferred.id);
    }
  }

  function toggleManualAzureScope() {
    azureDiscoveryRequest += 1;
    azureDiscoveryLoading = false;
    manualAzureScope = !manualAzureScope;
    if (!manualAzureScope && !azureDiscovery) void loadAzureDiscovery();
  }

  function previousStep() {
    activeStep = Math.max(activeStep - 1, 0);
  }

  async function selectLocalFolder() {
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const selected = await chooseFolder();
    if (session !== wizardSession || generation !== wizardEditGeneration) return;
    if (selected) setWizardValue("projectPath", selected);
  }

  async function selectSourceFolder() {
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const selected = await chooseFolder();
    if (session !== wizardSession || generation !== wizardEditGeneration) return;
    if (selected) setWizardValue("sourcePath", selected);
  }

  async function reviewProjectAtPath(path: string, copyAsTemplate = false) {
    const session = wizardSession;
    try {
      const inspection = await inspectLocalTemplate(path);
      if (session !== wizardSession) return;
      startWizard(inspection.entry);
      wizardEditGeneration += 1;
      selectedInspection = inspection;
      selectedInspectionPath = path;
      wizardValues = {
        ...wizardValues,
        sourceMode: copyAsTemplate ? "localTemplate" : "existingProject",
        sourcePath: path,
        projectPath: copyAsTemplate ? "" : path
      };
      wizardPlan = calculateWizardPlan(inspection.entry, wizardValues, wizardPlan ?? undefined);
      if (inspection.warnings.length) {
        inspection.warnings.forEach((warning) => addSystemLog(warning, "warning"));
        outputOpen = true;
      }
    } catch (error) {
      if (session !== wizardSession) return;
      addSystemLog(`Could not inspect local project: ${String(error)}`, "error");
      outputOpen = true;
    }
  }

  async function openLocalProject(copyAsTemplate = false) {
    const session = wizardSession;
    const selected = await chooseFolder();
    if (!selected || session !== wizardSession) return;
    await reviewProjectAtPath(selected, copyAsTemplate);
  }

  function reviewSelectedProjectSource() {
    if (selectedProject && !activeOperationId) void reviewProjectAtPath(selectedProject.path);
  }

  async function checkTools() {
    data = { ...data, tools: data.tools.map((tool) => ({ ...tool, state: "checking" })) };
    try {
      data = { ...data, tools: await refreshTools() };
      prerequisiteEvaluationKey = "";
    } catch (error) {
      addSystemLog(`Tool check failed: ${String(error)}`, "error");
    }
  }

  async function requestToolInstall(tool: ToolStatus) {
    try {
      installPlan = await previewToolInstall(tool.id);
    } catch (error) {
      addSystemLog(`Could not prepare installation: ${String(error)}`, "error");
      outputOpen = true;
    }
  }

  async function confirmToolInstall() {
    if (!installPlan || installingToolId) return;
    const plan = installPlan;
    installingToolId = plan.id;
    addSystemLog(`Approved: ${plan.action} from ${plan.source} for ${plan.scope.toLowerCase()}.`, "info");
    try {
      const approval = await requestToolInstallApproval(plan.id, plan.exactVersion);
      const operationId = await installTool(plan.id, plan.exactVersion, approval.token);
      outputOpen = true;
      if (data.isNative) {
        await waitForOperation(operationId);
        await checkTools();
      } else {
        data = {
          ...data,
          tools: data.tools.map((item) =>
            item.id === plan.id ? { ...item, state: "ready", installedVersion: item.minimumVersion } : item
          )
        };
      }
      installPlan = null;
    } catch (error) {
      addSystemLog(`Installation failed: ${String(error)}`, "error");
      outputOpen = true;
    } finally {
      installingToolId = null;
    }
  }

  async function checkConnections() {
    azureDiscovery = null;
    await refreshTargetConnections(connectionTarget ?? undefined);
  }

  async function refreshTargetConnections(target?: ConnectionTarget, provider?: ConnectionStatus) {
    const request = ++connectionCheckRequest;
    const session = wizardSession;
    const currentConnections = data.connections;
    verifiedConnectionTargetKey = "";
    try {
      const connections = await refreshConnectionList(currentConnections, target);
      if (request !== connectionCheckRequest || session !== wizardSession) return false;
      verifiedConnectionTargetKey = target ? checkedConnectionTargetKey : "";
      data = {
        ...data,
        connections
      };
      if (!provider) return true;
      const status = connections.find(connection => connection.id === provider.id);
      if (!status) return false;
      const observed = { ...status, scopes: provider.scopes };
      return target ? connectionMeetsTarget(observed, target) : connectionMeetsRequirements(observed);
    } catch (error) {
      if (request !== connectionCheckRequest || session !== wizardSession) return false;
      data = { ...data, connections: unverifiedConnections(currentConnections) };
      addSystemLog(`Connection check failed: ${String(error)}`, "error");
      return false;
    } finally {
      if (request === connectionCheckRequest && session === wizardSession) reviewSessionChanged();
    }
  }

  async function verifyConnection(provider: ConnectionStatus, target?: ConnectionTarget) {
    const request = ++connectionCheckRequest;
    const session = wizardSession;
    const targetGeneration = azureTargetGeneration;
    verifiedConnectionTargetKey = "";
    const checkingConnections = data.connections.map((connection) =>
      connection.id === provider.id ? { ...connection, state: "checking" as const } : connection
    );
    data = { ...data, connections: checkingConnections };
    const isCurrent = () => request === connectionCheckRequest && session === wizardSession && targetGeneration === azureTargetGeneration;
    const result = await verifyConnectionContext(provider, checkingConnections, target, undefined, isCurrent);
    if (!result || !isCurrent()) return false;
    verifiedConnectionTargetKey = target ? checkedConnectionTargetKey : "";
    data = { ...data, connections: result.connections };
    if (result.connected) return true;
    addSystemLog(
      target
        ? `${provider.name} sign-in completed, but tenant ${target.tenantId} and subscription ${target.subscriptionId} are not visible yet. Use Check all to retry.`
        : `${provider.name} sign-in completed, but its saved context is not visible yet. Use Check all to retry.`,
      "warning"
    );
    return false;
  }

  async function connect(provider: ConnectionStatus, target?: ConnectionTarget) {
    if (provider.id === "graphPowerShell" && nativeRuntime) {
      const review = requirementReview;
      if (!review || !graphExpectedAccount) {
        addSystemLog("Enter the exact Graph account and tenant before approving an owned session.", "error");
        return false;
      }
      const request = ++connectionCheckRequest;
      const session = wizardSession;
      const context = prerequisiteEvaluationKey;
      const epoch = graphSessionEpoch;
      const expectedAccount = graphExpectedAccount;
      graphSessionOpening = true;
      try {
        await graphSessionDisposal;
        if (request !== connectionCheckRequest || epoch !== graphSessionEpoch || session !== wizardSession || context !== prerequisiteEvaluationKey) return false;
        await requestGraphSession(review.selection, review.snapshot, expectedAccount);
        if (request !== connectionCheckRequest || epoch !== graphSessionEpoch || session !== wizardSession || context !== prerequisiteEvaluationKey) return false;
        return await refreshTargetConnections(target, provider);
      } catch (error) {
        if (request === connectionCheckRequest && epoch === graphSessionEpoch && session === wizardSession) addSystemLog(`Owned Graph session failed: ${String(error)}`, "error");
        return false;
      } finally {
        if (epoch === graphSessionEpoch) {
          graphSessionOpening = false;
          reviewSessionChanged();
        }
      }
    }
    const request = ++connectionCheckRequest;
    const session = wizardSession;
    const targetGeneration = azureTargetGeneration;
    const isCurrent = () => request === connectionCheckRequest && session === wizardSession && targetGeneration === azureTargetGeneration;
    verifiedConnectionTargetKey = "";
    data = { ...data, connections: data.connections.map((connection) => ({ ...connection, state: "checking", grantedScopes: [] })) };
    addSystemLog(
      target
        ? `Starting ${provider.name} sign-in for tenant ${target.tenantId}.`
        : `Starting ${provider.name} sign-in.`,
      "info"
    );
    outputOpen = true;
    try {
      const operationId = await login(provider.id, provider.scopes ?? [], target);
      if (data.isNative) {
        await waitForOperation(operationId);
        return isCurrent() && await verifyConnection(provider, target);
      }
      if (!isCurrent()) return false;
      data = { ...data, connections: previewConnectedProvider(data.connections, provider, target) };
      return true;
    } catch (error) {
      if (!isCurrent()) return false;
      data = { ...data, connections: unverifiedConnections(data.connections) };
      addSystemLog(`Sign-in failed: ${String(error)}`, "error");
      return false;
    }
  }

  async function connectRequired() {
    const target = connectionTarget ?? undefined;
    const session = wizardSession;
    const generation = wizardEditGeneration;
    for (const connection of requiredConnections.filter(
      (item) =>
        item.required && (!connectionMeetsRequirements(item) ||
        Boolean(target && !connectionMeetsTarget(item, target)))
    )) {
      if (session !== wizardSession || generation !== wizardEditGeneration) break;
      if (!await connect(connection, target)) break;
    }
  }

  async function runPreflight() {
    if (!selectedEntry || activeOperationId || preflightStarting || operationState === "running") return;
    if (requiresInteractiveTerminal) {
      addSystemLog("This template requires interactive terminal input. Use Prepare and open terminal to continue.", "warning");
      outputOpen = true;
      return;
    }
    preflightRan = false;
    outputOpen = true;
    if (!selectedEntry.trusted && !sourceTrustAccepted) {
      addSystemLog("Review and approve this source before preflight.", "error");
      return;
    }
    if (!hookExecutionAccepted) {
      addSystemLog("Review and approve pinned template code execution before continuing.", "error");
      return;
    }
    if (!selectedPlatformSupported) {
      addSystemLog(`This template does not support ${data.platform}.`, "error");
      return;
    }
    if (!requiredToolsReady) {
      addSystemLog("Install or update every required tool before preflight.", "error");
      return;
    }
    if (!requiredConnectionsReady || requiredTenantMismatch) {
      addSystemLog("Connect the required providers to one tenant before preflight.", "error");
      return;
    }
    if (!wizardValues.tenantId || !wizardValues.subscriptionId) {
      addSystemLog("Select an Azure tenant and subscription before preflight.", "error");
      return;
    }
    if (!requiredConnectionsMatchTarget) {
      addSystemLog(connectionBlockingGuidance(requiredConnections, connectionTarget), "error");
      return;
    }
    const configurationIssues =
      wizardPlan?.pages.flatMap((page) => page.blockingIssues) ?? [];
    if (configurationIssues.length > 0) {
      configurationIssues.forEach((issue) => addSystemLog(issue, "error"));
      return;
    }
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const isCurrent = () => session === wizardSession && generation === wizardEditGeneration;
    preflightStarting = true;
    try {
      if (!(await runRegisteredPermissionChecks())) return;
      addSystemLog("Validated template manifest and pinned source revision.", "success");
      addSystemLog("Checked required tools, connection state, and environment inputs.", "success");
      const projectPath = await materializeProject();
      if (!isCurrent()) return;
      if (selectedEntry?.id === "pim-application-adoption") {
        const project = data.projects.find((entry) => entry.path === projectPath);
        if (!project) throw new Error("The prepared review project is unavailable.");
        await openProjectWorkspace(project);
        return;
      }
      addSystemLog(
        "Starting azd provision --preview --no-prompt. Pinned template hooks may modify local or cloud state.",
        "warning"
      );
      const operationId = await startApprovedDeploymentOperation(
        "preview",
        projectPath,
        String(wizardValues.environmentName || "dev"),
        wizardAcknowledgements,
        isCurrent
      );
      preflightOperationId = operationId;
      preflightContext = { session, generation };
      operationProjectPaths.set(operationId, projectPath);
      operationEnvironments.set(operationId, String(wizardValues.environmentName || "dev"));
      activeOperationId = operationId;
      activeOperationKind = "preview";
      operationState = "running";
      const earlyEvent = [...operationEvents].reverse().find(
        (event) => event.operationId === operationId && event.kind === "preview"
      );
      if (earlyEvent) handleOperationEvent(earlyEvent, true);
      else if (!data.isNative) simulateOperation(operationId, "preview");
    } catch (error) {
      if (session === wizardSession) invalidateAcknowledgements();
      addSystemLog(`Preflight failed: ${String(error)}`, "error");
      operationState = "idle";
      activeOperationKind = null;
    } finally {
      preflightStarting = false;
    }
  }

  async function materializeProject(): Promise<string> {
    if (!selectedEntry) throw new Error("No template is selected.");
    assertAcknowledgements(selectedEntry.manifest, wizardValues, wizardAcknowledgements, providerViews);
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const isCurrent = () => session === wizardSession && generation === wizardEditGeneration;
    let projectPath = String(wizardValues.projectPath || "");
    if (projectPrepared) {
      if (!wizardPlan) throw new Error("The deployment plan is not available.");
      const environment = String(wizardValues.environmentName || "dev");
      if (preparedEnvironmentName !== environment) {
        const subscription = String(wizardValues.subscriptionId || "") || undefined;
        const location = String(wizardValues.location || "") || undefined;
        const environments = await listProjectEnvironments(projectPath);
        if (!isCurrent()) throw new Error("Configuration changed before selecting an environment. Review again.");
        if (environments.some((item) => item.name === environment)) {
          await selectProjectEnvironment(projectPath, environment);
        } else {
          await createProjectEnvironment(
            projectPath,
            environment,
            subscription,
            location
          );
        }
        if (!isCurrent()) throw new Error("Configuration changed while selecting an environment. Review again.");
        preparedEnvironmentName = environment;
      }
      const targetValues: Record<string, string | boolean | string[] | undefined> = {
        ...environmentValuesForPlan(wizardPlan, wizardValues, true),
        AZURE_LOCATION: wizardValues.location,
        AZURE_TENANT_ID: wizardValues.tenantId,
        AZURE_SUBSCRIPTION_ID: wizardValues.subscriptionId,
        AZURE_RESOURCE_GROUP: wizardValues.resourceGroup
      };
      const values = Object.entries(targetValues)
        .filter(([, value]) => value !== undefined)
        .map(([name, value]) => ({ name, value: serializeConfigurationValue(value) }));
      for (const name of preparedEnvironmentVariables.get(environment) ?? []) {
        if (!Object.hasOwn(targetValues, name)) values.push({ name, value: "" });
      }
      if (!isCurrent()) throw new Error("Configuration changed. Review and acknowledge again.");
      await setProjectEnvironmentValues(projectPath, environment, values);
      if (!isCurrent()) throw new Error("Configuration changed while saving the environment. Review again.");
      preparedEnvironmentVariables.set(environment, new Set(values.map(({ name }) => name)));
      addSystemLog("Refreshed the prepared project environment with the reviewed values.", "success");
      return projectPath;
    }
    if (!projectPrepared) {
      addSystemLog("Materializing the pinned template and applying environment values.", "info");
      if (!wizardPlan) throw new Error("The deployment plan is not available.");
      let result: Awaited<ReturnType<typeof materializeDeploymentProject>>;
      try {
        result = await materializeDeploymentProject(selectedEntry, wizardPlan, wizardValues, selectedInspection?.sourceBinding, wizardAcknowledgements, isCurrent, providerViews);
      } catch (error) {
        if (wizardValues.sourceMode !== "existingProject") {
          try {
            data = { ...data, projects: await listProjects() };
          } catch {
            // Preserve the original preparation failure when the recovery refresh also fails.
          }
          throw new Error(
            `${String(error)} The destination was preserved and registered under Projects as attention required. Inspect it for a usable azure.yaml before resuming, or remove the folder manually if you want a clean retry.`
          );
        }
        throw error;
      }
      if (!isCurrent()) throw new Error("The wizard changed while preparing. Reopen the preserved project to review it.");
      const project = result.project;
      projectPath = project.path;
      wizardValues = result.values;
      data = {
        ...data,
        projects: [project, ...data.projects.filter((existing) => existing.path !== project.path)]
      };
      projectPrepared = true;
      preparedEnvironmentName = String(wizardValues.environmentName || "dev");
      preparedEnvironmentVariables.set(preparedEnvironmentName, new Set(
        Object.keys(environmentValuesForPlan(wizardPlan, wizardValues))
      ));
    }
    return projectPath;
  }

  async function runRegisteredPermissionChecks(): Promise<boolean> {
    if (!selectedEntry) return false;
    if (permissionChecksRunning) return false;
    const review = requirementReview;
    if (!review) {
      addSystemLog("Wait for the effective requirements to be reviewed before running checks.", "warning");
      return false;
    }
    const checks = review.snapshot.requirements.permissionChecks;
    const requestedConfiguration = JSON.stringify([selectedEntry, wizardValues]);
    permissionCheckResults = [];
    if (checks.length === 0) return true;
    permissionChecksRunning = true;
    addSystemLog(`Running ${checks.length} registered permission check${checks.length === 1 ? "" : "s"}.`, "info");
    try {
      const permissionTenantId = String(
        wizardValues.tenantId || requiredConnections.find((connection) => connection.tenantId)?.tenantId || ""
      );
      const permissionSubscriptionId = String(
        wizardValues.subscriptionId || requiredConnections.find((connection) => connection.subscriptionId)?.subscriptionId || ""
      );
      if (!permissionTenantId || !permissionSubscriptionId) {
        addSystemLog("Select an Azure tenant and subscription before running registered permission checks.", "error");
        return false;
      }
      const results = await checkRequirementPermissions(review.selection, review.snapshot);
      if (review !== requirementReview || requestedConfiguration !== JSON.stringify([selectedEntry, wizardValues])) {
        addSystemLog("Configuration changed during permission checks. Run checks again for the current choices.", "warning");
        return false;
      }
      permissionCheckResults = results;
      for (const result of permissionCheckResults) {
        addSystemLog(
          `${result.name}: ${result.detail}`,
          result.state === "failed" ? "error" : result.state === "warning" ? "warning" : "success"
        );
      }
      if (permissionCheckResults.some((result) => result.blocking)) {
        addSystemLog("Resolve the required permission failures before continuing.", "error");
        return false;
      }
      return true;
    } catch (error) {
      addSystemLog(`Permission checks failed: ${String(error)}`, "error");
      return false;
    } finally {
      permissionChecksRunning = false;
    }
  }

  async function openExistingProjectTerminal() {
    if (!selectedEntry || interactivePreparing || terminalOpening) return;
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const path = String(wizardValues.projectPath);
    const environment = String(wizardValues.environmentName || "dev");
    if (!selectedPlatformSupported || !requiredToolsReady || !requiredConnectionsReady || requiredTenantMismatch) {
      addSystemLog("Resolve the template platform, tool, and connection requirements before opening the terminal.", "error");
      outputOpen = true;
      return;
    }
    if (!(await runRegisteredPermissionChecks())) return;
    outputOpen = true;
    try {
      if (session !== wizardSession || generation !== wizardEditGeneration) return;
      await launchExternalTerminal(path, environment);
    } catch (error) {
      addSystemLog(`Could not open the project terminal: ${String(error)}`, "error");
    }
  }

  async function prepareAndOpenInteractiveTerminal() {
    if (!selectedEntry || activeOperationId || interactivePreparing || permissionChecksRunning) return;
    const manualPilot = isCliPilot(selectedEntry);
    if (regionalRetryBlocked) {
      addSystemLog("Choose a different subscription or region and rerun readiness before preparing a new terminal handoff. The failed target will not be replayed.", "warning");
      return;
    }
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const environment = String(wizardValues.environmentName || "dev");
    if (!selectedEntry.trusted && !sourceTrustAccepted) {
      addSystemLog("Review and approve this source before opening the terminal.", "error");
      outputOpen = true;
      return;
    }
    if (!hookExecutionAccepted) {
      addSystemLog("Review and approve pinned template code execution before opening the terminal.", "error");
      outputOpen = true;
      return;
    }
    if (!selectedPlatformSupported || !requiredToolsReady || !requiredConnectionsReady || requiredTenantMismatch) {
      addSystemLog("Resolve the template platform, tool, and connection requirements before opening the terminal.", "error");
      outputOpen = true;
      return;
    }
    const permissionTenantId = String(
      wizardValues.tenantId || requiredConnections.find((connection) => connection.tenantId)?.tenantId || ""
    );
    const permissionSubscriptionId = String(
      wizardValues.subscriptionId || requiredConnections.find((connection) => connection.subscriptionId)?.subscriptionId || ""
    );
    const permissionTargetMismatch = Boolean(
      permissionTenantId &&
      permissionSubscriptionId &&
      requiredConnections
        .filter((connection) => connection.required)
        .some(
          (connection) =>
            connection.tenantId &&
            connection.tenantId.toLowerCase() !== permissionTenantId.toLowerCase()
        )
    );
    if (!permissionTenantId || !permissionSubscriptionId || !requiredConnectionsMatchTarget || permissionTargetMismatch) {
      addSystemLog("Select an Azure tenant and subscription that match the connected tools before opening the terminal.", "error");
      outputOpen = true;
      return;
    }
    const configurationIssues = wizardPlan?.pages.flatMap((page) => page.blockingIssues) ?? [];
    if (configurationIssues.length > 0) {
      configurationIssues.forEach((issue) => addSystemLog(issue, "error"));
      outputOpen = true;
      return;
    }
    const workspaceIssue = manualPilot ? cliPilotWorkspaceError(wizardValues)
      : usesNotificationWorkspace(selectedEntry) ? notificationWorkspaceError(wizardValues) : "";
    if (workspaceIssue) {
      addSystemLog(workspaceIssue, "error");
      outputOpen = true;
      return;
    }
    if (!(await runRegisteredPermissionChecks())) return;
    if (session !== wizardSession || generation !== wizardEditGeneration || !hookExecutionAccepted) return;
    interactivePreparing = true;
    outputOpen = true;
    addSystemLog(manualPilot ? "Preparing the local project for the standard CLI." : "Preparing the approved project before opening an interactive terminal.", "info");
    try {
      const projectPath = await materializeProject();
      if (session !== wizardSession || generation !== wizardEditGeneration) return;
      if (manualPilot) {
        preflightRan = true;
        addSystemLog("Local project prepared. Deployment status is unverified.", "success");
      } else {
        await launchExternalTerminal(projectPath, environment);
      }
    } catch (error) {
      if (session === wizardSession) invalidateAcknowledgements();
      addSystemLog(`Could not prepare the interactive project: ${String(error)}`, "error");
    } finally {
      interactivePreparing = false;
    }
  }

  async function runDeployment(action: "up" | "provision" | "deploy" = "up") {
    if (selectedEntry?.id === "pim-application-adoption") return;
    if (!selectedEntry || activeOperationId || preflightStarting || operationState === "running") return;
    if (!hookExecutionAccepted) {
      addSystemLog("Review and approve pinned template code execution before deployment.", "error");
      return;
    }
    if (requiresInteractiveTerminal) {
      addSystemLog("This template requires interactive terminal input to finish deployment.", "warning");
      outputOpen = true;
      return;
    }
    const session = wizardSession;
    const generation = wizardEditGeneration;
    const isCurrent = () => session === wizardSession && generation === wizardEditGeneration;
    const environment = String(wizardValues.environmentName || "dev");
    const entry = selectedEntry;
    if (action === "up") wizardDeployment = {
      session, projectPath: String(wizardValues.projectPath || ""), environment,
      operationId: null, state: "running", event: null
    };
    operationState = "running";
    outputOpen = true;
    addSystemLog(`Starting azd ${action} --no-prompt`, "info");
    try {
      const projectPath = await materializeProject();
      if (session !== wizardSession) return;
      if (action === "up" && wizardDeployment) wizardDeployment = { ...wizardDeployment, projectPath };
      const operationId = await startApprovedDeploymentOperation(
        action,
        projectPath,
        environment,
        wizardAcknowledgements,
        isCurrent
      );
      const earlyEvent = [...operationEvents].reverse().find((event) => event.operationId === operationId && event.kind === action) ?? null;
      if (action === "up" && wizardDeployment?.session === session) {
        wizardDeployment = { ...wizardDeployment, operationId, event: earlyEvent,
          state: earlyEvent?.state === "succeeded" || earlyEvent?.state === "failed" || earlyEvent?.state === "cancelled" ? earlyEvent.state : "running" };
      }
      operationProjectPaths.set(operationId, projectPath);
      operationEnvironments.set(operationId, environment);
      activeOperationId = operationId;
      activeOperationKind = action;
      if (earlyEvent) handleOperationEvent(earlyEvent, true);
      else if (!data.isNative) simulateOperation(operationId, action);
    } catch (error) {
      if (session === wizardSession) invalidateAcknowledgements();
      if (action === "up" && wizardDeployment?.session === session) wizardDeployment = { ...wizardDeployment, state: "failed", error: `Could not start deployment: ${String(error)}` };
      operationState = "failed";
      activeOperationKind = null;
      addSystemLog(`Could not start deployment: ${String(error)}`, "error");
    }
  }

  function simulateOperation(operationId: string, action: string) {
    const messages =
      action === "preview"
        ? ([
            ["Reading environment configuration", 15],
            ["Resolving Azure subscription and location", 32],
            ["Compiling infrastructure", 55],
            ["Comparing proposed Azure resource changes", 78],
            ["Infrastructure preview completed", 100]
          ] as const)
        : ([
            ["Reading environment configuration", 12],
            ["Resolving Azure subscription and location", 25],
            ["Generating infrastructure deployment plan", 42],
            ["Provisioning Azure resources", 67],
            ["Packaging application services", 82],
            ["Deploying application", 94],
            ["Deployment completed", 100]
          ] as const);
    messages.forEach(([message, progress], index) => {
      setTimeout(() => {
        handleOperationEvent({
          operationId,
          kind: action,
          state: progress === 100 ? "succeeded" : "running",
          timestamp: new Date().toISOString(),
          stream: "stdout",
          level: progress === 100 ? "success" : "info",
          message,
          progress,
          outcome:
            progress === 100
              ? {
                  resourceState: ["up", "provision", "deploy", "down"].includes(action)
                    ? "changed"
                    : action === "preview"
                      ? "possiblyModified"
                      : "unchanged",
                  summary:
                    action === "up"
                      ? "Deployment completed successfully."
                      : action === "preview"
                        ? "Infrastructure preview completed successfully."
                        : `${action} completed successfully.`,
                  guidance: ["up", "provision", "deploy", "down"].includes(action)
                    ? "Refresh project state to inspect the resulting Azure resources."
                    : action === "preview"
                      ? "Template hooks may have changed local files, Azure resources, or directory objects. Review the output and refresh project state before continuing."
                      : "No Azure resource changes were applied by this action.",
                  retryable: false
                }
              : undefined
        });
      }, 450 * (index + 1));
    });
  }

  function handleOperationEvent(event: OperationEvent, replay = false) {
    if (!replay) operationEvents = [...operationEvents.slice(-499), event];
    if (event.kind === "up" && wizardDeployment?.operationId === event.operationId) {
      wizardDeployment = { ...wizardDeployment, event,
        state: event.state === "succeeded" || event.state === "failed" || event.state === "cancelled" ? event.state : "running" };
    }
    if (event.state === "succeeded" || event.state === "failed" || event.state === "cancelled") {
      completedOperations.set(event.operationId, event);
      const waiter = operationResolvers.get(event.operationId);
      if (waiter) {
        operationResolvers.delete(event.operationId);
        if (event.state === "succeeded") waiter.resolve(event);
        else waiter.reject(new Error(event.message));
      }
      const projectPath = operationProjectPaths.get(event.operationId);
      const operationEnvironment = operationEnvironments.get(event.operationId);
      if (
        event.kind === "refresh" && projectPath && operationEnvironment &&
        selectedProject?.path === projectPath && selectedProject.environment === operationEnvironment &&
        selectedProjectTemplate?.entry.manifest?.applicationOwnership
      ) {
        applicationOwnershipRefresh += 1;
      }
      if (
        projectPath &&
        ["up", "provision", "preview", "deploy", "refresh", "show", "down"].includes(event.kind)
      ) {
        const projectState = event.state === "succeeded" ? "ready" : "attention";
        data = {
          ...data,
          projects: data.projects.map((project) =>
            project.path === projectPath
              ? { ...project, state: projectState, lastOperation: event.timestamp }
              : project
          )
        };
        if (selectedProject?.path === projectPath) {
          selectedProject = {
            ...selectedProject,
            state: projectState,
            lastOperation: event.timestamp
          };
          projectOperationHistory = [
            event,
            ...projectOperationHistory.filter((item) => item.operationId !== event.operationId)
          ];
        }
      }
      if (
        event.kind === "preview" &&
        event.state === "succeeded" &&
        projectPath &&
        operationEnvironment &&
        selectedProject?.path === projectPath &&
        selectedProject.environment === operationEnvironment
      ) {
        projectPreview = { projectPath, environment: operationEnvironment, event };
      }
      if (
        event.kind === "up" &&
        projectPath &&
        operationEnvironment &&
        selectedProject?.path === projectPath &&
        selectedProject.environment === operationEnvironment
      ) {
        const result: ProjectDeploymentResult = {
          event,
          projectPath,
          environment: operationEnvironment,
          refreshState: "loading"
        };
        projectDeploymentResult = result;
        void refreshDeploymentResult(result);
      }
      operationProjectPaths.delete(event.operationId);
      operationEnvironments.delete(event.operationId);
    }
    if (
      preflightOperationId === event.operationId &&
      (event.state === "succeeded" || event.state === "failed" || event.state === "cancelled")
    ) {
      preflightRan = event.state === "succeeded" &&
        preflightContext?.session === wizardSession &&
        preflightContext?.generation === wizardEditGeneration;
      preflightOperationId = null;
      preflightContext = null;
      activeOperationId = null;
      activeOperationKind = null;
      operationState = "idle";
      if (preflightRan) {
        addSystemLog("Infrastructure preview completed. Review template hook output and current state before deployment.", "warning");
      }
      return;
    }
    if (
      activeOperationId === event.operationId &&
      (event.state === "succeeded" || event.state === "failed" || event.state === "cancelled")
    ) {
      operationState = event.state;
      activeOperationId = null;
      activeOperationKind = null;
    } else if (activeOperationId === event.operationId) {
      operationState = "running";
      activeOperationKind = event.kind;
    }
  }

  async function refreshDeploymentResult(result: ProjectDeploymentResult | null = projectDeploymentResult) {
    if (!result) return;
    projectDeploymentResult = { ...result, refreshState: "loading", refreshError: undefined };
    try {
      const state = await getProjectState(result.projectPath, result.environment);
      if (projectDeploymentResult?.event.operationId !== result.event.operationId) return;
      projectDeploymentResult = { ...result, refreshState: "ready", state };
      if (
        selectedProject?.path === result.projectPath &&
        selectedProject.environment === result.environment
      ) {
        projectState = state;
      }
    } catch (error) {
      if (projectDeploymentResult?.event.operationId !== result.event.operationId) return;
      projectDeploymentResult = {
        ...result,
        refreshState: "failed",
        refreshError: String(error)
      };
    }
  }

  function waitForOperation(operationId: string): Promise<OperationEvent> {
    const completed = completedOperations.get(operationId);
    if (completed) {
      completedOperations.delete(operationId);
      return completed.state === "succeeded"
        ? Promise.resolve(completed)
        : Promise.reject(new Error(completed.message));
    }
    return new Promise((resolve, reject) => {
      operationResolvers.set(operationId, { resolve, reject });
      setTimeout(() => {
        if (operationResolvers.delete(operationId)) {
          reject(new Error("Operation status timed out."));
        }
      }, 15 * 60 * 1000);
    });
  }

  async function stopOperation() {
    if (!activeOperationId) return;
    await cancelTrackedOperation(activeOperationId, activeOperationKind ?? "up");
  }

  async function stopWizardDeployment() {
    const deployment = currentWizardDeployment;
    if (!deployment?.operationId || deployment.state !== "running") return;
    await cancelTrackedOperation(deployment.operationId, "up");
  }

  function invalidateAcknowledgements() {
    wizardAcknowledgements = [];
    projectAcknowledgements = [];
    wizardEditGeneration += 1;
    if (selectedEntry) {
      wizardValues = withoutAcknowledgements(selectedEntry.manifest, wizardValues);
      wizardPlan = calculateWizardPlan(selectedEntry, wizardValues, wizardPlan ?? undefined);
    }
  }

  async function cancelTrackedOperation(operationId: string, kind: string) {
    invalidateAcknowledgements();
    await cancelOperation(operationId);
    if (!data.isNative) {
      const mutating = ["up", "provision", "deploy", "down", "preview"].includes(kind);
      handleOperationEvent({
        operationId,
        kind,
        state: "cancelled",
        timestamp: new Date().toISOString(),
        stream: "system",
        level: "warning",
        message: "Cancellation requested by user.",
        outcome: {
          resourceState: mutating ? "possiblyModified" : "unchanged",
          summary: `${kind === "up" ? "Deployment" : kind === "preview" ? "Infrastructure preview" : kind} was cancelled.`,
          guidance: mutating
            ? "The local process stopped, but Azure operations already accepted may continue. Review the output and refresh state before retrying."
            : "No Azure resource changes were applied by this action. Retry when ready.",
          retryable: true
        }
      });
    }
  }

  function addSystemLog(message: string, level: OperationEvent["level"], operationId: string | null = activeOperationId) {
    handleOperationEvent({
      operationId: operationId ?? "system",
      kind: "system",
      state: operationId ? "running" : "succeeded",
      timestamp: new Date().toISOString(),
      stream: "system",
      level,
      message
    });
  }

  function hydrateEnvironmentConfiguration(values: ProjectEnvironmentValue[]) {
    projectEnvironmentValues = values;
    const next: Record<string, string> = {};
    for (const field of selectedProjectConfigurationFields) {
      const status = values.find((value) => value.name === field.environmentVariable);
      if (status?.value !== undefined) next[field.id] = status.value;
      else if (!status?.isSet && field.default != null) {
        next[field.id] = Array.isArray(field.default) ? field.default.join(",") : String(field.default);
      } else next[field.id] = "";
    }
    environmentConfigurationValues = next;
    environmentConfigurationDirty = [];
    environmentConfigurationState = "ready";
  }

  function isCurrentProject(request: number, path: string, environment?: string) {
    return request === projectWorkspaceRequest && selectedProject?.path === path &&
      (environment === undefined || selectedProject.environment === environment);
  }

  function closeProjectWorkspace() {
    if (!canLeaveProjectEdits()) return;
    clearTerminalHandoff();
    projectWorkspaceRequest += 1;
    selectedProject = null;
    projectAcknowledgements = [];
    rawVariableName = "";
    rawVariableValue = "";
  }

  function canLeaveProjectEdits() {
    if (!selectedProject || !hasUnsavedProjectEdits) return true;
    projectTab = "environments";
    projectEditsNotice = true;
    return false;
  }

  function discardRawVariable() {
    if (environmentConfigurationBusy || environmentBusy) return;
    rawVariableName = "";
    rawVariableValue = "";
  }

  async function loadEnvironmentConfiguration(projectPath: string, environment: string, preserveEdits = false) {
    const workspace = projectWorkspaceRequest;
    if (!isCurrentProject(workspace, projectPath, environment)) return;
    const request = ++environmentReadRequest;
    if (!preserveEdits) projectAcknowledgements = [];
    const isCurrent = () => request === environmentReadRequest && isCurrentProject(workspace, projectPath, environment);
    environmentConfigurationState = "loading";
    environmentConfigurationError = "";
    try {
      const values = await getProjectEnvironmentValues(projectPath, environment);
      if (!isCurrent()) return;
      const previousTenant = projectEnvironmentValues.find((value) => value.name === "AZURE_TENANT_ID")?.value;
      const currentTenant = values.find((value) => value.name === "AZURE_TENANT_ID")?.value;
      const tenantChanged = previousTenant?.toLowerCase() !== currentTenant?.toLowerCase();
      const dirty = preserveEdits ? environmentConfigurationDirty.filter((name) =>
        !tenantChanged || !selectedProjectConfigurationFields.some((field) =>
          field.environmentVariable === name && field.optionsProvider)) : [];
      const edits = Object.fromEntries(selectedProjectConfigurationFields
        .filter((field) => dirty.includes(field.environmentVariable))
        .map((field) => [field.id, environmentConfigurationValues[field.id]]));
      hydrateEnvironmentConfiguration(values);
      environmentConfigurationValues = { ...environmentConfigurationValues, ...edits };
      environmentConfigurationDirty = dirty;
      const freshValues = configurationValuesForProof(values);
      projectAcknowledgements = projectAcknowledgements.filter((proof) => acknowledgementFields(selectedProjectTemplate?.entry.manifest)
        .some(({ field, group }) => field.id === proof.fieldId && acknowledgementMatches(field, group, freshValues, [proof], providerViews)));
    } catch {
      if (!isCurrent()) return;
      projectEnvironmentValues = [];
      environmentConfigurationState = "error";
      environmentConfigurationError = "Environment configuration could not be read. Retry to load the saved values.";
    }
  }

  function setEnvironmentConfigurationValue(field: ConfigurationField, value: string) {
    projectPreview = null;
    environmentConfigurationValues = { ...environmentConfigurationValues, [field.id]: value };
    if (!environmentConfigurationDirty.includes(field.environmentVariable)) {
      environmentConfigurationDirty = [...environmentConfigurationDirty, field.environmentVariable];
    }
  }

  function configurationValuesForProof(values: ProjectEnvironmentValue[]): WizardValues {
    return { tenantId: values.find((value) => value.name === "AZURE_TENANT_ID")?.value ?? "",
      ...Object.fromEntries(selectedProjectConfigurationFields.map((field) => {
        const value = values.find((value) => value.name === field.environmentVariable)?.value;
        return [field.id, value === undefined ? field.default : field.type === "boolean" || field.type === "acknowledgement"
          ? value === "true" : field.type === "multiselect" ? value.split(",").filter(Boolean) : value];
      })) };
  }

  function setProjectConfigurationValue(field: ConfigurationField, value: WizardValues[string]) {
    const changed = changeAcknowledgementValues(selectedProjectTemplate?.entry.manifest, projectConfigurationWizardValues, projectAcknowledgements, field.id, value, providerViews);
    projectAcknowledgements = changed.proofs;
    for (const candidate of selectedProjectConfigurationFields) {
      const next = changed.values[candidate.id];
      if ((candidate.id === field.id || candidate.type === "acknowledgement") &&
          serializeConfigurationValue(next) !== environmentConfigurationValues[candidate.id]) {
        setEnvironmentConfigurationValue(candidate, serializeConfigurationValue(next));
      }
    }
  }

  function discardEnvironmentConfigurationChanges() {
    if (environmentConfigurationBusy || environmentBusy || projectLoading) return;
    projectAcknowledgements = [];
    hydrateEnvironmentConfiguration(projectEnvironmentValues);
    environmentConfigurationError = "";
  }

  async function saveEnvironmentConfiguration() {
    if (!selectedProject?.environment || environmentConfigurationBusy || environmentBusy || projectLoading) return;
    if (projectEnvironmentWrites.has(selectedProject.path)) return;
    const project = selectedProject;
    const environment = selectedProject.environment;
    const workspace = projectWorkspaceRequest;
    const isCurrent = () => isCurrentProject(workspace, project.path, environment);
    const fields = selectedProjectConfigurationFields;
    const validationIssue = visibleProjectConfigurationFields
      .filter((field) => {
        const current = projectEnvironmentValues.find((item) => item.name === field.environmentVariable);
        const isConfiguredSensitive = Boolean(
          current?.isSet &&
          (current.sensitive || field.sensitive || field.type === "secret") &&
          !environmentConfigurationDirty.includes(field.environmentVariable)
        );
        return !isConfiguredSensitive;
      })
      .map((field) => validateField(field, projectConfigurationWizardValues[field.id]))
      .find((issue): issue is string => issue !== null);
    if (validationIssue) {
      environmentConfigurationError = validationIssue;
      return;
    }
    const names = [...new Set([...environmentConfigurationDirty, ...uninitializedAcknowledgementControllers.map((field) => field.environmentVariable)])];
    const values = names
      .map((name) => fields.find((field) => field.environmentVariable === name))
      .filter((field): field is ConfigurationField => Boolean(field))
      .map((field) => ({
        name: field.environmentVariable,
        value: serializeConfigurationValue(projectConfigurationWizardValues[field.id], field)
      }))
      .filter((value) => value.value !== "" || !projectEnvironmentValues.find((item) => item.name === value.name)?.sensitive);
    if (values.length === 0) return;
    environmentConfigurationBusy = true;
    environmentConfigurationError = "";
    const writesSelections = values.some((value) => value.value && fields.some((field) =>
      field.optionsProvider && field.environmentVariable === value.name));
    const expectedTenant = projectEnvironmentValues.find((value) => value.name === "AZURE_TENANT_ID")?.value;
    if (writesSelections && !expectedTenant) {
      environmentConfigurationBusy = false;
      environmentConfigurationError = "Set the environment tenant before saving option selections.";
      return;
    }
    const write = writesSelections
      ? setProjectEnvironmentValues(project.path, environment, values, expectedTenant)
      : setProjectEnvironmentValues(project.path, environment, values);
    projectEnvironmentWrites.set(project.path, write);
    try {
      await write;
      if (!isCurrent()) return;
      projectPreview = null;
      environmentConfigurationDirty = environmentConfigurationDirty.filter((name) => {
        const saved = values.find((value) => value.name === name);
        const field = fields.find((field) => field.environmentVariable === name);
        return !saved || !field ||
          serializeConfigurationValue(projectConfigurationWizardValues[field.id], field) !== saved.value;
      });
      addSystemLog(`Updated ${values.length} azd environment value${values.length === 1 ? "" : "s"}.`, "success");
      await loadEnvironmentConfiguration(project.path, environment, true);
    } catch {
      if (isCurrent()) environmentConfigurationError = "Configuration could not be saved. Your edits are still available; retry when ready.";
      else {
        addSystemLog("An earlier project's configuration save failed. Reopen that project and review its environment values.", "warning");
        outputOpen = true;
      }
    } finally {
      if (projectEnvironmentWrites.get(project.path) === write) projectEnvironmentWrites.delete(project.path);
      if (isCurrent()) environmentConfigurationBusy = false;
    }
  }

  async function setRawEnvironmentVariable() {
    if (!selectedProject?.environment || !rawVariableName.trim() || !rawVariableValue || environmentConfigurationBusy || environmentBusy || projectLoading) return;
    if (projectEnvironmentWrites.has(selectedProject.path)) return;
    const project = selectedProject;
    const environment = selectedProject.environment;
    const workspace = projectWorkspaceRequest;
    const name = rawVariableName.trim();
    const value = rawVariableValue;
    const isCurrent = () => isCurrentProject(workspace, project.path, environment);
    environmentConfigurationBusy = true;
    environmentConfigurationError = "";
    projectAcknowledgements = [];
    const write = setProjectEnvironmentValues(project.path, environment, [{ name, value }]);
    projectEnvironmentWrites.set(project.path, write);
    try {
      await write;
      if (!isCurrent()) return;
      projectPreview = null;
      addSystemLog("Updated an azd environment variable. Its value was not logged.", "success");
      if (rawVariableName.trim() === name && rawVariableValue === value) {
        rawVariableName = "";
        rawVariableValue = "";
      }
      await loadEnvironmentConfiguration(project.path, environment, true);
    } catch {
      if (isCurrent()) environmentConfigurationError = "The variable could not be saved. Retry when ready.";
      else {
        addSystemLog("An earlier project's variable save failed. Reopen that project and review its environment values.", "warning");
        outputOpen = true;
      }
    } finally {
      if (projectEnvironmentWrites.get(project.path) === write) projectEnvironmentWrites.delete(project.path);
      if (isCurrent()) environmentConfigurationBusy = false;
    }
  }

  async function copyText(value: string) {
    try {
      if (!navigator.clipboard) throw new Error("Clipboard is unavailable");
      await navigator.clipboard.writeText(value);
      addSystemLog("Copied to clipboard.", "success", null);
    } catch {
      addSystemLog("Could not copy to clipboard. Select and copy the displayed text manually.", "error", null);
    }
  }

  async function openProjectUrl(url: string | undefined) {
    if (!url) return;
    try {
      await openExternalUrl(url);
    } catch (error) {
      addSystemLog(`Could not open link: ${String(error)}`, "error");
      outputOpen = true;
    }
  }

  async function launchExternalTerminal(projectPath: string, environment?: string, action?: PilotTerminalAction) {
    if (!projectPath || terminalOpening || activeOperationId) return;
    terminalOpening = true;
    const request = ++terminalRequest;
    try {
      const result = action ? await openExternalTerminal(projectPath, environment, action) : await openExternalTerminal(projectPath, environment);
      if (request !== terminalRequest) return;
      terminalLaunch = result;
      const matches = (path: string) => [projectPath, result.projectPath, result.workingDirectory].includes(path);
      if (selectedProject && matches(selectedProject.path)) {
        try {
          const history = await getOperationHistory(selectedProject.path, environment);
          if (request === terminalRequest) {
            // A handoff refresh must not replace a newer lifecycle event.
            projectOperationHistory = [...history.filter(event => event.kind === "terminalHandoff"),
              ...projectOperationHistory.filter(event => event.kind !== "terminalHandoff")];
          }
        } catch { addSystemLog("Terminal handoff history could not be refreshed. Reopen the project to check it.", "warning", null); }
      }
      addSystemLog(result.opened ? action ? `Interactive azd ${action} handed off. Outcome unverified.` : "Terminal opened. Prepared, deployment not observed. The app did not run the command." : result.detail ?? "No terminal opened. Copy the reviewed instructions or retry the handoff.", result.opened ? "info" : "error", null);
    } catch (error) {
      if (request !== terminalRequest) return;
      // A rejected native request (for example a newly blocked contract) must
      // not leave previously reviewed, now stale instructions available.
      terminalLaunch = null;
      addSystemLog(`Could not open an external terminal: ${String(error)}`, "error", null);
      outputOpen = true;
    } finally {
      terminalOpening = false;
    }
  }

  function recordInteractiveDeploymentFailure() {
    if (!selectedEntry || !requiresInteractiveTerminal || !terminalLaunch?.opened || terminalLaunch.historical) return;
    const quotaEvidence = classifyAzureQuotaEvidence(terminalFailureEvidence);
    regionalFailureReport = {
      templateId: selectedEntry.id,
      environment: String(wizardValues.environmentName || "dev"),
      location: String(wizardValues.location || ""),
      subscriptionId: String(wizardValues.subscriptionId || ""),
      classification: quotaEvidence ? "quota-reported" : "quota-unconfirmed",
      ...(quotaEvidence?.kind === "error-code" ? { azureCode: quotaEvidence.code } : {}),
      ...(quotaEvidence?.kind === "regional-quota-message" ? { regionalMessageReported: true } : {}),
      recordedAt: new Date().toISOString()
    };
    terminalFailureEvidence = "";
    // A failed interactive attempt must not leave its old target handoff available to retry.
    clearTerminalHandoff();
  }

  function openRegionalRecoveryTarget() {
    if (!wizardPlan || !regionalFailureReport) return;
    const environmentPage = wizardPlan.pages.findIndex((page) => page.kind === "environment");
    if (environmentPage >= 0) activeStep = environmentPage;
  }

  function azureLocationLabel(location: string) {
    const discovered = azureDiscovery?.locations.find((item) => item.name.toLowerCase() === location.toLowerCase());
    if (discovered) return discovered.regionalDisplayName ?? discovered.displayName;
    const known: Record<string, string> = { westus: "West US", westus2: "West US 2", eastus: "East US", centralus: "Central US", westeurope: "West Europe" };
    return known[location.toLowerCase()] ?? location;
  }

  function clearTerminalHandoff() { terminalRequest += 1; terminalLaunch = null; }

  async function restoreTerminalHandoff(path: string, environment: string | undefined, isCurrent: () => boolean) {
    const request = ++terminalRequest;
    try {
      const saved = await getExternalTerminalHandoff(path, environment);
      if (isCurrent() && request === terminalRequest) terminalLaunch = saved;
    } catch {
      if (isCurrent() && request === terminalRequest) terminalLaunch = null;
    }
  }

  function launchSelectedProjectTerminal() {
    if (activeOperationId || cliPilotKind(selectedProject?.templateId)) return;
    if (!canLeaveProjectEdits()) return;
    if (selectedProject) void launchExternalTerminal(selectedProject.path, selectedProject.environment);
  }

  function launchCliPilot(action: PilotTerminalAction) {
    if (!selectedProject?.environment || !isCliPilot(selectedProjectTemplate?.entry) ||
        !projectEnvironmentReady || hasUnsavedProjectEdits || terminalOpening || activeOperationId) return;
    void launchExternalTerminal(selectedProject.path, selectedProject.environment, action);
  }

  async function retryTerminalHandoff() {
    // Re-enter the current handoff guards, never project preparation. Saved
    // instructions confer no source approval or authority to execute a lifecycle.
    const handoff = terminalLaunch;
    if (!handoff || handoff.action || terminalOpening || interactivePreparing || activeOperationId) return;
    const samePath = (path: string) => {
      const normalize = (value: string) => data.platform === "windows"
        ? value.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "").toLowerCase()
        : value;
      return normalize(path) === normalize(handoff.projectPath);
    };
    if (selectedEntry) {
      const session = wizardSession;
      const generation = wizardEditGeneration;
      const entry = selectedEntry;
      const approved = () => session === wizardSession && generation === wizardEditGeneration && selectedEntry === entry
        && terminalLaunch === handoff && samePath(String(wizardValues.projectPath || ""))
        && handoff.environment === String(wizardValues.environmentName || "dev")
        && projectPrepared && hookExecutionAccepted && (entry.trusted || sourceTrustAccepted)
        && selectedPlatformSupported && requiredToolsReady && requiredConnectionsReady && !requiredTenantMismatch && requiredConnectionsMatchTarget
        && !activeOperationId && !interactivePreparing && !terminalOpening;
      if (!approved()) {
        addSystemLog("Review the current project, source approval, tools and account target before retrying the terminal handoff.", "warning");
        return;
      }
      if (!(await runRegisteredPermissionChecks())) return;
      // Approval checkboxes do not increment the edit generation. Recheck them
      // and the entire current handoff context after the asynchronous checks.
      if (!approved()) return;
      await launchExternalTerminal(String(wizardValues.projectPath), handoff.environment);
    } else if (selectedProject) {
      if (projectLoading || environmentBusy || environmentConfigurationBusy || !samePath(selectedProject.path) || handoff.environment !== selectedProject.environment) return;
      launchSelectedProjectTerminal();
    }
  }

  function isPimProject(project: ProjectSummary, template: ProjectTemplateSnapshot | null = null) {
    if (cliPilotKind(project.templateId) || project.templateId === "pim-application-adoption" || template?.entry.manifest?.applicationOwnership?.enabledBy) return false;
    return project.templateId === "pim-pilot" ||
      template?.entry.repository.replace(/\.git$|\/$/g, "") === "https://github.com/nathanmcnulty/azd-pim";
  }
  function verificationFinished(event: OperationEvent) {
    verificationRefresh += 1;
    if (!selectedProject) return;
    const path = selectedProject.path;
    selectedProject = { ...selectedProject, lastOperation: event.timestamp };
    data = { ...data, projects: data.projects.map(project => project.path === path ? { ...project, lastOperation: event.timestamp } : project) };
    projectOperationHistory = [event, ...projectOperationHistory.filter(item => item.operationId !== event.operationId)];
  }
  function pilotEnvironment(target: { projectPath: string; environment: string }) {
    reviewSessionChanged();
    data = { ...data, projects: data.projects.map(p => p.path === target.projectPath ? { ...p, environment: target.environment } : p) };
    if (selectedProject?.path === target.projectPath) selectedProject = { ...selectedProject, environment: target.environment };
  }
  function registeredPilot(project: ProjectSummary) {
    data = { ...data, projects: [...data.projects.filter(p => p.path !== project.path), project] };
  }
  async function openProjectWorkspace(
    project: ProjectSummary,
    preserveView = false
  ) {
    if (!canLeaveProjectEdits()) return;
    const request = ++projectWorkspaceRequest;
    const isCurrent = () => isCurrentProject(request, project.path);
    if (!preserveView) {
      closeWizard();
      selectedInspection = null;
      projectPreview = null;
      projectDeploymentResult = null;
      projectExecutionAccepted = false;
      clearTerminalHandoff();
      projectTab = "overview";
    }
    selectedProject = project;
    projectAcknowledgements = [];
    selectedProjectTemplate = null;
    nativePimTemplateAbsent = false;
    activeNav = "projects";
    environmentEditorOpen = false;
    environmentError = "";
    environmentConfigurationState = "idle";
    environmentConfigurationError = "";
    environmentConfigurationBusy = false;
    environmentBusy = false;
    environmentConfigurationDirty = [];
    environmentConfigurationValues = {};
    projectEnvironmentValues = [];
    rawVariableName = "";
    rawVariableValue = "";
    projectLoading = true;
    const pendingWrite = projectEnvironmentWrites.get(project.path);
    projectWaitingForEnvironment = Boolean(pendingWrite);
    if (pendingWrite) {
      await pendingWrite.catch(() => undefined);
      if (!isCurrent()) return;
    }
    projectWaitingForEnvironment = false;
    if (isPimProject(project)) {
      const lookup = await getProjectTemplate(project.path).then(
        (template) => ({ template }),
        () => null
      );
      if (!isCurrent()) return;
      selectedProjectTemplate = lookup?.template ?? null;
      nativePimTemplateAbsent = lookup?.template === null;
      projectLoading = false;
      return;
    }
    const snapshot = await loadProjectWorkspace(project);
    if (!isCurrent()) return;
    selectedProjectTemplate = snapshot.template;
    if (isPimProject(project, snapshot.template)) { projectLoading = false; return; }
    projectState = snapshot.state;
    projectEnvironments = snapshot.environments;
    applyProjectEnvironments(projectEnvironments);
    if (snapshot.currentEnvironment) {
      await loadEnvironmentConfiguration(project.path, snapshot.currentEnvironment);
    }
    if (!isCurrent()) return;
    projectOperationHistory = snapshot.history;
    void restoreTerminalHandoff(project.path, selectedProject?.environment, isCurrent);
    if (snapshot.failedSources > 0) {
      addSystemLog(
        `Could not refresh ${snapshot.failedSources} project data source${snapshot.failedSources === 1 ? "" : "s"}.`,
        "warning"
      );
      outputOpen = true;
    }
    projectLoading = false;
  }

  function refreshSelectedProject() {
    if (selectedProject && !environmentConfigurationBusy && !environmentBusy) void openProjectWorkspace(selectedProject, true);
  }

  async function useReviewedProjectContract() {
    if (!canLeaveProjectEdits()) return;
    const project = selectedProject;
    if (!project || activeOperationId || environmentConfigurationBusy || environmentBusy) return;
    let workspace = projectWorkspaceRequest;
    try {
      await refreshProjectTemplate(project.path);
      if (!isCurrentProject(workspace, project.path)) return;
      projectExecutionAccepted = false;
      projectPreview = null;
      const refresh = openProjectWorkspace(project, true);
      workspace = projectWorkspaceRequest;
      await refresh;
      if (!isCurrentProject(workspace, project.path)) return;
      addSystemLog("Applied the reviewed catalog contract for the same template revision. Review configuration before running template code.", "success");
    } catch (error) {
      if (!isCurrentProject(workspace, project.path)) return;
      addSystemLog(String(error), "error");
      outputOpen = true;
    }
  }

  function applyProjectEnvironments(environments: ProjectEnvironment[]) {
    projectEnvironments = environments;
    const current = environments.find((environment) => environment.isDefault);
    if (!current || !selectedProject) return;
    if (current.name !== selectedProject.environment) clearTerminalHandoff();
    selectedProject = { ...selectedProject, environment: current.name };
    data = {
      ...data,
      projects: data.projects.map((project) =>
        project.path === selectedProject?.path ? { ...project, environment: current.name } : project
      )
    };
  }

  function openEnvironmentEditor() {
    environmentName = "";
    environmentSubscription =
      data.connections.find((connection) => connection.id === "azd")?.subscriptionId ?? "";
    environmentLocation = "";
    environmentError = "";
    environmentEditorOpen = true;
  }

  async function refreshEnvironmentProjectState(projectPath: string, environment: string) {
    const workspace = projectWorkspaceRequest;
    try {
      const state = await getProjectState(projectPath, environment);
      if (!isCurrentProject(workspace, projectPath, environment)) return;
      projectState = state;
    } catch (error) {
      if (!isCurrentProject(workspace, projectPath, environment)) return;
      projectState = null;
      addSystemLog(
        `The environment changed, but azd project state could not be refreshed: ${String(error)}`,
        "warning"
      );
      outputOpen = true;
    }
  }

  async function createEnvironment() {
    if (!canLeaveProjectEdits()) return;
    if (!selectedProject || environmentBusy || environmentConfigurationBusy || !environmentName.trim()) return;
    if (projectEnvironmentWrites.has(selectedProject.path)) return;
    const project = selectedProject;
    const name = environmentName.trim();
    const workspace = ++projectWorkspaceRequest;
    const isCurrent = () => isCurrentProject(workspace, project.path);
    environmentBusy = true;
    environmentError = "";
    const write = createProjectEnvironment(
      project.path, name,
      environmentSubscription.trim() || undefined,
      environmentLocation.trim() || undefined
    );
    projectEnvironmentWrites.set(project.path, write);
    try {
      const environments = await write;
      if (!isCurrent()) return;
      projectPreview = null;
      applyProjectEnvironments(environments);
      addSystemLog(`Created and selected azd environment '${name}'.`, "success");
      environmentEditorOpen = false;
      rawVariableName = "";
      rawVariableValue = "";
      environmentConfigurationState = "loading";
      await refreshEnvironmentProjectState(project.path, name);
      if (!isCurrent()) return;
      await loadEnvironmentConfiguration(project.path, name);
    } catch (error) {
      if (isCurrent()) environmentError = String(error);
    } finally {
      if (projectEnvironmentWrites.get(project.path) === write) projectEnvironmentWrites.delete(project.path);
      if (isCurrent()) environmentBusy = false;
    }
  }

  async function selectEnvironment(environment: ProjectEnvironment) {
    if (!canLeaveProjectEdits()) return;
    if (!selectedProject || environmentBusy || environmentConfigurationBusy || environment.isDefault) return;
    if (projectEnvironmentWrites.has(selectedProject.path)) return;
    const project = selectedProject;
    clearTerminalHandoff();
    const workspace = ++projectWorkspaceRequest;
    const isCurrent = () => isCurrentProject(workspace, project.path);
    environmentBusy = true;
    environmentError = "";
    const write = selectProjectEnvironment(project.path, environment.name);
    projectEnvironmentWrites.set(project.path, write);
    try {
      const environments = await write;
      if (!isCurrent()) return;
      projectPreview = null;
      applyProjectEnvironments(environments);
      addSystemLog(`Selected azd environment '${environment.name}'.`, "success");
      rawVariableName = "";
      rawVariableValue = "";
      environmentConfigurationState = "loading";
      await refreshEnvironmentProjectState(project.path, environment.name);
      if (!isCurrent()) return;
      await loadEnvironmentConfiguration(project.path, environment.name);
      if (isCurrent()) await restoreTerminalHandoff(project.path, environment.name, isCurrent);
    } catch (error) {
      if (isCurrent()) environmentError = String(error);
    } finally {
      if (projectEnvironmentWrites.get(project.path) === write) projectEnvironmentWrites.delete(project.path);
      if (isCurrent()) environmentBusy = false;
    }
  }

  async function runProjectAction(action: ProjectAction) {
    if (!selectedProject || activeOperationId) return;
    const project = { ...selectedProject };
    if (!canLeaveProjectEdits()) return;
    if (action !== "refresh" && selectedProjectTemplate?.entry.manifest?.applicationOwnership?.enabledBy) {
      addSystemLog("The saved application ownership project supports review and local checkpoint adoption.", "warning");
      return;
    }
    if (action !== "refresh" && projectRequiresInteractiveTerminal) {
      projectTab = "overview";
      addSystemLog("This template requires an interactive terminal. Open the project terminal to run azd.", "warning");
      return;
    }
    if (["preview", "up", "provision", "deploy", "down"].includes(action) && !projectContractReady) {
      projectTab = "overview";
      addSystemLog("This registered project needs a saved reviewed template contract before lifecycle actions.", "warning");
      outputOpen = true;
      return;
    }
    if (action !== "refresh" && !projectEnvironmentReady) {
      projectTab = "environments";
      return;
    }
    if (["preview", "up", "provision", "deploy", "down"].includes(action) && !projectExecutionAccepted) {
      addSystemLog("Approve this project's template code execution before running the lifecycle action.", "warning");
      outputOpen = true;
      return;
    }
    if (["preview", "up", "provision", "deploy"].includes(action) && !projectConfigurationReady) {
      projectTab = "environments";
      return;
    }
    if (action === "up" && !projectPreviewReady) {
      addSystemLog("Run a successful infrastructure preview for the current environment before azd up.", "warning");
      outputOpen = true;
      return;
    }
    outputOpen = true;
    operationState = "running";
    if (["preview", "up", "provision", "deploy", "refresh", "down"].includes(action)) {
      projectPreview = null;
    }
    const proofs = projectAcknowledgements;
    const digest = selectedProjectTemplate?.digest;
    const workspace = projectWorkspaceRequest;
    try {
      const operationId = await startProjectOperation(project, action, digest, proofs,
        () => isCurrentProject(workspace, project.path, project.environment) && proofs === projectAcknowledgements && !hasUnsavedProjectEdits && digest === selectedProjectTemplate?.digest);
      if (action === "up" && selectedProject?.path === project.path &&
          selectedProject.environment === project.environment) projectDeploymentResult = null;
      operationProjectPaths.set(operationId, project.path);
      operationEnvironments.set(operationId, project.environment);
      const earlyEvent = [...operationEvents].reverse().find(
        (event) => event.operationId === operationId && event.kind === action
      );
      activeOperationId = operationId;
      activeOperationKind = action;
      if (earlyEvent) handleOperationEvent(earlyEvent, true);
      else if (!data.isNative) simulateOperation(operationId, action);
    } catch (error) {
      operationState = "failed";
      activeOperationKind = null;
      if (isCurrentProject(workspace, project.path, project.environment)) projectAcknowledgements = [];
      addSystemLog(`Could not start azd ${action}: ${String(error)}`, "error");
    }
  }

  function retryProjectOperation(event: OperationEvent) {
    if (event.environmentBinding && event.environmentBinding !== "current") return;
    if (["preview", "provision", "deploy", "refresh", "down"].includes(event.kind)) {
      void runProjectAction(event.kind as Exclude<ProjectAction, "up">);
    }
  }

  function resourceStateLabel(event: OperationEvent) {
    switch (event.outcome?.resourceState) {
      case "changed":
        return "Azure changed";
      case "unchanged":
        return "Azure unchanged";
      case "possiblyModified":
        return "Partial changes possible";
      default:
        return "State unknown";
    }
  }

  function operationEnvironmentLabel(event: OperationEvent): string | null {
    if (event.environmentBinding === "current") return "Current environment";
    if (event.environmentBinding === "other") return "Another environment";
    if (event.environmentBinding === "unbound") return "Environment unknown";
    return null;
  }

  function applyTheme(value: "system" | "dark" | "light") {
    document.documentElement.dataset.theme = value === "system" ? "" : value;
  }

  function setTheme(value: "system" | "dark" | "light") {
    theme = value;
    applyTheme(value);
    void persistAppSettings();
  }

  async function persistAppSettings() {
    try {
      await saveAppSettings({ theme, navigationExpanded });
    } catch (error) {
      addSystemLog(`Could not save application settings: ${String(error)}`, "warning");
    }
  }

  async function previewCatalogSource() {
    catalogSourceError = "";
    catalogPreview = null;
    try {
      catalogPreview = await previewExternalCatalog(catalogSourceUrl.trim());
    } catch (error) {
      catalogSourceError = String(error);
    }
  }

  function openCatalogSource(source?: CatalogSourceSummary) {
    catalogSourceUrl = source?.url ?? "";
    catalogPreview = null;
    catalogSourceError = "";
    catalogSourceOpen = true;
  }

  async function trustCatalogSource() {
    if (!catalogPreview) return;
    catalogSourceError = "";
    const sourceUrl = catalogSourceUrl.trim();
    try {
      const previousSource = data.catalogSources.find((source) => source.url === sourceUrl);
      const acceptedCatalog = await saveCatalogSource(sourceUrl, catalogPreview.reviewToken);
      const removedPrefixes = [
        `external-${acceptedCatalog.id}.`,
        previousSource ? `external-${previousSource.id}.` : ""
      ].filter(Boolean);
      const externalEntries = acceptedCatalog.entries.map((entry) => ({
        ...entry,
        source: "external" as const,
        trusted: true
      }));
      data = {
        ...data,
        catalog: {
          ...data.catalog,
          entries: [
            ...data.catalog.entries.filter(
              (entry) => !removedPrefixes.some((prefix) => entry.id.startsWith(prefix))
            ),
            ...externalEntries
          ]
        },
        catalogSources: [
          ...data.catalogSources.filter(
            (source) => source.url !== sourceUrl && source.id !== acceptedCatalog.id
          ),
          { id: acceptedCatalog.id, label: acceptedCatalog.title, url: sourceUrl }
        ].sort((left, right) => left.label.localeCompare(right.label))
      };
      catalogSourceOpen = false;
      catalogSourceUrl = "";
      catalogPreview = null;
    } catch (error) {
      catalogSourceError = String(error);
    }
  }

  async function removeTrustedCatalog(source: CatalogSourceSummary) {
    try {
      await removeCatalogSource(source.id);
      const prefix = `external-${source.id}.`;
      data = {
        ...data,
        catalog: {
          ...data.catalog,
          entries: data.catalog.entries.filter((entry) => !entry.id.startsWith(prefix))
        },
        catalogSources: data.catalogSources.filter((candidate) => candidate.id !== source.id)
      };
      pendingCatalogRemovalId = null;
    } catch (error) {
      addSystemLog(`Could not remove catalog source: ${String(error)}`, "error");
    }
  }

  async function confirmClearLocalData() {
    if (localDataClearing || preflightStarting || interactivePreparing || operationState === "running") return;
    localDataClearing = true;
    localDataClearError = "";
    try {
      flushDraftSave();
      await draftSaveQueue;
      const cleared = await clearLocalAppData();
      if (cleared) window.location.reload();
      else pendingLocalDataClear = false;
    } catch (error) {
      localDataClearError = error instanceof Error ? error.message : String(error);
    } finally {
      localDataClearing = false;
    }
  }

  const commands = [
    { label: "Browse catalog", action: () => navigate("catalog") },
    { label: "Open projects", action: () => navigate("projects") },
    { label: "Check connections", action: () => { navigate("connections"); void checkConnections(); } },
    { label: "Check tools", action: () => { navigate("tools"); void checkTools(); } },
    { label: "Toggle output", action: toggleOutput },
    { label: "Use dark theme", action: () => setTheme("dark") },
    { label: "Use light theme", action: () => setTheme("light") }
  ];
  let cliTools = $derived(data.tools.filter((tool) => tool.kind === "tool"));
  let queueHead = $derived(data.catalog.entries.find((entry) => !entry.localOnly && catalogPin(entry) === catalogQueue[0]?.pin));
  let workspaceErrors = $derived(workspaceInputErrors(sharedWorkspace));
  let queueBusy = $derived(Boolean(activeOperationId) || preflightStarting || interactivePreparing || terminalOpening);
  let selectedManifest = $derived(selectedEntry?.manifest);
  let selectedPrerequisites = $derived(selectedManifest ? effectiveRequirements(selectedManifest.prerequisites, selectedManifest, wizardValues) : []);
  let requirementValues = $derived(selectedManifest ? requirementEnvironmentValues(selectedManifest, wizardValues) : {});
  let selectedPrerequisiteKey = $derived(JSON.stringify({
    entry: selectedEntry,
    session: wizardSession,
    // Edits may return to the same values, or affect non-controller context
    // (for example a template's cloud choice). Do not retain earlier checks.
    editGeneration: wizardEditGeneration,
    identities: data.connections.filter(connection => selectedManifest &&
      effectiveConnectionRequirements(selectedManifest, wizardValues).some(required => required.id === connection.id))
      .map(({ id, account, azureCloud, tenantId, subscriptionId, state, grantedScopes, wrongActiveAccount }) =>
        ({ id, account, azureCloud, tenantId, subscriptionId, state, grantedScopes: grantedScopes ?? [], wrongActiveAccount: Boolean(wrongActiveAccount) })),
    environment: wizardValues.environmentName,
    tenant: wizardValues.tenantId,
    subscription: wizardValues.subscriptionId,
    location: wizardValues.location,
    resourceGroup: wizardValues.resourceGroup,
    prerequisites: selectedPrerequisites,
    minimumAzdVersion: selectedManifest?.minimumAzdVersion,
    requirementValues
  }));
  let pendingRequiredTools = $derived([
    ...selectedPrerequisites,
    ...(selectedManifest?.minimumAzdVersion && !selectedPrerequisites.some((tool) => tool.id === "azd")
      ? [{
          id: "azd",
          name: "Azure Developer CLI",
          kind: "tool" as const,
          minimumVersion: selectedManifest.minimumAzdVersion,
          required: true,
          installProvider: "manual" as const,
          documentationUrl: "https://learn.microsoft.com/azure/developer/azure-developer-cli/install-azd"
        }]
      : [])
  ].map((required) => ({
    ...required,
    state: "checking",
    canInstall: false
  } as ToolStatus)));
  $effect.pre(() => {
    if (selectedPrerequisiteKey !== prerequisiteEvaluationKey) {
      prerequisiteEvaluationKey = selectedPrerequisiteKey;
      requirementReview = null;
      permissionCheckResults = [];
      evaluatedRequiredTools = pendingRequiredTools.length ? null : [];
      const requestedKey = selectedPrerequisiteKey;
      const request = untrack(() => ++prerequisiteEvaluationRequest);
      if (selectedEntry) {
        void untrack(() => reviewWizardRequirements(selectedEntry!, structuredClone(wizardValues))).then(async (review) => {
          if (prerequisiteEvaluationRequest !== request || prerequisiteEvaluationKey !== requestedKey) return null;
          requirementReview = review;
          return checkRequirementPrerequisites(review.selection, review.snapshot);
        }).then(
          (statuses) => {
            if (prerequisiteEvaluationRequest === request && prerequisiteEvaluationKey === requestedKey && statuses) evaluatedRequiredTools = statuses;
          },
          () => {
            if (prerequisiteEvaluationRequest === request && prerequisiteEvaluationKey === requestedKey) {
              evaluatedRequiredTools = pendingRequiredTools.map(
                (tool) => ({ ...tool, state: "unknown" } as ToolStatus)
              );
            }
          }
        );
      }
    }
  });
  // Non-controller edits and acknowledgement changes also regenerate the plan.
  // Keep its requirement binding even when no new native resolution is needed.
  $effect.pre(() => {
    if (wizardPlan && wizardPlan.requirements !== requirementReview?.snapshot) {
      wizardPlan = { ...wizardPlan, requirements: requirementReview?.snapshot };
    }
  });
  let activePage = $derived(wizardPlan?.pages[activeStep] ?? null);
  let featureReceiptProject = $derived(data.projects.find((project) => project.path === wizardValues.projectPath));
  let preparedWizardProject = $derived(projectPrepared && selectedEntry
    ? data.projects.find((project) =>
        project.path === wizardValues.projectPath &&
        project.templateId === selectedEntry?.id &&
        (project.revision ?? "local") === selectedEntry?.commit)
    : undefined);
  let currentWizardDeployment = $derived(wizardDeployment && selectedEntry &&
    wizardDeployment.session === wizardSession &&
    wizardDeployment.projectPath === String(wizardValues.projectPath || "") &&
    wizardDeployment.environment === String(wizardValues.environmentName || "dev")
      ? wizardDeployment : null);
  let wizardDeploymentState = $derived(currentWizardDeployment?.state ?? "idle");
  let wizardDeploymentEvent = $derived(currentWizardDeployment?.event ?? null);
  let wizardDeploymentProgress = $derived(wizardDeploymentState === "succeeded" ? 100 : wizardDeploymentEvent?.progress ?? 0);
  let sensitiveWizardFields = $derived(sensitiveFieldIds(selectedEntry));
  let selectedProjectConfigurationFields = $derived(selectedProjectTemplate?.entry.manifest?.configuration.groups
      .flatMap((group) => group.fields) ?? []);
  let projectConfigurationWizardValues: WizardValues = $derived({ tenantId: projectEnvironmentValues.find((value) => value.name === "AZURE_TENANT_ID")?.value ?? "", ...Object.fromEntries(
        selectedProjectConfigurationFields.map((field) => [
          field.id,
          (field.type === "boolean" || field.type === "acknowledgement")
            ? environmentConfigurationValues[field.id] === "true"
            : field.type === "multiselect"
              ? (environmentConfigurationValues[field.id] ?? "").split(",").filter(Boolean)
              : environmentConfigurationValues[field.id] ?? ""
        ])
    ) });
  let providerManifest = $derived(selectedEntry ? selectedEntry.manifest : selectedProjectTemplate?.entry.manifest);
  let providerTenant = $derived(String((selectedEntry ? wizardValues : projectConfigurationWizardValues).tenantId ?? "").trim().toLowerCase());
  let providerDeclarations = $derived(acknowledgementFields(providerManifest).flatMap(({field}) =>
    field.acknowledgementProvider ? [field.acknowledgementProvider] : []));
  let providerKeyForContext = $derived(providerDeclarations.length && providerTenant
    ? JSON.stringify([selectedEntry?.id ?? selectedProject?.path, providerTenant, providerDeclarations]) : "");
  $effect.pre(() => {
    const context = providerKeyForContext;
    if (untrack(() => providerContext) !== context) untrack(() => resetProviderContext(context));
  });
  let projectAcknowledgementIssues = $derived(acknowledgementIssues(selectedProjectTemplate?.entry.manifest, projectConfigurationWizardValues, projectAcknowledgements, providerViews));
  let wizardAcknowledgementIssues = $derived(acknowledgementIssues(selectedEntry?.manifest, wizardValues, wizardAcknowledgements, providerViews));
  let visibleProjectConfigurationFields = $derived(selectedProjectTemplate?.entry.manifest?.configuration.groups
        ?.filter((group) => conditionMatches(group.condition, projectConfigurationWizardValues))
        .flatMap((group) => visibleFields(group.fields, projectConfigurationWizardValues)) ?? []);
  let uninitializedAcknowledgementControllers = $derived(environmentConfigurationState === "ready"
    ? acknowledgementControllerFields(selectedProjectTemplate?.entry.manifest).filter((field) => field.default == null &&
        !projectEnvironmentValues.find((value) => value.name === field.environmentVariable)?.isSet)
    : []);
  let missingProjectConfiguration = $derived(environmentConfigurationState === "ready"
      ? visibleProjectConfigurationFields.filter((field) =>
          (field.required || uninitializedAcknowledgementControllers.some((controller) => controller.id === field.id)) &&
          !projectEnvironmentValues.find((value) => value.name === field.environmentVariable)?.isSet
        )
      : []);
  let projectEnvironmentReady = $derived(Boolean(selectedProject?.environment) &&
    !environmentBusy && !environmentConfigurationBusy && !projectLoading);
  let hasUnsavedProjectEdits = $derived(environmentConfigurationDirty.length > 0 ||
    rawVariableName.length > 0 || rawVariableValue.length > 0);
  let projectConfigurationReady = $derived(projectEnvironmentReady &&
    environmentConfigurationState === "ready" && missingProjectConfiguration.length === 0 &&
    !hasUnsavedProjectEdits && projectAcknowledgementIssues.length === 0);
  let projectRequiresInteractiveTerminal = $derived(Boolean(selectedProjectTemplate?.entry.manifest?.requiresInteractiveTerminal));
  let projectContractReady = $derived(Boolean(selectedProjectTemplate));
  $effect.pre(() => {
    if (!hasUnsavedProjectEdits) projectEditsNotice = false;
  });
  let projectPreviewReady = $derived(Boolean(
    projectPreview?.event.state === "succeeded" &&
      selectedProject?.path === projectPreview?.projectPath &&
      selectedProject?.environment === projectPreview?.environment
  ));
  let activeOperationEvent = $derived(activeOperationId
    ? operationEvents.filter((event) => event.operationId === activeOperationId).at(-1) ?? null
    : null);
  let deploymentServices = $derived(projectServices(projectDeploymentResult?.state));
  let workspaceServices = $derived(projectServices(projectState));
  let workspaceResourceCount = $derived(workspaceServices.reduce(
    (count, service) => count + service.resources.length,
    0
  ));
  let workspaceEndpointCount = $derived(workspaceServices.filter((service) => service.endpoint).length);
  let projectOperations = $derived.by(() => {
    const mergedOperations = new Map(
      projectOperationHistory.map((event) => [event.operationId, event])
    );
    for (const event of operationEvents) {
      if (
        event.kind !== "system" &&
        selectedProject?.path === operationProjectPaths.get(event.operationId)
      ) {
        mergedOperations.set(event.operationId, event);
      }
    }
    return [...mergedOperations.values()].sort(
      (left, right) => Date.parse(right.timestamp) - Date.parse(left.timestamp)
    );
  });
  let filteredCatalog = $derived(data.catalog.entries.filter((entry) => {
    const query = catalogQuery.trim().toLowerCase();
    return (
      !query ||
      entry.title.toLowerCase().includes(query) ||
      entry.summary.toLowerCase().includes(query) ||
      entry.tags.some((tag) => tag.toLowerCase().includes(query))
    );
  }));
  let recommendationProfiles = $derived(selectedManifest?.recommendationProfiles ?? []);
  let firstConfigurationPageId = $derived(wizardPlan?.pages.find((page) => page.kind === "configuration")?.id);
  let requiredTools = $derived(evaluatedRequiredTools ?? pendingRequiredTools);
  let requiredConnections =
    $derived((requirementReview?.snapshot.requirements.connections ?? (selectedManifest ? effectiveConnectionRequirements(selectedManifest, wizardValues) : [])).map((required) => {
      const status = data.connections.find((connection) => connection.id === required.id);
      return status
        ? { ...status, ...required }
        : ({ ...required, state: "unknown" } as ConnectionStatus);
    }) ?? []);
  let requiredToolsReady = $derived(Boolean(requirementReview) && requiredTools
    .filter((tool) => tool.required)
    .every((tool) => tool.state === "ready"));
  let regionalRetryBlocked = $derived(Boolean(
    regionalFailureReport &&
    String(wizardValues.subscriptionId || "").trim().toLowerCase() === regionalFailureReport.subscriptionId.trim().toLowerCase() &&
    String(wizardValues.location || "").trim().toLowerCase() === regionalFailureReport.location.trim().toLowerCase()
  ));
  let requiredConnectionsReady = $derived(requiredConnections
    .filter((connection) => connection.required)
    .every(connectionMeetsRequirements));
  let selectedPlatformSupported =
    $derived(!selectedEntry || selectedEntry.platforms.includes(data.platform));
  let requiresInteractiveTerminal = $derived(Boolean(
      selectedEntry?.manifest?.requiresInteractiveTerminal || selectedInspection?.interactiveHooks
    ));
  let connectedConnectionCount = $derived(data.connections.filter((connection) => connection.state === "connected").length);
  let tenantMismatch =
    $derived(new Set(
      data.connections
        .filter((connection) => connection.state === "connected" && connection.tenantId)
        .map((connection) => connection.tenantId?.toLowerCase())
    ).size > 1);
  let requiredTenantMismatch =
    $derived(new Set(
      requiredConnections
        .filter(
          (connection) => connection.required && connection.state === "connected" && connection.tenantId
        )
        .map((connection) => connection.tenantId?.toLowerCase())
    ).size > 1);
  let connectionTarget =
    $derived(wizardValues.tenantId && wizardValues.subscriptionId
      ? ({
          tenantId: String(wizardValues.tenantId),
          subscriptionId: String(wizardValues.subscriptionId)
        } satisfies ConnectionTarget)
      : null);
  $effect.pre(() => {
    const key = selectedEntry && connectionTarget
      ? `${wizardSession}:${connectionTarget.tenantId}:${connectionTarget.subscriptionId}` : "";
    if (key !== checkedConnectionTargetKey) {
      checkedConnectionTargetKey = key;
      connectionCheckRequest += 1;
      verifiedConnectionTargetKey = "";
      if (key && connectionTarget) untrack(() => { void refreshTargetConnections(connectionTarget!); });
    }
  });
  let selectedTenantMismatch = $derived(Boolean(
    connectionTarget &&
      requiredConnections
        .filter((connection) => connection.required)
        .some((connection) => hasKnownTargetMismatch(connection, connectionTarget!))
  ));
  let requiredConnectionsMatchTarget = $derived(Boolean(
    connectionTarget && verifiedConnectionTargetKey === checkedConnectionTargetKey && requiredConnections
      .filter((connection) => connection.required)
      .every((connection) => connectionMeetsTarget(connection, connectionTarget!))
  ));
  let stepBlockingReason = $derived.by(() => {
    const page = activePage;
    if (!page) {
      return "Choose a template to continue.";
    } else if (page.kind === "source") {
      return (wizardValues.sourceMode === "localTemplate" || wizardValues.sourceMode === "github") && !wizardValues.sourcePath
          ? "Choose the template folder or repository to continue."
          : !wizardValues.projectPath ? "Choose a project destination to continue." : "";
    } else if (page.kind === "environment") {
      return !wizardValues.environmentName ? "Enter an environment name to continue."
        : !wizardValues.tenantId ? "Choose an Azure tenant to continue."
        : !wizardValues.subscriptionId ? "Choose an Azure subscription to continue."
        : !wizardValues.location ? "Choose an Azure region to continue."
        : isCliPilot(selectedEntry) && !wizardValues.resourceGroup ? "Enter a dedicated deployment resource group."
        : !requiredConnectionsMatchTarget ? connectionBlockingGuidance(requiredConnections, connectionTarget) : "";
    } else if (page.kind === "overview") {
      return !selectedPlatformSupported ? "This template does not support the current operating system. Choose a compatible template."
        : !(selectedEntry?.trusted || sourceTrustAccepted) ? "Review the source and approve its use to continue." : "";
    } else if (page.kind === "prerequisites") {
      return requiredToolsReady ? "" : toolBlockingGuidance(requiredTools);
    } else if (page.kind === "connections") {
      return requiredTenantMismatch ? "Reconnect the required accounts to the same Azure tenant."
        : !requiredConnectionsReady ? connectionBlockingGuidance(requiredConnections) : "";
    } else if (page.kind === "configuration") {
      return page.blockingIssues[0] ?? (isCliPilot(selectedEntry) ? cliPilotWorkspaceError(wizardValues)
        : usesNotificationWorkspace(selectedEntry) ? notificationWorkspaceError(wizardValues) : "");
    } else if (page.kind === "preflight") {
      if (isCliPilot(selectedEntry)) return "Prepare the local project and follow the CLI handoff.";
      return preflightRan ? "" : requiresInteractiveTerminal
        ? "Use Prepare and open terminal to complete this template's interactive deployment."
        : "Run checks and preview successfully before continuing.";
    } else if (page.kind === "review") {
      return wizardAcknowledgementIssues[0] ?? (hookExecutionAccepted ? "" : "Review your choices and approve template code execution to continue.");
    }
    return "";
  });
  let activeStepReady = $derived(stepBlockingReason === "");
</script>

<svelte:head>
  <title>{selectedEntry ? `${selectedEntry.title} — ` : ""}Azure Deployment Studio</title>
</svelte:head>

{#if nativeRuntime && loading}
  <main class="bootstrap-failure" role="status" aria-label="Starting Azure Deployment Studio" aria-busy="true">
    <div class="bootstrap-failure-card">
      <span class="brand-mark"><Icon name="cloud" size={22} /></span>
      <h1>Starting Azure Deployment Studio</h1>
      <p>Loading your projects, installed tools, and account status…</p>
      <span class="spinner" aria-hidden="true"></span>
    </div>
  </main>
{:else if bootstrapFailure}
  <main class="bootstrap-failure" role="alert">
    <div class="bootstrap-failure-card">
      <span class="brand-mark"><Icon name="warning" size={22} /></span>
      <span class="eyebrow">NATIVE BACKEND UNAVAILABLE</span>
      <h1>Azure Deployment Studio could not start safely</h1>
      <p>The application has disabled project, authentication, and deployment actions instead of using preview data.</p>
      <pre>{bootstrapFailure}</pre>
      <p class="bootstrap-failure-guidance">Close the application, review the local installation and application-data permissions, then start it again.</p>
    </div>
  </main>
{:else}
<div
  class={["app-shell", { "output-open": outputOpen, "output-maximized": outputMaximized, "nav-collapsed": !navigationExpanded }]}
  style={`--output-height: ${outputHeight}px`}
>
  <header class="titlebar">
    <div class="brand-button">
      <span class="brand-mark"><Icon name="cloud" size={17} /></span>
      <span>Azure Deployment Studio</span>
    </div>
    <button class="command-trigger" aria-label="Search projects, templates, and commands" onclick={() => (commandPaletteOpen = true)}>
      <Icon name="search" size={14} />
      <span>Search projects, templates, and commands</span>
      <kbd>Ctrl P</kbd>
    </button>
    <div class="window-context">
      {#if loading}<span class="spinner small"></span>{/if}
      <StatusPill tone={data.isNative ? "success" : "neutral"} label={data.isNative ? "Native" : "Preview"} />
    </div>
  </header>

  <AppSidebar
    {selectedEntry}
    {wizardPlan}
    bind:activeStep
    {navigation}
    {activeNav}
    expanded={navigationExpanded}
    {connectedConnectionCount}
    projectCount={data.projects.length}
    azdVersion={data.tools.find((tool) => tool.id === "azd")?.installedVersion ?? "not found"}
    appVersion={data.appVersion}
    onNavigate={navigate}
    onCloseDeployment={closeWizard}
    onToggle={toggleNavigation}
  />

  <main class="workspace">
    {#if terminalLaunch}
      <TerminalHandoff handoff={terminalLaunch} busy={terminalOpening || Boolean(activeOperationId)}
        canRetry={!terminalLaunch.action && (!selectedEntry || wizardValues.sourceMode !== "existingProject")}
        onCopy={copyText} onRetry={retryTerminalHandoff}
        onDismiss={clearTerminalHandoff} />
    {/if}
    {#if selectedEntry && wizardPlan && activePage}
      <section class="wizard-page">
        <div class="wizard-header">
          <div>
            <div class="eyebrow">STEP {activeStep + 1} OF {wizardPlan.pages.length}</div>
            <h1>{activePage.title}</h1>
            <p>{activePage.description}</p>
          </div>
          <StatusPill tone={selectedEntry.trusted ? "success" : "warning"} label={selectedEntry.source === "bundled" ? "Included with app" : selectedEntry.trusted ? "Reviewed snapshot" : "Review required"} />
        </div>

        <div class="wizard-content">
          {#if preparedWizardProject}
            <ProjectComponentProvenance project={preparedWizardProject} />
          {:else if selectedInspection?.sourceBinding &&
            ((wizardValues.sourceMode === "existingProject" && wizardValues.projectPath === selectedInspectionPath) ||
              (wizardValues.sourceMode === "localTemplate" && wizardValues.sourcePath === selectedInspectionPath))}
            <ProjectComponentProvenance template={selectedInspection.sourceBinding} />
          {:else if !projectPrepared && wizardValues.sourceMode === "catalog"}
            <CatalogComponentPins entry={selectedEntry} />
          {/if}
          {#if draftNotice}
            <div class={["callout draft-notice", { warning: draftNotice.kind !== "restored", info: draftNotice.kind === "restored" }]} role="status" aria-label="Saved wizard choices">
              <div><strong>Saved choices</strong><p>{draftNotice.message}</p></div>
              {#if draftNotice.kind === "saveError"}<button class="secondary" onclick={() => { scheduleDraftSave(); flushDraftSave(); }}>Retry saving</button>{/if}
              <button class="text-button" onclick={() => (draftNotice = null)}>Dismiss</button>
            </div>
          {/if}
          {#if removedValueWarning.length}
            <div class="callout warning">
              <Icon name="warning" size={18} />
              <div>
                <strong>The wizard changed</strong>
                <p>{removedValueWarning.length} value(s) belong to pages that are no longer active. They are preserved unless you finish this deployment.</p>
              </div>
              <button onclick={() => (removedValueWarning = [])}>Dismiss</button>
            </div>
          {/if}

          {#if activePage.kind === "source"}
            {#if pinnedRelease}
              <p>GitHub release commit <code>{pinnedRelease.revision}</code></p>
            {:else if !queuedPin}
              <div class="source-grid">
                <button
                  class={["choice-card", { active: wizardValues.sourceMode === "catalog" || wizardValues.sourceMode === "externalCatalog" }]}
                  aria-pressed={wizardValues.sourceMode === "catalog" || wizardValues.sourceMode === "externalCatalog"}
                  disabled={selectedEntry.source === "local" && !reviewedCatalogFallback}
                  title={selectedEntry.source === "local" && !reviewedCatalogFallback ? "Open a reviewed catalog template first to return to its pinned source." : undefined}
                  onclick={() => setWizardValue("sourceMode", selectedEntry?.source === "external" ? "externalCatalog" : "catalog")}
                >
                  <Icon name="catalog" size={24} />
                  <strong>Reviewed catalog</strong>
                  <span>Use the pinned, reviewed template selected from the catalog.</span>
                </button>
                <button
                  class={["choice-card", { active: wizardValues.sourceMode === "existingProject" }]}
                  aria-pressed={wizardValues.sourceMode === "existingProject"}
                  onclick={() => setWizardValue("sourceMode", "existingProject")}
                >
                  <Icon name="folder" size={24} />
                  <strong>Open existing project</strong>
                  <span>Work with a local folder containing an azure.yaml file.</span>
                </button>
                <button
                  class={["choice-card", { active: wizardValues.sourceMode === "localTemplate" }]}
                  aria-pressed={wizardValues.sourceMode === "localTemplate"}
                  onclick={() => setWizardValue("sourceMode", "localTemplate")}
                >
                  <Icon name="copy" size={24} />
                  <strong>Copy local template</strong>
                  <span>Create a new project without changing the source folder.</span>
                </button>
                <button
                  class={["choice-card", { active: wizardValues.sourceMode === "github" }]}
                  aria-pressed={wizardValues.sourceMode === "github"}
                  onclick={() => setWizardValue("sourceMode", "github")}
                >
                  <Icon name="github" size={24} />
                  <strong>GitHub repository</strong>
                  <span>Resolve the current revision, review it, and pin it before use.</span>
                </button>
              </div>
            {/if}
            {#if !pinnedRelease && wizardValues.sourceMode !== "catalog" && wizardValues.sourceMode !== "externalCatalog"}
              <label class="field full">
                <span>{wizardValues.sourceMode === "github" ? "Repository URL" : "Folder"}</span>
                <div class="input-action">
                  <input
                    value={String(wizardValues.sourceMode === "existingProject" ? wizardValues.projectPath ?? "" : wizardValues.sourcePath ?? "")}
                    oninput={(event) => setWizardValue(wizardValues.sourceMode === "existingProject" ? "projectPath" : "sourcePath", event.currentTarget.value)}
                    placeholder={wizardValues.sourceMode === "github" ? "https://github.com/owner/repository" : "Choose a folder"}
                    required
                  />
                  {#if wizardValues.sourceMode !== "github"}
                    <button class="secondary" onclick={wizardValues.sourceMode === "existingProject" ? selectLocalFolder : selectSourceFolder}><Icon name="folder" size={15} /> Browse</button>
                  {/if}
                </div>
              </label>
              {#if wizardValues.sourceMode === "localTemplate"}
                <label class="field full">
                  <span>New project destination</span>
                  <div class="input-action">
                    <input
                      value={String(wizardValues.projectPath ?? "")}
                      oninput={(event) => setWizardValue("projectPath", event.currentTarget.value)}
                      placeholder="Choose an empty destination folder"
                      required
                    />
                    <button class="secondary" onclick={selectLocalFolder}><Icon name="folder" size={15} /> Browse</button>
                  </div>
                </label>
              {/if}
            {:else}
              <label class="field full">
                <span>New project destination <em>Required</em></span>
                <div class="input-action">
                  <input
                    value={String(wizardValues.projectPath ?? "")}
                    oninput={(event) => setWizardValue("projectPath", event.currentTarget.value)}
                    placeholder="Choose an empty destination folder"
                    required
                  />
                  <button class="secondary" onclick={selectLocalFolder}><Icon name="folder" size={15} /> Browse</button>
                </div>
              </label>
            {/if}
          {:else if activePage.kind === "overview"}
            <div class="overview-card">
              <div class="overview-icon">{selectedEntry.title.slice(0, 2).toUpperCase()}</div>
              <div class="overview-main">
                <div class="row">
                  <h2>{selectedEntry.title}</h2>
                  <StatusPill tone={selectedEntry.commit === "local" ? "warning" : "success"} label={selectedEntry.commit === "local" ? "Mutable local source" : "Pinned revision"} />
                </div>
                <p>{selectedEntry.description}</p>
                <dl class="metadata">
                  <div><dt>Repository</dt><dd>{selectedEntry.repository}</dd></div>
                  <div><dt>Commit</dt><dd><code>{selectedEntry.commit}</code></dd></div>
                  {#if selectedEntry.subdirectory}<div><dt>Template path</dt><dd>{selectedEntry.subdirectory}</dd></div>{/if}
                  <div><dt>Platforms</dt><dd>{selectedEntry.platforms.join(", ")}</dd></div>
                  <div>
                    <dt>Manifest</dt>
                    <dd>{selectedInspection?.manifestSource === "inferred" ? "Inferred from azure.yaml" : selectedInspection?.manifestSource === "embedded" ? "Embedded template metadata" : "Catalog-reviewed metadata"}</dd>
                  </div>
                </dl>
                <div class="tag-row">{#each selectedEntry.tags as tag}<span class="tag">{tag}</span>{/each}</div>
              </div>
            </div>
            {#if !selectedEntry.trusted}
              <label class="toggle-line card">
                <input
                  type="checkbox"
                  checked={sourceTrustAccepted}
                  onchange={(event) => (sourceTrustAccepted = event.currentTarget.checked)}
                />
                <span>
                  <strong>I reviewed this source and approve its use</strong>
                  <small>I understand that azd may execute code and hooks from this local folder or pinned repository revision.</small>
                </span>
              </label>
            {/if}
            {#if selectedEntry.commit === "local"}
              <div class="callout warning">
                <Icon name="warning" size={18} />
                <div><strong>Local source can change</strong><p>The app inspected this folder, but local files can change before execution. Review changes and approve again after selecting a different source.</p></div>
              </div>
            {:else}
              <div class="callout info">
                <Icon name="check" size={18} />
                <div><strong>Source integrity</strong><p>Preparation starts from this exact commit. You can edit the prepared project afterward.</p>{#if wizardValues.sourceMode === "externalCatalog"}<p>Before preparation, the gallery's deployment settings must match those embedded in this template revision.</p>{/if}</div>
              </div>
            {/if}
            {#if requiresInteractiveTerminal}
              <div class="callout warning interactive-hook-warning">
                <Icon name="warning" size={18} />
                <div><strong>Interactive terminal required</strong><p>Finish the guided configuration and permission checks, then prepare the project and open a terminal for interactive prompts.</p></div>
                {#if wizardValues.sourceMode === "existingProject"}
                  <button class="secondary" disabled={terminalOpening || interactivePreparing} onclick={openExistingProjectTerminal}><Icon name="terminal" size={14} /> Open external terminal</button>
                {/if}
              </div>
            {/if}
          {:else if activePage.kind === "prerequisites"}
            <div class="section-toolbar">
              <div><h2>Required for this template</h2><p>Only tools for your current choices are listed. Optional tools and newer available versions do not block continuing. Checks are read-only until you approve an installation.</p></div>
              <button class="secondary" onclick={checkTools}><Icon name="refresh" size={15} /> Check again</button>
            </div>
            <div class="data-list">
              {#each requiredTools as tool}
                {const readiness = $derived(toolReadiness(tool, selectedManifest))}
                <div class="data-row">
                  <div class={`state-icon ${tool.state}`}>
                    {#if tool.state === "ready"}<Icon name="check" size={16} />{:else}<Icon name="tools" size={16} />{/if}
                  </div>
                  <div class="data-primary">
                    <strong>{tool.name}</strong>
                    <span>{readiness.why}</span>
                    <span>{readiness.detected} · {tool.required ? "Required" : "Optional"}{tool.updateAvailable && tool.latestVersion ? ` · Latest ${tool.latestVersion} (optional update)` : ""}</span>
                    <small>{tool.executablePath ?? "No executable path detected"}</small>
                    <span>Next: {readiness.action}</span>
                  </div>
                  <StatusPill tone={tool.state === "ready" ? "success" : tool.required && tool.state === "missing" ? "warning" : "neutral"} label={!tool.required ? `optional · ${tool.state}` : tool.state} />
                  {#if tool.updateAvailable && tool.installCommand}
                    <button class="secondary" onclick={() => copyText(tool.installCommand!)}>Copy update preview</button>
                  {:else if tool.state !== "ready"}
                    {#if tool.canInstall}
                      <button class="secondary" onclick={() => requestToolInstall(tool)}>Review install</button>
                    {:else}
                      <button class="secondary" disabled={!tool.documentationUrl} onclick={() => openProjectUrl(tool.documentationUrl)}>View instructions</button>
                    {/if}
                  {/if}
                  {#if tool.installCommand && !tool.updateAvailable}
                    <button class="icon-button" title="Copy install command" onclick={() => copyText(tool.installCommand!)}><Icon name="copy" size={15} /></button>
                  {/if}
                </div>
              {/each}
            </div>
          {:else if activePage.kind === "connections"}
            {#if requiredConnections.some((connection) => connection.id === "graphPowerShell")}
              <section class="card" aria-label="Owned Graph session">
                <h3>Graph session identity</h3>
                <p>Sign-in and registered Graph reads share one owned PowerShell process. Separate template hooks cannot use this evidence.</p>
                <label>Expected Graph account<input value={graphExpectedAccount} oninput={(event) => { graphExpectedAccount = event.currentTarget.value; invalidateGraphSession(); }} autocomplete="off" /></label>
                <label>Graph tenant ID<input value={String(wizardValues.tenantId ?? "")} oninput={(event) => setWizardValue("tenantId", event.currentTarget.value)} autocomplete="off" /></label>
                <button class="secondary" disabled={graphSessionOpening} onclick={invalidateGraphSession}>Dispose Graph session</button>
                {#if graphSessionOpening}<button class="secondary" onclick={invalidateGraphSession}>Cancel Graph sign-in</button>{/if}
              </section>
            {/if}
            <div class="section-toolbar">
              <div><h2>Template connections</h2><p>Each tool keeps its own credentials. A connected operator account still needs a check for the selected tenant and subscription. These checks do not prove permission to grant the deployed identity its roles. Review those grants in configuration.</p></div>
              <button class="primary" onclick={connectRequired}><Icon name="connections" size={15} /> Connect required</button>
            </div>
            <p>Selected target: tenant <code>{connectionTarget?.tenantId ?? "not selected"}</code> · subscription <code>{connectionTarget?.subscriptionId ?? "not selected"}</code>. Choose the target on Configure environment, then check these accounts again.</p>
            <button class="secondary compact" onclick={checkConnections}>Check accounts again</button>
            {#if requiredTenantMismatch}
              <div class="callout warning">
                <Icon name="warning" size={18} />
                <div><strong>Connected tenants do not match</strong><p>Reconnect the affected tools to the same target tenant before deploying.</p></div>
              </div>
            {/if}
            <div class="data-list">
              {#each requiredConnections as connection}
                {const missingScopes = $derived(missingRequestedScopes(connection))}
                {const assessment = $derived(connectionTargetAssessment(connection, connectionTarget, verifiedConnectionTargetKey === checkedConnectionTargetKey && Boolean(checkedConnectionTargetKey)))}
                <div class="data-row connection-row">
                  <div class={`state-icon ${connection.state}`}>
                    <Icon name="connections" size={16} />
                  </div>
                  <div class="data-primary">
                    <strong>{connection.name}</strong>
                    <span>{connection.reason}</span>
                    <small>{connection.required ? "Required" : "Optional; does not block continuing"} · Detected account: {connection.account ?? "Unknown"} · {connection.state}</small>
                    {#if connection.azureCloud}<small>Provider cloud: {connection.azureCloud}</small>{/if}
                    <small>Detected tenant: {connection.tenantId ?? "unknown"} · subscription: {connection.subscriptionId ?? "unknown"}{connection.subscriptionName ? ` (${connection.subscriptionName})` : ""}</small>
                    {#if connection.required}<small>Target check: {assessment.label} · {assessment.action}</small>{/if}
                    {#if connection.expiresOn}<small>Expires <time datetime={connection.expiresOn}>{new Date(connection.expiresOn).toLocaleString()}</time></small>{/if}
                    {#if connection.id === "graphPowerShell" && connection.scopes?.length}
                      <small>Requested scopes: {connection.scopes.join(", ")}</small>
                      <small>Reducing requested scopes does not revoke consent already granted to this account.</small>
                      <small>Granted scopes: {connection.grantedScopes?.length ? connection.grantedScopes.join(", ") : "None detected"}</small>
                    {/if}
                    {#if missingScopes.length}<small class="scope-warning">Missing scopes: {missingScopes.join(", ")}</small>{/if}
                    {#if connection.id === "azureCli" || connection.id === "azPowerShell"}
                      <VisibleProfiles providerId={connection.id} contextKey={`${connection.account}:${connection.tenantId}:${connection.subscriptionId}:${connection.state}`} />
                    {/if}
                  </div>
                  <StatusPill
                    tone={!connection.required ? "neutral" : assessment.label.startsWith("Verified for ") ? "success" : "warning"}
                    label={connection.required ? assessment.label : "optional"}
                  />
                  <button class="secondary" onclick={() => connect(connection, connectionTarget ?? undefined)}>
                    {connection.state === "connected" ? (missingScopes.length ? "Update scopes" : "Reconnect") : "Connect"}
                  </button>
                </div>
              {/each}
            </div>
          {:else if activePage.kind === "environment"}
            <div class="section-toolbar">
              <div><h2>Azure environment</h2><p>Choose from the subscriptions available to the signed-in Azure CLI account.</p></div>
              <div class="scope-actions">
                <button
                  class="secondary"
                  disabled={azureDiscoveryLoading}
                  onclick={() => {
                    manualAzureScope = false;
                    void loadAzureDiscovery(undefined, true);
                  }}
                ><Icon name="refresh" size={15} /> Refresh</button>
                <button class="text-button" onclick={toggleManualAzureScope}>
                  {manualAzureScope ? "Use Azure CLI discovery" : "Enter IDs manually"}
                </button>
              </div>
            </div>
            {#if azureDiscoveryLoading}
              <div class="project-loading"><span class="spinner large"></span><span>Loading Azure subscriptions and deployment locations…</span></div>
            {/if}
            {#if azureDiscoveryError}
              <div class="callout warning">
                <Icon name="warning" size={18} />
                <div><strong>Azure CLI discovery is unavailable</strong><p>{azureDiscoveryError} You can still enter the tenant and subscription IDs manually.</p></div>
              </div>
            {/if}
            {#if selectedTenantMismatch}
              <div class="callout warning">
                <Icon name="warning" size={18} />
                <div><strong>Selected target does not match</strong><p>Reconnect the required tools to the selected tenant and subscription, or choose their connected target.</p></div>
                <button class="secondary" onclick={connectRequired}>Reconnect required tools</button>
              </div>
            {/if}
            <div class="form-grid">
              <label class="field">
                <span>Environment name <em>Required</em></span>
                <input value={String(wizardValues.environmentName ?? "")} oninput={(e) => setWizardValue("environmentName", e.currentTarget.value)} placeholder="dev" required maxlength="64" pattern={environmentNamePattern} />
                <small>Stored by azd under the project’s .azure folder.</small>
              </label>
              {#if manualAzureScope || !azureDiscovery}
                <label class="field">
                  <span>Tenant</span>
                  <input value={String(wizardValues.tenantId ?? "")} oninput={(e) => setWizardValue("tenantId", e.currentTarget.value)} placeholder="Tenant ID" />
                </label>
                <label class="field full">
                  <span>Subscription <em>Required</em></span>
                  <input value={String(wizardValues.subscriptionId ?? "")} oninput={(e) => setWizardValue("subscriptionId", e.currentTarget.value)} placeholder="Subscription ID" required />
                  <small>Manual entry remains available when Azure CLI is not installed or signed in.</small>
                </label>
              {:else}
                <label class="field">
                  <span>Tenant</span>
                  <select value={String(wizardValues.tenantId ?? "")} onchange={(e) => selectAzureTenant(e.currentTarget.value)}>
                    {#each azureDiscovery.tenants as tenant}
                      <option value={tenant.tenantId}>{tenant.displayName ?? tenant.defaultDomain ?? tenant.tenantId}</option>
                    {/each}
                  </select>
                </label>
                <label class="field full">
                  <span>Subscription <em>Required</em></span>
                  <select value={String(wizardValues.subscriptionId ?? "")} onchange={(e) => selectAzureSubscription(e.currentTarget.value)} required>
                    {#each azureDiscovery.subscriptions.filter((subscription) => subscription.tenantId.toLowerCase() === String(wizardValues.tenantId).toLowerCase()) as subscription}
                      <option value={subscription.id}>{subscription.name}{subscription.isDefault ? " (current)" : ""}</option>
                    {/each}
                  </select>
                  <small>{wizardValues.subscriptionId}</small>
                </label>
              {/if}
              <label class="field">
                <span>Azure region <em>Required</em></span>
                <select value={String(wizardValues.location ?? "")} onchange={(e) => setWizardValue("location", e.currentTarget.value)} required>
                  {#if !manualAzureScope && azureDiscovery?.locations.length}
                    {#each azureDiscovery.locations as location}
                      <option value={location.name}>{location.regionalDisplayName ?? location.displayName}</option>
                    {/each}
                  {:else}
                    <option value="westus">West US</option>
                    <option value="westus2">West US 2</option>
                    <option value="eastus">East US</option>
                    <option value="centralus">Central US</option>
                    <option value="westeurope">West Europe</option>
                  {/if}
                </select>
                <small>Readiness checks do not query Automation Account quota. Confirm regional capacity separately before deploying.</small>
              </label>
              <label class="field">
                <span>Resource group</span>
                {#if usesNotificationWorkspace(selectedEntry)}
                  <input value={`rg-${wizardValues.environmentName || "dev"}`} readonly />
                  <small>The template names the resource group from the environment. Use a separate environment for each solution.</small>
                {:else}
                  <input list="azure-resource-groups" value={String(wizardValues.resourceGroup ?? "")} oninput={(e) => setWizardValue("resourceGroup", e.currentTarget.value)} placeholder={isCliPilot(selectedEntry) ? "Dedicated deployment group" : "Created from environment name"} />
                  <small>{isCliPilot(selectedEntry) ? "Use a separate group for each pilot. Keep the shared workspace in its own group." : "Choose an existing group or enter a new name."}</small>
                {/if}
              </label>
            </div>
            {#if regionalFailureReport}
              <section class="regional-attempt" aria-label="Regional deployment recovery status">
                <h3>{regionalFailureReport.classification === "quota-reported" ? "Previous quota rejection" : "Previous quota result unconfirmed"}</h3>
                <p>Previous target: {azureLocationLabel(regionalFailureReport.location)} ({regionalFailureReport.location}) · environment {regionalFailureReport.environment} · subscription {regionalFailureReport.subscriptionId || "not recorded"}</p>
                {#if regionalFailureReport.classification === "quota-reported"}
                  <p>{regionalFailureReport.azureCode ? `The operator-entered Azure error code ${regionalFailureReport.azureCode} reports a quota limit.` : "The operator-entered Azure detail explicitly reports an Automation Account regional quota limit."} The app has not checked live quota.</p>
                {:else}
                  <p>No recognized quota code was provided. Quota exhaustion remains unconfirmed; this app cannot query regional capacity.</p>
                {/if}
                {#if regionalRetryBlocked}
                  <p>Choose a different subscription or region before creating another terminal handoff for this project.</p>
                {:else}
                  <p>This report is historical evidence for the previous target. Current target: subscription {wizardValues.subscriptionId || "not selected"}, {azureLocationLabel(String(wizardValues.location || ""))}. Continue through readiness to refresh checks for this target; quota is still not checked.</p>
                {/if}
              </section>
            {/if}
            <datalist id="azure-resource-groups">
              {#each azureDiscovery?.resourceGroups ?? [] as group}<option value={group.name}>{group.location}</option>{/each}
            </datalist>
          {:else if activePage.kind === "configuration" && activePage.group}
            {#if activePage.id === firstConfigurationPageId && recommendationProfiles.length > 0}
              <section class="recommendation-profiles" aria-label="Recommended configurations">
                <div class="section-toolbar">
                  <div><h2>Recommended starting points</h2><p>Template author suggestions that set only the listed configuration fields.</p></div>
                </div>
                <div class="recommendation-profile-grid">
                  {#each recommendationProfiles as profile}
                    <article class="recommendation-profile">
                      <div>
                        <h3>{profile.title}</h3>
                        <p>{profile.description}</p>
                      </div>
                      <button class="secondary" onclick={() => applyRecommendationProfile(profile)}>Apply {profile.title}</button>
                    </article>
                  {/each}
                </div>
              </section>
            {/if}
              <div class="form-grid">
                {#each activePage.group.fields as field}
                  <ConfigurationFieldControl
                    {field}
                    value={field.acknowledgementProvider ? wizardAcknowledgements.some((proof) => proof.fieldId === field.id) && wizardValues[field.id] === true : wizardValues[field.id]}
                    acknowledgementAvailable={field.type !== "acknowledgement" || canAcknowledge(selectedEntry.manifest, field.id, wizardValues, providerViews)}
                    providerCount={field.acknowledgementProvider ? providerViews[providerKey(field.acknowledgementProvider)]?.ids.length : undefined}
                    onProviderRefresh={refreshProviderViews}
                    lookupTarget={connectionTarget}
                    onChange={(value) => setWizardValue(field.id, value ?? "")}
                  />
                  {#if field.type === "boolean" && !field.sensitive && !field.condition && !activePage.group.condition}
                    <OptionalFeatureAdvisory {field} enabled={(wizardValues[field.id] ?? field.default) === true}
                      review={requirementReview} receiptProjectPath={featureReceiptProject?.path}
                      contextKey={JSON.stringify([selectedPrerequisiteKey, featureReceiptProject?.lastOperation])} />
                  {/if}
                {/each}
            </div>
            {#if activePage.blockingIssues.length}
              <div class="validation-list">
                {#each activePage.blockingIssues as issue}<span><Icon name="warning" size={14} /> {issue}</span>{/each}
              </div>
            {/if}
          {:else if activePage.kind === "preflight"}
            <div class={["preflight-hero", { complete: preflightRan }]}>
              <div class="preflight-ring">
                {#if preflightRan}<Icon name="check" size={34} />{:else}<Icon name="cloud" size={34} />{/if}
              </div>
              <h2>{selectedEntry.id === "pim-application-adoption" ? "Prepare application review" : isCliPilot(selectedEntry) ? "Prepare for standard CLI" : requiresInteractiveTerminal ? "Prepare for interactive terminal" : preflightRan ? "Preview completed" : "Run checks and template preview"}</h2>
              <p>{selectedEntry.id === "pim-application-adoption" ? "Prepare the local review project, then enable review in its saved environment." : isCliPilot(selectedEntry) ? "Save the reviewed project and workspace settings locally. Run the standard CLI yourself after reviewing the handoff." : requiresInteractiveTerminal ? "Permission checks remain read-only. Prepare the approved project, then finish its prompts in an external terminal." : preflightRan ? "Manifest, tools, connections, environment inputs, and infrastructure preview completed. Review Output for hook-driven changes." : "Permission checks are read-only. Project initialization and azd preview can execute pinned template hooks that modify local or cloud state."}</p>
              {#if requiresInteractiveTerminal}
                <button class="primary large" disabled={wizardAcknowledgementIssues.length > 0 || terminalOpening || interactivePreparing || permissionChecksRunning || Boolean(activeOperationId) || regionalRetryBlocked} onclick={prepareAndOpenInteractiveTerminal}><Icon name="terminal" size={16} /> {interactivePreparing ? "Preparing…" : isCliPilot(selectedEntry) ? "Prepare project for CLI" : "Prepare and open terminal"}</button>
              {:else}
                <button class="primary large" onclick={runPreflight} disabled={wizardAcknowledgementIssues.length > 0 || preflightStarting || operationState === "running" || Boolean(activeOperationId)}><Icon name="play" size={16} /> {permissionChecksRunning ? "Checking access…" : selectedEntry.id === "pim-application-adoption" ? "Prepare and open review" : preflightRan ? "Run again" : "Run checks and preview"}</button>
              {/if}
            </div>
            <div class="check-grid">
              {#each (requiresInteractiveTerminal ? ["Pinned source revision", "Platform compatibility", "Required tools", "Account alignment", "Environment inputs", "Registered permissions", isCliPilot(selectedEntry) ? "Local CLI handoff" : "Interactive terminal handoff"] : ["Pinned source revision", "Platform compatibility", "Required tools", "Account alignment", "Environment inputs", "Registered permissions", "Infrastructure preview"]) as check}
                <div class={["check-item", { complete: preflightRan }]}><Icon name={preflightRan ? "check" : "chevron"} size={15} /><span>{check}</span></div>
              {/each}
            </div>
            {#if permissionCheckResults.length > 0}
              <section class="permission-results" aria-label="Permission check results">
                {#each permissionCheckResults as result}
                  <article class={`permission-result ${result.state}`}>
                    <Icon name={result.state === "passed" ? "check" : "warning"} size={17} />
                    <div>
                      <strong>{result.name}</strong>
                      <span>{result.detail}</span>
                    </div>
                    <StatusPill
                      tone={result.state === "passed" ? "success" : result.state === "failed" ? "danger" : "warning"}
                      label={result.state}
                    />
                  </article>
                {/each}
              </section>
            {/if}
          {:else if activePage.kind === "review"}
            <div class="review-grid">
              <section>
                <div class="review-section-heading"><h3>Project</h3><button class="text-button" aria-label="Edit project source" onclick={() => editReviewSection("source")}>Edit</button></div>
                <dl class="summary-list">
                  <div><dt>Template</dt><dd>{selectedEntry.title}</dd></div>
                  <div><dt>Revision</dt><dd><code>{selectedEntry.commit.slice(0, 12)}</code></dd></div>
                  <div><dt>Destination</dt><dd>{wizardValues.projectPath || "Choose when materialized"}</dd></div>
                </dl>
              </section>
              <section>
                <div class="review-section-heading"><h3>Azure environment</h3><button class="text-button" aria-label="Edit Azure environment" onclick={() => editReviewSection("environment")}>Edit</button></div>
                <dl class="summary-list">
                  <div><dt>Name</dt><dd>{wizardValues.environmentName}</dd></div>
                  <div><dt>Region</dt><dd>{wizardValues.location}</dd></div>
                  <div><dt>Tenant</dt><dd>{wizardValues.tenantId}</dd></div>
                  <div><dt>Subscription</dt><dd>{wizardValues.subscriptionId || "Connected default"}</dd></div>
                  <div><dt>Resource group</dt><dd>{wizardValues.resourceGroup || "Template default"}</dd></div>
                </dl>
              </section>
              <section>
                <div class="review-section-heading"><h3>Required connections</h3><button class="text-button" aria-label="Edit required connections" onclick={() => editReviewSection("connections")}>Edit</button></div>
                <dl class="summary-list">
                  {#each requiredConnections.filter((connection) => connection.required) as connection}
                    {const assessment = $derived(connectionTargetAssessment(connection, connectionTarget, verifiedConnectionTargetKey === checkedConnectionTargetKey && Boolean(checkedConnectionTargetKey)))}
                    <div><dt>{connection.name}</dt><dd>{connection.account ?? "Unknown"} · {assessment.label} · {assessment.action}{#if connection.scopes?.length}<br />Requested scopes: {connection.scopes.join(", ")}{/if}</dd></div>
                  {/each}
                </dl>
                <p>Reducing requested scopes does not revoke existing consent. Current access is checked separately.</p>
              </section>
              <WizardConfigurationReview pages={wizardPlan.pages} values={wizardValues} acknowledgementProofs={wizardAcknowledgements} {providerViews} onEdit={editReviewSection} />
            </div>
            {#if terminalLaunch?.opened && !terminalLaunch.historical && requiresInteractiveTerminal}
              <section class="regional-attempt" aria-label="Record deployment outcome">
                <h3>After the terminal attempt</h3>
                <p>The app cannot see what happened in the external terminal. If you ran the deployment and it stopped, record the Azure quota error code below. This only records your observation; it does not retry or change Azure.</p>
                <label class="field">
                  <span>Azure quota error code or short quota detail, if shown</span>
                  <input value={terminalFailureEvidence} maxlength="512" autocomplete="off" placeholder="For example: ResourceQuotaExceeded or an Automation Account quota message" oninput={(event) => (terminalFailureEvidence = event.currentTarget.value)} />
                  <small>Enter an error code or short Azure quota detail. Leave blank when no reliable result was available. Do not paste full terminal output or secrets; only the classification is kept.</small>
                </label>
                <button class="secondary" onclick={recordInteractiveDeploymentFailure}>Record stopped attempt</button>
              </section>
            {/if}
            {#if regionalFailureReport}
              <section class="regional-attempt" aria-label="Previous regional deployment attempt">
                <h3>{regionalFailureReport.classification === "quota-reported" ? "Quota rejection reported" : "Quota could not be confirmed"}</h3>
                <p>Previous target: {azureLocationLabel(regionalFailureReport.location)} ({regionalFailureReport.location}) · environment {regionalFailureReport.environment} · subscription {regionalFailureReport.subscriptionId || "not recorded"}</p>
                {#if regionalFailureReport.classification === "quota-reported"}
                  <p>{regionalFailureReport.azureCode ? `Operator-entered Azure error code ${regionalFailureReport.azureCode} reports a quota limit for this attempt.` : "The operator-entered Azure detail explicitly reports an Automation Account regional quota limit for this attempt."} The app did not independently check regional capacity.</p>
                {:else}
                  <p>No recognized Azure quota error code was provided. Quota exhaustion is unconfirmed, and this app cannot query regional capacity. Check the service quota separately before choosing another subscription or region.</p>
                {/if}
                {#if regionalRetryBlocked}
                  <p>The failed attempt is for the current subscription and region. The selected solution and configuration remain in this wizard.</p>
                  <button class="secondary" onclick={openRegionalRecoveryTarget}>Choose a different subscription or region and rerun readiness</button>
                {:else}
                  <p>This is historical evidence for subscription {regionalFailureReport.subscriptionId || "not recorded"}, {azureLocationLabel(regionalFailureReport.location)}. Current target: subscription {wizardValues.subscriptionId || "not selected"}, {azureLocationLabel(String(wizardValues.location || ""))}. Continue through the readiness pages before creating a new terminal handoff. Readiness does not confirm quota.</p>
                {/if}
              </section>
            {/if}
            <div class="callout warning interactive-hook-warning">
              <Icon name="warning" size={18} />
              <div>
                <strong>{requiresInteractiveTerminal ? "Interactive template code can run" : "Pinned template code can run"}</strong>
                {#if isCliPilot(selectedEntry)}
                  <p>Preparation saves the pinned project and azd settings locally. Running azd in your terminal will execute the deployment hooks and can change Azure or Entra.</p>
                {:else}
                  <p>Project initialization, preview, and deployment can execute template hooks. Hooks may change local files, Azure resources, or directory objects. A hook that requests input may require the external terminal.</p>
                {/if}
              </div>
              {#if requiresInteractiveTerminal && !isCliPilot(selectedEntry)}
                <button class="secondary" disabled={terminalOpening || interactivePreparing || regionalRetryBlocked} onclick={prepareAndOpenInteractiveTerminal}><Icon name="terminal" size={14} /> {interactivePreparing ? "Preparing…" : "Prepare and open terminal"}</button>
              {/if}
            </div>
            <label class="toggle-line card">
              <input type="checkbox" bind:checked={hookExecutionAccepted} />
              <span><strong>I approve pinned template code execution</strong><small>Required before project materialization or infrastructure preview.</small></span>
            </label>
          {:else if activePage.kind === "deploy"}
            <div class="deployment-hero">
              <div class={`deployment-orb ${wizardDeploymentState}`}>
                {#if wizardDeploymentState === "running"}<span class="spinner"></span>{:else if wizardDeploymentState === "succeeded"}<Icon name="check" size={38} />{:else if wizardDeploymentState === "failed" || wizardDeploymentState === "cancelled"}<Icon name="warning" size={38} />{:else}<Icon name="cloud" size={38} />{/if}
              </div>
              <h2>{wizardDeploymentState === "succeeded" ? "Deployment complete" : wizardDeploymentState === "failed" ? "Deployment needs attention" : wizardDeploymentState === "cancelled" ? "Deployment cancelled" : wizardDeploymentState === "running" ? "Deploying with azd" : "Ready for azd up"}</h2>
              <p>{wizardDeploymentState === "running" ? "You can continue using the app while the operation runs." : requiresInteractiveTerminal ? "This template needs interactive input that the output-only panel cannot provide yet." : currentWizardDeployment?.error ?? wizardDeploymentEvent?.outcome?.summary ?? "The complete guided deployment runs without CLI prompts."}</p>
              {#if wizardDeploymentState === "running"}
                <button class="danger" disabled={!currentWizardDeployment?.operationId} onclick={stopWizardDeployment}><Icon name="stop" size={15} /> Cancel deployment</button>
              {:else}
                {#if requiresInteractiveTerminal}
                  <button class="primary large" disabled={terminalOpening || interactivePreparing || regionalRetryBlocked} onclick={prepareAndOpenInteractiveTerminal}><Icon name="terminal" size={16} /> {interactivePreparing ? "Preparing…" : "Prepare and open terminal"}</button>
                {:else}
                  <button class="primary large" disabled={wizardAcknowledgementIssues.length > 0} onclick={() => runDeployment("up")}><Icon name="play" size={16} /> {wizardDeploymentState === "succeeded" ? "Deploy again" : wizardDeploymentEvent?.outcome?.retryable ? "Retry azd up" : "Deploy with azd up"}</button>
                {/if}
              {/if}
            </div>
            {#if wizardDeploymentEvent?.outcome}
              <div class={`operation-outcome ${wizardDeploymentEvent.outcome.resourceState}`}>
                <StatusPill
                  tone={wizardDeploymentEvent.outcome.resourceState === "changed" ? "success" : wizardDeploymentEvent.outcome.resourceState === "possiblyModified" ? "warning" : "neutral"}
                  label={resourceStateLabel(wizardDeploymentEvent)}
                />
                <div>
                  <strong>{wizardDeploymentEvent.outcome.summary}</strong>
                  <p>{wizardDeploymentEvent.outcome.guidance}</p>
                </div>
              </div>
            {/if}
            {#if requiresInteractiveTerminal}
              <div class="callout warning interactive-hook-warning">
                <Icon name="terminal" size={18} />
                <div><strong>Need interactive input?</strong><p>Open a terminal in the materialized project and run the copyable command without <code>--no-prompt</code>.</p></div>
                <button class="secondary" disabled={terminalOpening || interactivePreparing || !projectPrepared || wizardDeploymentState === "running"} onclick={prepareAndOpenInteractiveTerminal}>Open external terminal</button>
              </div>
            {/if}
            <div class="deployment-progress">
              <div class="progress-track"><span style={`width: ${wizardDeploymentProgress}%`}></span></div>
              <div><span>{wizardDeploymentEvent?.message ?? (wizardDeploymentState === "running" ? "Starting azd up…" : "Waiting to start")}</span><strong>{wizardDeploymentProgress}%</strong></div>
            </div>
          {/if}
          {#if ["configuration", "environment", "review"].includes(activePage.kind)}
            <WizardReadiness tools={requiredTools} connections={requiredConnections} manifest={selectedManifest}
              target={connectionTarget} fresh={Boolean(checkedConnectionTargetKey) && verifiedConnectionTargetKey === checkedConnectionTargetKey}
              interactive={requiresInteractiveTerminal} onCheckTools={checkTools} onCheckAccounts={checkConnections} />
          {/if}
        </div>

        {#if selectedEntry && isCliPilot(selectedEntry) && projectPrepared && preflightRan}
          <CliPilotHandoff templateId={selectedEntry.id} directory={String(wizardValues.projectPath)} environment={String(wizardValues.environmentName)} onCopy={copyText} />
          <button class="secondary" onclick={() => {
            const project = data.projects.find((item) => item.path === wizardValues.projectPath);
            if (project) void openProjectWorkspace(project);
          }}>Open saved project</button>
        {/if}
        {#if queuedPin}
          <div class="section-toolbar">
            <button class="secondary" disabled={queueBusy} onclick={() => returnToQueue(false)}>Return to catalog queue</button>
            {#if requiresInteractiveTerminal}
              <button class="secondary" disabled={queueBusy || !projectPrepared || (isCliPilot(selectedEntry) && !preflightRan)} onclick={() => returnToQueue(true)}>Mark project prepared and return</button>
            {:else}
              <button class="secondary" disabled={queueBusy} onclick={() => returnToQueue(true)}>Mark template done and return</button>
            {/if}
          </div>
        {/if}
        <footer class="wizard-footer">
          <button class="secondary" disabled={activeStep === 0} onclick={previousStep}>Back</button>
          <p class="wizard-next-guidance" id="wizard-next-guidance" role="status">{stepBlockingReason}</p>
          {#if activeStep < wizardPlan.pages.length - 1}
            <button class="primary" aria-describedby={stepBlockingReason ? "wizard-next-guidance" : undefined} disabled={!activeStepReady} onclick={nextStep}>Continue <Icon name="chevron" size={15} /></button>
          {/if}
        </footer>
      </section>
    {:else if activeNav === "home"}
      <section class="page home-page">
        <div class="hero">
          <div>
            <span class="eyebrow">AZURE DEVELOPER CLI</span>
            <h1>Prepare Azure solutions with clear review boundaries.</h1>
            <p>Choose an included or reviewed snapshot, verify what it needs, connect the right accounts, and follow one guided path to Azure.</p>
            <div class="hero-actions">
              <button class="primary large" onclick={() => navigate("catalog")}><Icon name="catalog" size={17} /> Browse catalog</button>
              <button class="secondary large" onclick={() => openLocalProject(false)}><Icon name="folder" size={17} /> Open project</button>
              <button class="secondary large" onclick={() => navigate("pimPlan")}>Configure PIM pilot</button>
            </div>
          </div>
          <div class="readiness-card">
            <div class="readiness-heading"><span>CLI tools</span><strong>{cliTools.filter((tool) => tool.state === "ready").length}/{cliTools.length}</strong></div>
            <div class="readiness-track"><span style={`width:${(cliTools.filter((tool) => tool.state === "ready").length / Math.max(1, cliTools.length)) * 100}%`}></span></div>
            {#each cliTools as tool}
              <div class="mini-status"><span class={`dot ${tool.state}`}></span><span>{tool.name}</span><small>{tool.installedVersion ?? "Needs attention"}</small></div>
            {/each}
          </div>
        </div>
        <div class="page-section">
          <div class="section-toolbar"><div><h2>Continue working</h2><p>Your recent azd projects and environments.</p></div><button class="text-button" onclick={() => navigate("projects")}>View all <Icon name="chevron" size={14} /></button></div>
          <div class="project-grid">
            {#each data.projects as project}
              <button class="project-card" onclick={() => openProjectWorkspace(project)}>
                <div class="project-icon"><Icon name="cloud" size={21} /></div>
                <div>
                  <strong>{project.name}</strong><span>{project.environment} · {project.path}</span><small>{project.lastOperation}</small>
                  {#each startupUpdates[project.path] ?? [] as update}
                    <small>{update.id} {update.version} available{update.compatibility === "breaking" ? " · ⚠️ Breaking changes declared" : ""} (checked on open)</small>
                  {/each}
                </div>
                <StatusPill tone={project.state === "ready" ? "success" : "warning"} label={project.state === "prepared" ? "Prepared, deployment not observed" : project.state} />
              </button>
            {/each}
          </div>
        </div>
      </section>
    {:else if activeNav === "pimPlan"}
      {#if queuedPin}
        <div class="section-toolbar">
          <button class="secondary" onclick={() => returnToQueue(false)}>Return to catalog queue</button>
          <button class="secondary" onclick={() => returnToQueue(true)}>Mark template done and return</button>
        </div>
      {/if}
      <PimPlan
        catalogEntry={data.catalog.entries.find((entry) => entry.id === "pim-pilot" && entry.source === "bundled")}
        projects={data.projects} onRegistered={registeredPilot} onEnvironment={pilotEnvironment}
      />
    {:else if activeNav === "catalog"}
      <section class="page">
        <div class="page-header">
          <div><span class="eyebrow">TEMPLATE SOURCES</span><h1>Template catalog</h1><p>Included and reviewed pinned azd templates that can be configured before any code runs.</p></div>
          <button class="secondary" onclick={() => openCatalogSource()}><Icon name="github" size={16} /> Add source</button>
        </div>
        {#if catalogQueue.length}
          <section class="workspace-panel" aria-label="Catalog queue">
            <div class="section-toolbar">
              <h2>Catalog queue</h2>
              <button class="text-button" onclick={() => { catalogQueue = []; sharedWorkspace = { id: "", location: "" }; }}>Clear queue</button>
            </div>
            <SharedWorkspacePicker bind:workspace={sharedWorkspace} />
            <CatalogDeploymentSummary queue={catalogQueue} entries={data.catalog.entries} workspace={sharedWorkspace} onRemove={removeQueuedEntry} />
            {#if !queueHead}<p>The first pinned source is no longer in the catalog. Remove it to continue.</p>{/if}
            <button class="primary" disabled={!queueHead || queueBusy || workspaceErrors.id || workspaceErrors.location} onclick={startQueuedEntry}>Configure next template</button>
          </section>
        {/if}
        <div class="catalog-toolbar">
          <label><Icon name="search" size={15} /><input bind:value={catalogQuery} aria-label="Filter templates and tags" placeholder="Filter templates and tags" /></label>
          <span>{filteredCatalog.length} templates</span>
        </div>
        <div class="catalog-grid">
          {#each filteredCatalog as entry}
            <article class="catalog-card">
              <div class="card-top"><div class="catalog-monogram">{entry.title.slice(0, 2).toUpperCase()}</div><StatusPill tone={entry.trusted && !entry.localOnly ? "success" : "warning"} label={entry.localOnly ? "Private source · local CLI" : entry.source === "bundled" ? "Included with app" : entry.trusted ? "Reviewed snapshot" : "Review required"} /></div>
              <h2>{entry.title}</h2>
              <p>{entry.summary}</p>
              <div class="tag-row">{#each entry.tags.slice(0, 3) as tag}<span class="tag">{tag}</span>{/each}</div>
              <div class="catalog-meta"><span>{entry.platforms.join(" · ")}</span><code>{entry.commit.slice(0, 7)}</code></div>
              <details class="catalog-source-details">
                <summary>Source and execution requirements</summary>
                <dl class="summary-list">
                  <div><dt>Repository</dt><dd>{entry.repository}</dd></div>
                  <div><dt>Pinned commit</dt><dd><code>{entry.commit}</code></dd></div>
                  <div><dt>Template directory</dt><dd><code>{entry.subdirectory || "Repository root"}</code></dd></div>
                  <div><dt>Execution</dt><dd>
                    {#if entry.source === "bundled" && entry.id === "pim-pilot"}
                      Native PIM workflow
                    {:else if entry.manifest?.requiresInteractiveTerminal}
                      External terminal required by the template contract
                    {:else if entry.manifest}
                      No external terminal requirement in the contract. Review lifecycle hooks before execution.
                    {:else}
                      Template contract unavailable
                    {/if}
                  </dd></div>
                </dl>
              </details>
              {#if entry.localOnly}
                <p>Use an authorized checkout of this repository and follow its README. From the checkout, select your azd environment and run the documented CLI workflow.</p>
              {:else}
              <button class="primary full-width" onclick={() => configureCatalogEntry(entry)}>{entry.id === "pim-pilot" && entry.source === "bundled" ? "Configure PIM pilot" : "Configure deployment"} <Icon name="chevron" size={15} /></button>
              {#if /^[a-f0-9]{40}$/i.test(entry.commit)}
                <label class="toggle-line">
                  <input type="checkbox" checked={catalogQueue.some((item) => item.pin === catalogPin(entry))}
                    aria-label={`Queue ${entry.title}`} onchange={() => toggleQueuedEntry(entry)} />
                  <span>Add to queue</span>
                </label>
              {/if}
              {/if}
            </article>
          {/each}
        </div>
      </section>
    {:else if activeNav === "projects"}
      <section class="page">
        {#if selectedProject && isPimProject(selectedProject, selectedProjectTemplate)}
          <button class="text-button back-link" onclick={closeProjectWorkspace}>‹ All projects</button>
          {const nativeProjectEntry = $derived(nativePimTemplateAbsent ? data.catalog.entries.find((entry) =>
            entry.id === selectedProject?.templateId && entry.commit === selectedProject?.revision && entry.source === "bundled") : undefined)}
          <section class="workspace-panel"><h2>Source</h2><p>Supported native PIM engine · https://github.com/nathanmcnulty/azd-pim</p><code>{selectedProject.revision}</code><p>Local project: {selectedProject.path}. Reports and checkpoints remain private in this workspace.</p></section>
          {#key JSON.stringify([selectedProject.path, selectedProject.templateId, selectedProject.revision, selectedProjectTemplate?.digest])}
            <ProjectSolutionUpdate projectPath={selectedProject.path} />
          {/key}
          <ProjectComponentProvenance project={selectedProject} projectEntry={selectedProjectTemplate?.entry ?? nativeProjectEntry} />
          {#if selectedProjectTemplate?.entry.manifest?.applicationOwnership}
            <ProjectApplicationOwnership requiresEnabledContext={Boolean(selectedProjectTemplate.entry.manifest.applicationOwnership.enabledBy)} projectPath={selectedProject.path} environment={selectedProject.environment ?? ""}
              sourceContractDigest={selectedProjectTemplate.digest} context={[data.connections, applicationOwnershipRefresh]} sessionRevision={reviewSessionRevision} />
          {/if}
          {#key selectedProject.path}<PimPlan onGraphSessionChanged={reviewSessionChanged} projects={data.projects} {selectedProject} sourceContext={selectedProjectTemplate?.digest} onRegistered={registeredPilot} onEnvironment={pilotEnvironment} />{/key}
        {:else if selectedProject}
          <div class="project-workspace-header">
            <button class="text-button back-link" onclick={closeProjectWorkspace}>‹ All projects</button>
            <div class="page-header">
              <div>
                <span class="eyebrow">AZD PROJECT</span>
                <h1>{selectedProject.name}</h1>
                <p>{selectedProject.path}</p>
              </div>
              <div class="project-actions">
                {#if !cliPilotKind(selectedProject.templateId)}
                  <button class="secondary" disabled={terminalOpening || Boolean(activeOperationId)} onclick={launchSelectedProjectTerminal}><Icon name="terminal" size={15} /> Terminal</button>
                  <button class="danger" disabled={!projectContractReady || projectRequiresInteractiveTerminal || Boolean(selectedProjectTemplate?.entry.manifest?.applicationOwnership?.enabledBy) || !projectExecutionAccepted || !projectEnvironmentReady || Boolean(activeOperationId)} title={!projectContractReady ? "Review and restore the saved template contract first; use Terminal for independent cleanup." : projectRequiresInteractiveTerminal ? "Run azd down in the project terminal" : !projectExecutionAccepted ? "Approve template code execution below first" : undefined} onclick={() => runProjectAction("down")}>Down</button>
                {/if}
                <button class="secondary" onclick={() => runProjectAction("refresh")}><Icon name="refresh" size={15} /> Refresh</button>
              </div>
            </div>
          </div>
          {#key JSON.stringify([selectedProject.path, selectedProject.templateId, selectedProject.revision, selectedProjectTemplate?.digest])}
            <ProjectSolutionUpdate projectPath={selectedProject.path} onPrepare={cliPilotKind(selectedProject.templateId) ? undefined : prepareRelease} cliAssisted={projectRequiresInteractiveTerminal || Boolean(cliPilotKind(selectedProject.templateId))} onUpgraded={async (project, version) => {
              data = { ...data, projects: data.projects.map((saved) => saved.path === project.path ? project : saved) };
              addSystemLog(`Verified local upgrade to ${version} at ${project.revision}.`, "success");
              if (selectedProject?.path === project.path) await openProjectWorkspace(project);
            }} prepareDisabled={queueBusy || hasUnsavedProjectEdits} />
          {/key}
          <ProjectComponentProvenance project={selectedProject} projectEntry={selectedProjectTemplate?.entry} />
          <nav class="project-tabs" aria-label="Project sections">
            {#each ["overview", "environments", "operations", "resources"] as tab}
              <button class={{ active: projectTab === tab }} onclick={() => (projectTab = tab as typeof projectTab)}>{tab}</button>
            {/each}
          </nav>
          {#if projectLoading}
            <div class="project-loading" role="status"><span class="spinner"></span><span>{projectWaitingForEnvironment ? "Finishing the earlier environment change before loading this project…" : "Refreshing azd project state…"}</span></div>
          {:else if projectTab === "overview"}
            <div class="workspace-grid">
              <section class="workspace-panel">
                <h2>Active environment</h2>
                <div class="environment-hero"><Icon name="cloud" size={25} /><div><strong>{selectedProject.environment ?? "No environment"}</strong><span>{data.connections.find((connection) => connection.id === "azd")?.account ?? "Connect azd to deploy"}</span></div><StatusPill tone="success" label="Current" /></div>
              </section>
              <section class="workspace-panel">
                <h2>Source</h2>
                {#if !selectedProjectTemplate}
                  <div class="callout warning"><div><strong>Saved template contract needs review</strong><p>Preview, provision, deploy, up, and down are blocked until this registered project has a valid saved reviewed contract. Refresh, history, resources, project files, and Terminal remain available; use Terminal for independent cleanup while you re-review.</p>{#if selectedProject.templateId?.startsWith("external-")}<button class="secondary compact" onclick={() => navigate("settings")}>Review this catalog source</button><button class="secondary compact" disabled={Boolean(activeOperationId) || environmentConfigurationBusy || environmentBusy} onclick={useReviewedProjectContract}>Review and add exact contract</button>{:else}<button class="secondary compact" disabled={Boolean(activeOperationId)} onclick={reviewSelectedProjectSource}>Review current project files</button>{/if}</div></div>
                {/if}
                <dl class="summary-list"><div><dt>Current path</dt><dd><code>{selectedProject.path}</code></dd></div><div><dt>Retained repository</dt><dd>{selectedProjectTemplate?.entry.repository ?? "Saved contract unavailable"}</dd></div><div><dt>Retained revision</dt><dd><code>{selectedProjectTemplate?.entry.commit ?? selectedProject.revision ?? "unavailable"}</code></dd></div>{#if selectedProjectTemplate}<div><dt>Saved contract digest</dt><dd><code>{selectedProjectTemplate.digest}</code><small>Local consistency for the retained reviewed snapshot; not a publisher signature or a hash of current files.</small></dd></div>{/if}<div><dt>Current working tree</dt><dd>Mutable; current files are not compared with the saved contract.</dd></div><div><dt>Last activity</dt><dd>{selectedProject.lastOperation ?? "No recorded operations"}</dd></div></dl>
              </section>
              {#if selectedProjectTemplate && isReviewedDeploymentCheck(selectedProjectTemplate.entry)}
                <ProjectVerification project={selectedProject} verificationContext={[data.connections, environmentConfigurationValues, selectedProjectTemplate.digest]} onFinished={verificationFinished} />
              {/if}
              {#if selectedProjectTemplate?.entry.manifest?.applicationOwnership}
                <ProjectApplicationOwnership requiresEnabledContext={Boolean(selectedProjectTemplate.entry.manifest.applicationOwnership.enabledBy)} projectPath={selectedProject.path} environment={selectedProject.environment ?? ""}
                  sourceContractDigest={selectedProjectTemplate.digest} context={[data.connections, applicationOwnershipRefresh]} sessionRevision={reviewSessionRevision}
                  inputsSaved={!environmentConfigurationDirty.length && !environmentConfigurationBusy && !environmentBusy} />
              {/if}
              <ProjectValidationReport project={selectedProject} reportContext={[data.connections, environmentConfigurationValues, selectedProjectTemplate?.digest, verificationRefresh]} />
              <ProjectDeploymentReceipt project={selectedProject} reportContext={[data.connections, environmentConfigurationValues, selectedProjectTemplate?.digest]} />
              <ProjectReportArtifacts project={selectedProject} reportContext={{ snapshot: selectedProjectTemplate?.digest, connections: data.connections, configuration: environmentConfigurationValues, savedConfiguration: projectEnvironmentValues, outputs: projectState, configurationBusy: environmentConfigurationBusy, environmentBusy }} />
              {#if activeOperationKind === "up" || projectDeploymentResult}
                <section class="workspace-panel full project-deployment-result" aria-label="Latest deployment">
                  <div class="section-toolbar">
                    <div><h2>{activeOperationKind === "up" ? "Deployment in progress" : "Latest deployment"}</h2><p>The complete <code>azd up</code> operation and refreshed project state.</p></div>
                    {#if activeOperationKind === "up"}
                      <StatusPill tone="accent" label="Running" />
                    {:else if projectDeploymentResult}
                      <StatusPill
                        tone={projectDeploymentResult.event.state === "succeeded" ? "success" : projectDeploymentResult.event.state === "failed" ? "danger" : "warning"}
                        label={projectDeploymentResult.event.state}
                      />
                    {/if}
                  </div>
                  {#if activeOperationKind === "up"}
                    <div class="project-deployment-progress">
                      <div class="progress-track"><span style={`width: ${activeOperationEvent?.progress ?? 0}%`}></span></div>
                      <div><span>{activeOperationEvent?.message ?? "Starting azd up…"}</span><strong>{activeOperationEvent?.progress ?? 0}%</strong></div>
                      <button class="danger" onclick={stopOperation}><Icon name="stop" size={14} /> Cancel deployment</button>
                    </div>
                  {:else if projectDeploymentResult}
                    <div class={`project-deployment-summary ${projectDeploymentResult.event.state}`}>
                      <Icon name={projectDeploymentResult.event.state === "succeeded" ? "check" : "warning"} size={22} />
                      <div>
                        <strong>{projectDeploymentResult.event.outcome?.summary ?? projectDeploymentResult.event.message}</strong>
                        <p>{projectDeploymentResult.event.outcome?.guidance ?? "Review the operation output for details."}</p>
                      </div>
                      {#if projectDeploymentResult.event.outcome}
                        <StatusPill
                          tone={projectDeploymentResult.event.outcome.resourceState === "changed" ? "success" : projectDeploymentResult.event.outcome.resourceState === "possiblyModified" ? "warning" : "neutral"}
                          label={resourceStateLabel(projectDeploymentResult.event)}
                        />
                      {/if}
                    </div>
                    {#if projectDeploymentResult.refreshState === "loading"}
                      <div class="project-state-refresh"><span class="spinner"></span><span>Refreshing service endpoints and Azure resource state from <code>azd show</code>…</span></div>
                    {:else if projectDeploymentResult.refreshState === "failed"}
                      <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Deployment state could not be refreshed</strong><p>{projectDeploymentResult.refreshError}</p></div><button class="secondary compact" onclick={() => refreshDeploymentResult()}>Retry refresh</button></div>
                    {:else if deploymentServices.length > 0}
                      <div class="deployed-service-grid">
                        {#each deploymentServices as service}
                          <article class="deployed-service-card">
                            <div><h3>{service.name}</h3>{#if service.language}<StatusPill tone="neutral" label={service.language} />{/if}</div>
                            {#if service.endpoint}<code>{service.endpoint}</code>{:else}<span>No public endpoint returned</span>{/if}
                            <small>{service.resources.length} Azure resource{service.resources.length === 1 ? "" : "s"}</small>
                            <div>
                              {#if service.endpoint}<button class="secondary compact" onclick={() => openProjectUrl(service.endpoint)}>Open endpoint</button>{/if}
                              {#if service.resources[0]}<button class="secondary compact" onclick={() => openProjectUrl(service.resources[0].portalUrl)}>Open in Azure</button>{/if}
                            </div>
                          </article>
                        {/each}
                      </div>
                    {:else}
                      <div class="callout info"><Icon name="cloud" size={17} /><div><strong>No deployed service endpoints were returned</strong><p>The operation result is still recorded. Inspect structured state for infrastructure-only templates or resources without public ingress.</p></div></div>
                    {/if}
                    <div class="project-deployment-actions">
                      <button class="secondary" onclick={() => (outputOpen = true)}><Icon name="terminal" size={14} /> View output</button>
                      <button class="secondary" onclick={() => (projectTab = "resources")}><Icon name="cloud" size={14} /> View structured state</button>
                      {#if projectDeploymentResult.event.state !== "succeeded" && !projectRequiresInteractiveTerminal}
                        <button class="primary" disabled={Boolean(activeOperationId) || !projectContractReady || !projectExecutionAccepted || !projectConfigurationReady} onclick={() => runProjectAction("preview")}><Icon name="search" size={14} /> Preview before retry</button>
                      {/if}
                    </div>
                  {/if}
                </section>
              {/if}
              {#if cliPilotKind(selectedProject.templateId)}
                <CliPilotHandoff templateId={selectedProject.templateId!} directory={selectedProject.path} environment={selectedProject.environment ?? ""} onCopy={copyText}
                  onLaunch={launchCliPilot}
                  launchDisabled={!isCliPilot(selectedProjectTemplate?.entry) || !projectEnvironmentReady || hasUnsavedProjectEdits || terminalOpening || Boolean(activeOperationId)} />
              {:else if projectRequiresInteractiveTerminal}
                <section class="workspace-panel full project-preflight" aria-label="Interactive deployment">
                  <div class="section-toolbar"><div><h2>Continue in a terminal</h2><p>Preview, deploy, and remove resources from the external terminal.</p></div><StatusPill tone="warning" label="Interactive template" /></div>
                  <p>The terminal opens in this project with a command for the selected environment. Opening it does not run a deployment. Review the template's instructions before running azd.</p>
                  {#if selectedProjectTemplate?.entry.source === "bundled"}
                    <p>{selectedProjectTemplate.entry.description}</p>
                  {/if}
                  {#if !selectedProject.environment}<p>Select or create an environment in Environments first.</p>{/if}
                  {#if hasUnsavedProjectEdits}<p>Save or discard your configuration and advanced-variable edits before opening the terminal.</p>{/if}
                  <button class="primary" disabled={!projectEnvironmentReady || terminalOpening || Boolean(activeOperationId)} onclick={launchSelectedProjectTerminal}><Icon name="terminal" size={15} /> Open deployment terminal</button>
                </section>
              {:else}
              <section class="workspace-panel full project-preflight" aria-label="Deployment preflight">
                <div class="section-toolbar">
                  <div><h2>Deployment preflight</h2><p>Preview the selected environment before deployment. azd preview can execute template hooks and is not guaranteed read-only.</p></div>
                  {#if projectPreviewReady}
                    <StatusPill tone="warning" label="Preview current" />
                  {:else}
                    <StatusPill tone="warning" label="Preview required" />
                  {/if}
                </div>
                {#if !selectedProject.environment}
                  <div class="callout info"><Icon name="cloud" size={17} /><div><strong>Choose an environment</strong><p>Select or create an environment before previewing and deploying this project.</p><button class="secondary compact" onclick={() => (projectTab = "environments")}>Manage environments</button></div></div>
                {:else if environmentConfigurationState === "error"}
                  <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Configuration unavailable</strong><p>Load the saved environment configuration before previewing or deploying.</p><button class="secondary compact" onclick={() => (projectTab = "environments")}>Review configuration</button></div></div>
                {:else if hasUnsavedProjectEdits}
                  <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Save configuration changes</strong><p>Preview and deployment use saved environment values. Save or discard your edits before continuing.</p><button class="secondary compact" onclick={() => (projectTab = "environments")}>Review unsaved changes</button></div></div>
                {:else if missingProjectConfiguration.length > 0}
                  <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Configuration required</strong><p>Set {missingProjectConfiguration.map((field) => field.label).join(", ")} before previewing this environment.</p></div></div>
                {:else if projectPreviewReady && projectPreview?.event.outcome}
                  <div class="project-preview-result">
                    <StatusPill tone="success" label={resourceStateLabel(projectPreview.event)} />
                    <div>
                      <strong>{projectPreview.event.outcome.summary}</strong>
                      <p>{projectPreview.event.outcome.guidance}</p>
                      <small>{selectedProject.environment ?? "Current environment"} · {new Date(projectPreview.event.timestamp).toLocaleString()}</small>
                    </div>
                  </div>
                {:else}
                  <div class="project-preview-pending"><Icon name="cloud" size={20} /><div><strong>No current preview</strong><p>A prior result remains in operation history, but a fresh preview is required after reopening the project or changing its environment configuration.</p></div></div>
                {/if}
                <label class="toggle-line card">
                  <input type="checkbox" bind:checked={projectExecutionAccepted} />
                  <span><strong>I reviewed this project's current files and approve template code execution for this session</strong><small>Required for preview, deployment, provisioning, and resource removal.</small></span>
                </label>
                <div class="project-preflight-actions">
                  <button
                    class="secondary"
                    disabled={Boolean(activeOperationId) || !projectContractReady || !projectExecutionAccepted || !projectConfigurationReady}
                    onclick={() => runProjectAction("preview")}
                  ><Icon name="search" size={15} /> {projectPreviewReady ? "Run preview again" : "Run infrastructure preview"}</button>
                  <button
                    class="primary"
                    disabled={Boolean(activeOperationId) || !projectContractReady || !projectExecutionAccepted || !projectConfigurationReady || !projectPreviewReady}
                    title={!projectPreviewReady ? "Complete a current infrastructure preview first" : undefined}
                    onclick={() => runProjectAction("up")}
                  ><Icon name="play" size={15} /> Deploy with azd up</button>
                </div>
              </section>
              {/if}
              <section class="workspace-panel full">
                <div class="section-toolbar"><div><h2>Lifecycle</h2><p>Run individual azd stages when you do not need the full guided workflow.</p></div></div>
                <div class="lifecycle-actions">
                  {#if !projectRequiresInteractiveTerminal}
                  <button disabled={!projectContractReady || !projectExecutionAccepted || !projectConfigurationReady} onclick={() => runProjectAction("provision")}><Icon name="cloud" size={19} /><strong>Provision</strong>{" "}<span>Apply infrastructure changes</span></button>
                  <button disabled={!projectContractReady || !projectExecutionAccepted || !projectConfigurationReady} onclick={() => runProjectAction("deploy")}><Icon name="play" size={19} /><strong>Deploy</strong>{" "}<span>Deploy all application services</span></button>
                  {/if}
                  <button onclick={() => runProjectAction("refresh")}><Icon name="refresh" size={19} /><strong>Refresh</strong>{" "}<span>Refresh environment state</span></button>
                </div>
              </section>
            </div>
          {:else if projectTab === "environments"}
            <div class="environment-management">
              {#if projectEditsNotice}
                <div class="callout warning" role="alert"><Icon name="warning" size={17} /><div><strong>Keep your changes before continuing</strong><p>Save or discard configuration edits, and set or discard the advanced variable below. Then retry your action. Any save already started will finish normally.</p></div></div>
              {/if}
              <div class="environment-toolbar">
                <div><h2>Project environments</h2><p>azd owns the values under <code>.azure</code>; the app only invokes supported environment commands.</p></div>
                <button class="primary" disabled={environmentBusy || environmentConfigurationBusy} onclick={openEnvironmentEditor}><Icon name="plus" size={15} /> New environment</button>
              </div>
              {#if environmentEditorOpen}
                <form class="environment-form" onsubmit={(event) => { event.preventDefault(); void createEnvironment(); }}>
                  <label><span>Environment name</span><input bind:value={environmentName} required maxlength="64" pattern={environmentNamePattern} placeholder="staging" /></label>
                  <label><span>Subscription ID <small>Optional</small></span><input bind:value={environmentSubscription} placeholder="00000000-0000-0000-0000-000000000000" /></label>
                  <label><span>Azure location <small>Optional</small></span><input bind:value={environmentLocation} placeholder="westus2" /></label>
                  <div class="environment-form-actions">
                    <button type="button" class="secondary" disabled={environmentBusy || environmentConfigurationBusy} onclick={() => (environmentEditorOpen = false)}>Cancel</button>
                    <button type="submit" class="primary" disabled={environmentBusy || environmentConfigurationBusy || !environmentName.trim()}>{environmentBusy ? "Creating…" : "Create environment"}</button>
                  </div>
                </form>
              {/if}
              {#if environmentError}<div class="inline-error" role="alert">{environmentError}</div>{/if}
              <div class="table-card simple-table environment-table">
                <div class="simple-table-header"><span>Environment</span><span>Status</span><span>Storage</span><span>Action</span></div>
                {#if projectEnvironments.length === 0}
                  <div class="empty-state"><Icon name="cloud" size={28} /><h2>No environments</h2><p>Create an azd environment before provisioning or deploying this project.</p></div>
                {/if}
                {#each projectEnvironments as environment}
                  <div class="simple-table-row" aria-current={environment.isDefault ? "true" : undefined}>
                    <strong>{environment.name}</strong>
                    <StatusPill tone={environment.isDefault ? "success" : "neutral"} label={environment.isDefault ? "Current" : "Available"} />
                    <span>{environment.hasLocal && environment.hasRemote ? "Local + remote" : environment.hasLocal ? "Local" : environment.hasRemote ? "Remote" : "Not materialized"}</span>
                    {#if environment.isDefault}
                      <span class="current-environment-label">Selected</span>
                    {:else}
                      <button class="secondary compact" disabled={environmentBusy || environmentConfigurationBusy} aria-label={`Use ${environment.name} environment`} onclick={() => selectEnvironment(environment)}>Use environment</button>
                    {/if}
                  </div>
                {/each}
              </div>
              <section class="workspace-panel environment-configuration-panel">
                <div class="environment-toolbar">
                  <div><h2>Environment configuration</h2><p>Manifest fields can be read back unless marked sensitive. Raw values are always write-only.</p></div>
                  {#if environmentConfigurationState === "error"}
                    <StatusPill tone="warning" label="Unavailable" />
                  {:else if hasUnsavedProjectEdits}
                    <StatusPill tone="warning" label="Unsaved changes" />
                  {:else if missingProjectConfiguration.length > 0}
                    <StatusPill tone="warning" label={`${missingProjectConfiguration.length} required`} />
                  {:else if environmentConfigurationState === "ready" && !environmentBusy}
                    <StatusPill tone="success" label="Ready" />
                  {/if}
                </div>
                {#if environmentConfigurationError}<div class="inline-error" role="alert">{environmentConfigurationError}</div>{/if}
                {#if !selectedProject.environment && !environmentBusy}
                  <div class="empty-configuration"><strong>No environment selected</strong><span>Choose an existing environment or use New environment above to configure this project.</span></div>
                {:else if environmentConfigurationState === "error" && !environmentBusy}
                  <button class="secondary" onclick={() => selectedProject?.environment && loadEnvironmentConfiguration(selectedProject.path, selectedProject.environment, true)}>Retry configuration read</button>
                {:else if environmentConfigurationState !== "ready" || environmentBusy}
                  <div class="project-loading"><span class="spinner"></span><span>Reading safe environment metadata…</span></div>
                {:else}
                  {#if missingProjectConfiguration.length > 0}
                    <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Configuration required before deployment</strong><p>{missingProjectConfiguration.map((field) => field.label).join(", ")}</p></div></div>
                  {/if}
                  {#if uninitializedAcknowledgementControllers.length > 0}
                    <p role="status">Save configuration to initialize the displayed acknowledgement controls: {uninitializedAcknowledgementControllers.map((field) => field.label).join(", ")}. Nothing is written until you save.</p>
                  {/if}
                  {#if projectAcknowledgementIssues.length > 0}
                    <div class="callout warning"><div><strong>Fresh acknowledgement required</strong><p>{projectAcknowledgementIssues.join(" ")}</p></div></div>
                  {/if}
                  {#if visibleProjectConfigurationFields.length > 0}
                    <div class="configuration-editor-grid">
                      {#each visibleProjectConfigurationFields as field}
                        <ConfigurationFieldControl
                          {field}
                          value={field.type === "acknowledgement" ? projectAcknowledgements.some((proof) => proof.fieldId === field.id) && projectConfigurationWizardValues[field.id] === true : projectConfigurationWizardValues[field.id]}
                          acknowledgementAvailable={field.type !== "acknowledgement" || canAcknowledge(selectedProjectTemplate?.entry.manifest, field.id, projectConfigurationWizardValues, providerViews)}
                          optionsTenantId={String(projectConfigurationWizardValues.tenantId || "")}
                          providerCount={field.acknowledgementProvider ? providerViews[providerKey(field.acknowledgementProvider)]?.ids.length : undefined}
                          onProviderRefresh={refreshProviderViews}
                          configuredSensitive={Boolean(projectEnvironmentValues.find((value) => value.name === field.environmentVariable)?.sensitive && projectEnvironmentValues.find((value) => value.name === field.environmentVariable)?.isSet)}
                          onChange={(value) => setProjectConfigurationValue(field, value)}
                        />
                      {/each}
                    </div>
                  {:else}
                    <div class="empty-configuration"><strong>No visible manifest fields</strong><span>Add a raw environment variable below when the template documentation requires one.</span></div>
                  {/if}
                  {#if selectedProjectTemplate && acknowledgementFields(selectedProjectTemplate.entry.manifest).length > 0}
                    <WizardConfigurationReview pages={calculateWizardPlan(selectedProjectTemplate.entry, projectConfigurationWizardValues, undefined, projectAcknowledgements, providerViews).pages}
                      values={projectConfigurationWizardValues} acknowledgementProofs={projectAcknowledgements} {providerViews} onEdit={() => (projectTab = "environments")} />
                  {/if}
                  {#if visibleProjectConfigurationFields.length > 0 || environmentConfigurationDirty.length > 0}
                    <div class="environment-configuration-actions">
                      <span>{environmentConfigurationDirty.length === 0 ? "No unsaved changes" : `${environmentConfigurationDirty.length} unsaved`}</span>
                      <button class="secondary" disabled={environmentConfigurationBusy || environmentConfigurationDirty.length === 0} onclick={discardEnvironmentConfigurationChanges}>Discard changes</button>
                      <button class="primary" disabled={environmentConfigurationBusy || (environmentConfigurationDirty.length === 0 && uninitializedAcknowledgementControllers.length === 0)} onclick={saveEnvironmentConfiguration}>{environmentConfigurationBusy ? "Saving…" : "Save configuration"}</button>
                    </div>
                  {/if}
                  <div class="raw-environment-editor">
                    <div><strong>Advanced variables</strong><span>Existing raw values stay masked and are never returned to the UI.</span></div>
                    {#if projectEnvironmentValues.some((value) => !value.declared)}
                      <div class="raw-variable-list">
                        {#each projectEnvironmentValues.filter((value) => !value.declared) as value}<code>{value.name}</code>{/each}
                      </div>
                    {/if}
                    <form onsubmit={(event) => { event.preventDefault(); void setRawEnvironmentVariable(); }}>
                      <label><span>Variable name</span><input bind:value={rawVariableName} oninput={() => (projectPreview = null)} required maxlength="128" pattern="[A-Z][A-Z0-9_]*" placeholder="CUSTOM_SETTING" /></label>
                      <label><span>New value</span><input bind:value={rawVariableValue} oninput={() => (projectPreview = null)} type="password" required autocomplete="new-password" placeholder="Write-only value" /></label>
                      {#if rawVariableName.trim() === "AZURE_TENANT_ID" && selectedProjectConfigurationFields.some((field) => field.optionsProvider)}
                        <small>Changing the tenant clears saved option selections for this environment.</small>
                      {/if}
                      <button class="secondary" disabled={environmentConfigurationBusy || !rawVariableName.trim() || !rawVariableValue}>Set variable</button>
                      <button type="button" class="secondary" disabled={environmentConfigurationBusy || (!rawVariableName && !rawVariableValue)} onclick={discardRawVariable}>Discard variable</button>
                    </form>
                  </div>
                {/if}
              </section>
            </div>
          {:else if projectTab === "operations"}
            <div class="table-card operations-list">
              <div class="operation-history-header">
                <div><h2>Lifecycle history</h2><p>Terminal outcomes retained locally for this project.</p></div>
                <span>{projectOperations.length} recorded</span>
              </div>
              {#if projectOperations.length === 0}
                <div class="empty-state"><Icon name="terminal" size={28} /><h2>No recorded operations</h2><p>Preview and lifecycle outcomes will appear here and in the output panel.</p></div>
              {/if}
              {#each projectOperations as event}
                <div class="operation-row">
                  <span class={`status-dot ${event.state === "succeeded" ? "online" : ""}`}></span>
                  <div>
                    <strong>{event.kind === "terminalHandoff" ? "Terminal handoff" : event.kind === "validate" ? "Read-only validation" : `azd ${event.kind}`}</strong>
                    {#if operationEnvironmentLabel(event)}<small>{operationEnvironmentLabel(event)}</small>{/if}
                    <span>{event.outcome?.summary ?? event.message}</span>
                    {#if event.kind === "terminalHandoff"}<small>{event.message}</small>{/if}
                    {#if event.outcome && event.state !== "succeeded"}<small>{event.outcome.guidance}</small>{/if}
                  </div>
                  <time>{new Date(event.timestamp).toLocaleString()}</time>
                  <StatusPill tone={event.level === "error" ? "danger" : event.level === "success" ? "success" : "neutral"} label={event.kind === "terminalHandoff" ? event.state === "succeeded" ? "Opened" : "Not opened" : event.state} />
                  {#if event.outcome?.retryable && ["preview", "provision", "deploy", "refresh", "down"].includes(event.kind)}
                    <button
                      class="secondary compact"
                      disabled={Boolean(activeOperationId) || (event.kind !== "refresh" && !projectContractReady) || (Boolean(event.environmentBinding) && event.environmentBinding !== "current")}
                      title={event.environmentBinding && event.environmentBinding !== "current" ? "Select the operation's original environment before retrying" : undefined}
                      onclick={() => retryProjectOperation(event)}
                    >Retry</button>
                  {/if}
                </div>
              {/each}
            </div>
          {:else}
            <section class="resource-state" aria-label="Project resources">
              <div class="section-toolbar">
                <div><h2>Services and Azure resources</h2><p>Current state returned by <code>azd show --output json</code> for {selectedProject.environment ?? "the active environment"}.</p></div>
                <button class="secondary" disabled={environmentConfigurationBusy || environmentBusy} onclick={refreshSelectedProject}><Icon name="refresh" size={14} /> Refresh</button>
              </div>
              {#if projectState}
                <div class="resource-summary" aria-label="Resource summary">
                  <div><strong>{workspaceServices.length}</strong><span>Service{workspaceServices.length === 1 ? "" : "s"}</span></div>
                  <div><strong>{workspaceEndpointCount}</strong><span>Public endpoint{workspaceEndpointCount === 1 ? "" : "s"}</span></div>
                  <div><strong>{workspaceResourceCount}</strong><span>Azure resource{workspaceResourceCount === 1 ? "" : "s"}</span></div>
                </div>
                {#if workspaceServices.length > 0}
                  <div class="project-resource-grid">
                    {#each workspaceServices as service}
                      <article class="project-resource-service">
                        <header>
                          <div><h3>{service.name}</h3>{#if service.projectPath}<small>{service.projectPath}</small>{/if}</div>
                          {#if service.language}<StatusPill tone="neutral" label={service.language} />{/if}
                        </header>
                        <div class="resource-endpoint">
                          <span>Public endpoint</span>
                          {#if service.endpoint}
                            <code title={service.endpoint}>{service.endpoint}</code>
                            <button class="secondary compact" onclick={() => openProjectUrl(service.endpoint)}>Open endpoint</button>
                          {:else}
                            <p>No public endpoint returned.</p>
                          {/if}
                        </div>
                        <div class="azure-resource-list">
                          <div class="azure-resource-list-title"><strong>Azure resources</strong><span>{service.resources.length}</span></div>
                          {#if service.resources.length === 0}
                            <p>No resource IDs were returned for this service.</p>
                          {/if}
                          {#each service.resources as resource}
                            <div class="azure-resource-row">
                              <div><strong>{resource.name}</strong><span>{resource.type}</span><small>{resource.resourceGroup}</small></div>
                              <button class="secondary compact" aria-label={`Open ${resource.name} in Azure`} onclick={() => openProjectUrl(resource.portalUrl)}>Open in Azure</button>
                            </div>
                          {/each}
                        </div>
                      </article>
                    {/each}
                  </div>
                {:else}
                  <div class="callout info"><Icon name="cloud" size={17} /><div><strong>No service records were returned</strong><p>This can be normal for infrastructure-only templates. The raw azd state remains available below.</p></div></div>
                {/if}
                <details class="raw-project-state">
                  <summary>Raw azd state</summary>
                  <pre>{JSON.stringify(projectState, null, 2)}</pre>
                </details>
              {:else}
                <div class="callout warning"><Icon name="warning" size={17} /><div><strong>Project state is unavailable</strong><p>Refresh after confirming this folder and environment can be read by <code>azd show</code>. Details are available in Output.</p></div></div>
              {/if}
            </section>
          {/if}
        {:else}
          <div class="page-header"><div><span class="eyebrow">LOCAL WORKSPACES</span><h1>Projects</h1><p>Environments, deployments, and Azure resources managed through azd.</p></div><button class="primary" onclick={() => openLocalProject(false)}><Icon name="folder" size={16} /> Open local project</button></div>
          <div class="table-card">
            <div class="table-header"><span>Project</span><span>Environment</span><span>Revision</span><span>Last activity</span><span>Status</span></div>
            {#each data.projects as project}
              <button class="table-row" onclick={() => openProjectWorkspace(project)}>
                <span><strong>{project.name}</strong><small>{project.path}</small></span>
                <span>{project.environment}</span><code>{project.revision}</code><span>{project.lastOperation}</span>
                <StatusPill tone={project.state === "ready" ? "success" : "warning"} label={project.state === "prepared" ? "Prepared, deployment not observed" : project.state} />
              </button>
            {/each}
          </div>
        {/if}
      </section>
    {:else if activeNav === "connections"}
      <section class="page">
        <div class="page-header"><div><span class="eyebrow">AUTHENTICATION</span><h1>Connections</h1><p>See which Azure tools are connected without sharing or storing their tokens.</p></div><button class="secondary" onclick={checkConnections}><Icon name="refresh" size={15} /> Check all</button></div>
        <div class="callout info"><Icon name="connections" size={18} /><div><strong>Credentials stay with each tool</strong><p>Sign-in uses the tool’s native broker or system browser flow. This app retains status only.</p></div></div>
        {#if tenantMismatch}<div class="callout warning"><Icon name="warning" size={18} /><div><strong>Tenant mismatch detected</strong><p>Connected tools are using different tenants. Reconnect them before starting a deployment that requires multiple providers.</p></div></div>{/if}
        <div class="connection-grid">
          {#each data.connections as connection}
            <article class="connection-card">
              <div class="row"><h2>{connection.name}</h2><StatusPill tone={connection.state === "connected" ? "success" : connection.state === "expired" ? "warning" : connection.state === "checking" ? "neutral" : "danger"} label={connection.state} /></div>
              <p>{connection.account ?? "No active account detected"}</p>
              <dl><div><dt>Tenant</dt><dd>{connection.tenantId ?? "—"}</dd></div><div><dt>Subscription</dt><dd>{connection.subscriptionName ?? "—"}</dd></div><div><dt>Expires</dt><dd>{connection.expiresOn ? new Date(connection.expiresOn).toLocaleString() : "—"}</dd></div><div><dt>Credential owner</dt><dd>{connection.name}</dd></div>{#if connection.id === "graphPowerShell"}<div><dt>Granted scopes</dt><dd title={connection.grantedScopes?.join(", ")}>{connection.grantedScopes?.length ? connection.grantedScopes.join(", ") : "—"}</dd></div>{/if}</dl>
              <button class="secondary full-width" onclick={() => connect(connection)}>{connection.state === "connected" ? "Reconnect" : "Connect"}</button>
              {#if connection.id === "azureCli" || connection.id === "azPowerShell"}
                <VisibleProfiles providerId={connection.id} contextKey={`${connection.account}:${connection.tenantId}:${connection.subscriptionId}:${connection.state}`} />
              {/if}
            </article>
          {/each}
        </div>
      </section>
    {:else if activeNav === "tools"}
      <section class="page">
        <div class="page-header"><div><span class="eyebrow">PREREQUISITES</span><h1>Tools and modules</h1><p>Detect local versions and use vetted per-user installation paths where available.</p></div><button class="secondary" onclick={checkTools}><Icon name="refresh" size={15} /> Check all</button></div>
        <div class="table-card tool-table">
          {#each data.tools as tool}
            <div class="tool-row">
              <div class={`state-icon ${tool.state}`}><Icon name={tool.state === "ready" ? "check" : "tools"} size={16} /></div>
              <div><strong>{tool.name}</strong><span>{tool.kind === "powershellModule" ? "PowerShell module" : "Command-line tool"}{tool.executablePath ? ` · ${tool.executablePath}` : ""}</span></div>
              <div><small>Installed</small><span>{tool.installedVersion ?? "Not found"}</span>{#if tool.updateAvailable && tool.latestVersion}<small>Latest {tool.latestVersion}</small>{/if}</div>
              <div><small>Required</small><span>{tool.minimumVersion ?? "Any"}</span></div>
              <StatusPill tone={tool.updateAvailable ? "warning" : tool.state === "ready" ? "success" : "warning"} label={tool.updateAvailable ? "update available" : tool.state} />
              {#if tool.updateAvailable && tool.installCommand}
                <button class="secondary" onclick={() => copyText(tool.installCommand!)}>Copy update preview</button>
              {:else if tool.state !== "ready"}
                {#if tool.canInstall}<button class="secondary" onclick={() => requestToolInstall(tool)}>Review install</button>{:else}<button class="secondary" disabled={!tool.documentationUrl} onclick={() => openProjectUrl(tool.documentationUrl)}>View instructions</button>{/if}
              {/if}
            </div>
          {/each}
        </div>
      </section>
    {:else}
      <section class="page settings-page">
        <div class="page-header"><div><span class="eyebrow">PREFERENCES</span><h1>Settings</h1><p>Appearance, navigation, catalog sources, and privacy boundaries.</p></div></div>
        <div class="settings-group">
          <h2>Appearance</h2>
          <div class="segmented" role="group" aria-label="Color theme">
            {#each ["system", "dark", "light"] as option}
              <button class={{ active: theme === option }} aria-pressed={theme === option} onclick={() => setTheme(option as typeof theme)}>{option[0].toUpperCase() + option.slice(1)}</button>
            {/each}
          </div>
        </div>
        <div class="settings-group">
          <h2>Catalog sources</h2>
          <div class="setting-row"><div><strong>Bundled catalog</strong><span>Available offline · {data.catalog.entries.filter((entry) => entry.source !== "external").length} pinned templates</span></div><StatusPill tone="success" label="Included with app" /></div>
          {#each data.catalogSources as source}
            <div class="setting-row catalog-source-row">
              <div><strong>{source.label}</strong><span>{source.url} · {data.catalog.entries.filter((entry) => entry.id.startsWith(`external-${source.id}.`)).length} pinned templates</span></div>
              <div class="catalog-source-actions">
                {#if source.requiresReview}<StatusPill tone="warning" label="Review required" />{/if}
                <button class="secondary compact" onclick={() => openCatalogSource(source)}>Review latest</button>
                {#if pendingCatalogRemovalId === source.id}
                  <button class="secondary compact" onclick={() => (pendingCatalogRemovalId = null)}>Cancel</button>
                  <button class="danger compact" onclick={() => removeTrustedCatalog(source)}>Confirm remove</button>
                {:else}
                  <button class="danger compact" onclick={() => (pendingCatalogRemovalId = source.id)}>Remove</button>
                {/if}
              </div>
            </div>
          {/each}
          <button class="secondary" onclick={() => openCatalogSource()}><Icon name="github" size={15} /> Add HTTPS or GitHub source</button>
        </div>
        <div class="settings-group">
          <h2>Privacy</h2>
          <div class="setting-row"><div><strong>Telemetry</strong><span>No usage or deployment telemetry is collected.</span></div><StatusPill tone="neutral" label="Off" /></div>
          <div class="setting-row"><div><strong>Secret storage</strong><span>Tokens and sensitive wizard fields are excluded from app storage and logs.</span></div><StatusPill tone="success" label="Protected" /></div>
        </div>
        <div class="settings-group">
          <h2>Local application data</h2>
          <div class="setting-row">
            <div><strong>Clear saved app state</strong><span>Removes project references, history, drafts, catalog trust, settings, and the app cache. Project folders and CLI credentials remain.</span></div>
            <div class="catalog-source-actions">
              {#if pendingLocalDataClear}
                <button class="secondary compact" disabled={localDataClearing} onclick={() => (pendingLocalDataClear = false)}>Cancel</button>
                <button class="danger compact" disabled={localDataClearing || preflightStarting || interactivePreparing || operationState === "running"} onclick={confirmClearLocalData}>{localDataClearing ? "Clearing…" : "Confirm clear"}</button>
              {:else}
                <button class="danger compact" disabled={preflightStarting || interactivePreparing || operationState === "running"} onclick={() => { pendingLocalDataClear = true; localDataClearError = ""; }}>Clear local data</button>
              {/if}
            </div>
          </div>
          {#if localDataClearError}<p class="inline-error" role="alert">{localDataClearError}</p>{/if}
        </div>
      </section>
    {/if}
  </main>

  {#if outputOpen}
    <OutputPanel
      events={operationEvents}
      {activeOperationId}
      {activeOperationKind}
      maximized={outputMaximized}
      height={outputHeight}
      minimumHeight={minimumOutputHeight}
      maximumHeight={maximumOutputHeight()}
      onCancel={stopOperation}
      onClear={() => (operationEvents = [])}
      onClose={closeOutput}
      onResizeStart={startOutputResize}
      onResizeKeydown={resizeOutputWithKeyboard}
      onToggleMaximize={toggleOutputMaximized}
    />
  {/if}

  <footer class="statusbar">
    <button aria-pressed={outputOpen} onclick={toggleOutput}><Icon name="terminal" size={13} /> {operationState === "running" ? "azd running" : "Output"}</button>
    <div class="status-spacer"></div>
    <button onclick={() => navigate("connections")}><span class={`status-dot ${data.connections.some((c) => c.state === "connected") ? "online" : ""}`}></span>{data.connections.filter((c) => c.state === "connected").length} connected</button>
    <button onclick={() => navigate("projects")}><Icon name="cloud" size={13} /> {selectedProject?.environment ?? data.projects[0]?.environment ?? "No environment"}</button>
    <span>{data.platform}</span>
  </footer>
</div>
{/if}

{#if installPlan && !(nativeRuntime && loading) && !bootstrapFailure}
  <InstallReviewDialog
    plan={installPlan}
    installing={Boolean(installingToolId)}
    onClose={() => (installPlan = null)}
    onConfirm={confirmToolInstall}
    onCopy={copyText}
    onOpenDocumentation={openProjectUrl}
  />
{/if}

{#if commandPaletteOpen && !(nativeRuntime && loading) && !bootstrapFailure}
  <CommandPalette bind:query={commandQuery} {commands} onClose={() => (commandPaletteOpen = false)} />
{/if}

{#if catalogSourceOpen && !(nativeRuntime && loading) && !bootstrapFailure}
  <CatalogSourceDialog
    bind:sourceUrl={catalogSourceUrl}
    preview={catalogPreview}
    error={catalogSourceError}
    onClose={() => (catalogSourceOpen = false)}
    onPreview={previewCatalogSource}
    onTrust={trustCatalogSource}
  />
{/if}
