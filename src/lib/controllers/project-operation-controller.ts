import { cliPilotKind } from "../cli-pilot";
import {
  getOperationHistory,
  getProjectState,
  getProjectTemplate,
  listProjectEnvironments,
  requestExecutionApproval,
  startAzdOperation
} from "../bridge";
import type {
  AcknowledgementProof,
  AzdProjectState,
  CatalogEntry,
  OperationEvent,
  ProjectEnvironment,
  ProjectSummary
} from "../types";

export type ProjectWorkspaceSnapshot = {
  template: Awaited<ReturnType<typeof getProjectTemplate>>;
  state: AzdProjectState | null;
  environments: ProjectEnvironment[];
  history: OperationEvent[];
  currentEnvironment?: string;
  failedSources: number;
};

export function isReviewedDeploymentCheck(entry: CatalogEntry | undefined): boolean {
  return entry?.repository === "https://github.com/nathanmcnulty/azd-reference"
    && entry.subdirectory === "examples/deployment-check"
    && ["043a564f4f3382a2e199e19dc072404252022b2b", "9cd11a6a594ab0b51a4e998345759ee73bebb2d6", "abc6e896620990e68360a63dd14efda66a3f75cd"].includes(entry.commit);
}

export async function loadProjectWorkspace(project: ProjectSummary): Promise<ProjectWorkspaceSnapshot> {
  const [environmentsResult, templateResult] = await Promise.allSettled([
    project.templateId === 'pim-pilot' ? Promise.resolve([]) : listProjectEnvironments(project.path),
    getProjectTemplate(project.path)
  ]);
  if (project.templateId === 'pim-pilot' || !cliPilotKind(project.templateId) && templateResult.status === 'fulfilled' && templateResult.value?.entry.repository.replace(/\.git$|\/$/g, '') === 'https://github.com/nathanmcnulty/azd-pim') {
    return { template: templateResult.status === 'fulfilled' ? templateResult.value : null, state: null, environments: [], history: [], currentEnvironment: project.environment, failedSources: 0 };
  }
  const passiveOverview = project.templateId === "deployment-check"
    || (templateResult.status === "fulfilled" && isReviewedDeploymentCheck(templateResult.value?.entry));
  const environments =
    environmentsResult.status === "fulfilled"
      ? environmentsResult.value
      : project.environment
        ? [{ name: project.environment, dotEnvPath: "", hasLocal: false, hasRemote: false, isDefault: true }]
        : [];
  if (passiveOverview) {
    for (const environment of environments) environment.isDefault = environment.name === project.environment;
  }
  const currentEnvironment = passiveOverview ? project.environment :
    environments.find((environment) => environment.isDefault)?.name ?? project.environment;
  const [stateResult, historyResult] = await Promise.allSettled([
    passiveOverview ? Promise.resolve(null) : getProjectState(project.path, currentEnvironment),
    getOperationHistory(project.path, currentEnvironment)
  ]);
  return {
    template: templateResult.status === "fulfilled" ? templateResult.value : null,
    state: stateResult.status === "fulfilled" ? stateResult.value : null,
    environments,
    history: historyResult.status === "fulfilled" ? historyResult.value : [],
    currentEnvironment,
    failedSources: [stateResult, environmentsResult, historyResult, templateResult].filter(
      (result) => result.status === "rejected"
    ).length
  };
}

export type ProjectAction = "preview" | "up" | "provision" | "deploy" | "refresh" | "down";

export async function startProjectOperation(
  project: ProjectSummary,
  action: ProjectAction,
  snapshotDigest?: string,
  acknowledgementProofs: AcknowledgementProof[] = [],
  isCurrent: () => boolean = () => true
): Promise<string> {
  const requiresApproval = ["preview", "up", "provision", "deploy", "down"].includes(action);
  const environment = project.environment;
  if (requiresApproval) {
    if (!environment?.trim()) {
      throw new Error("Select an environment before starting this lifecycle action.");
    }
    const approval = await requestExecutionApproval({
      acknowledgementProofs,
      action: action as Exclude<ProjectAction, "refresh">,
      projectPath: project.path,
      environment,
      templateId: project.templateId ?? "",
      revision: project.revision,
      snapshotDigest
    });
    if (!isCurrent()) throw new Error("Configuration changed during approval. Review and acknowledge again.");
    return startAzdOperation(action, approval.projectPath, environment, approval.token);
  }
  return startAzdOperation(action, project.path, environment);
}
