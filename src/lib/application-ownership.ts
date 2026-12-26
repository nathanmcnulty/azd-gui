import type { RequirementSelection, RequirementSnapshot } from "./types";
import { requestGraphSession } from "./bridge";
import { invoke, isTauri } from "@tauri-apps/api/core";

export interface ApplicationTarget {
  tenantId: string;
  subscriptionId: string;
  environment: string;
  targetResourceDigest: string;
  sourceContractDigest: string;
  inputsDigest: string;
  objectId: string;
  expectedApplicationId?: string;
}

export interface ApplicationReviewContext extends ApplicationTarget {
  /** Local observation only. Absent for ordinary profiles. */
  reviewSignInVerified?: boolean;
  resourceGroup: string;
  contextDigest: string;
}

export interface ApplicationReviewRequest {
  projectPath: string;
  environment: string;
  contextDigest: string;
}

export type LegacyApplicationContext =
  | { state: "complete"; target: ApplicationTarget; historicalReceipt: HistoricalApplicationOwnershipReceipt }
  | { state: "incomplete" | "blocked" | "pending" | "unproven" | "unsupported" }
  | { state: "eligible"; target: ApplicationReviewContext; enabled: boolean; available: boolean; explicitReview: boolean };

export async function getProjectLegacyApplicationContext(
  projectPath: string, environment: string
): Promise<LegacyApplicationContext | null> {
  if (!isTauri()) return null;
  return invoke("get_project_legacy_application_context", { projectPath, environment });
}

export async function verifyAndSaveLegacyApplication(request: ApplicationReviewRequest): Promise<
  | { outcome: "ownershipRecorded"; historicalReceipt: HistoricalApplicationOwnershipReceipt }
  | { outcome: "declined" | "failedBeforeCommit" | "commitUncertain" }
> {
  if (!isTauri()) throw new Error("Native legacy application verification is unavailable.");
  return invoke("verify_and_save_legacy_application", { request });
}

export type ApplicationVerification =
  | { state: "unknown"; reason: "unavailable" | "providerUnavailable" | "accessDenied" | "incomplete" | "cancelled" }
  | { state: "foreign"; reason: "differentTenant" | "differentOperator" }
  | { state: "mismatch"; reason: "differentObject" | "differentApplication" | "unexpectedProperties" }
  | {
      kind: "verification";
      state: "verified";
      binding: ApplicationReviewReceipt["binding"];
      checkedAt: string;
      verificationDigest: string;
      properties: {
        objectId: string;
        applicationId: string;
        singleTenant: true;
        identifierUriMatches: true;
        accessTokenVersion: 2;
      };
    };

export interface ApplicationReviewReceipt {
  kind: "ownershipReviewDecision";
  binding: ApplicationTarget & {
    provider: "entra-application-registration";
    cloud: "AzureCloud";
    operatorDigest: string;
  };
  applicationId: string;
  verifiedAt: string;
  reviewedAt: string;
  verificationDigest: string;
  receiptDigest: string;
}

export interface HistoricalApplicationOwnershipReceipt {
  kind: "ownershipReceipt";
  binding: ApplicationReviewReceipt["binding"];
  applicationId: string;
  ownershipSource: "created" | "verifiedLegacyMigration" | "explicitlyAdopted";
  verifiedAt: string;
  recordedAt: string;
  verificationDigest: string;
  receiptDigest: string;
}

export async function inspectProjectApplicationOwnershipReceipt(
  request: ApplicationReviewRequest, document: string
): Promise<HistoricalApplicationOwnershipReceipt> {
  if (!isTauri()) throw new Error("Native receipt inspection is unavailable.");
  return invoke("inspect_project_application_ownership_receipt", { request, document });
}

export async function getProjectApplicationOwnershipReceipt(
  request: ApplicationReviewRequest
): Promise<HistoricalApplicationOwnershipReceipt | null> {
  if (!isTauri()) throw new Error("Native ownership receipt lookup is unavailable.");
  return invoke("get_project_application_ownership_receipt", { request });
}

export async function getProjectApplicationReviewContext(
  projectPath: string, environment: string
): Promise<ApplicationReviewContext> {
  if (!isTauri()) throw new Error("Native application review is unavailable.");
  return invoke("get_project_application_review_context", { projectPath, environment });
}

export async function selectProjectApplicationDeployment(
  request: ApplicationReviewRequest
): Promise<{ state: "cancelled" } | { state: "selected"; contextDigest: string }> {
  if (!isTauri()) throw new Error("Native deployment selection is unavailable.");
  return invoke("select_project_application_deployment", { request });
}

export async function verifyProjectApplication(request: ApplicationReviewRequest): Promise<ApplicationVerification> {
  if (!isTauri()) return { state: "unknown", reason: "unavailable" };
  return invoke("verify_project_application_ownership", { request });
}

export async function confirmProjectApplicationReview(
  request: ApplicationReviewRequest, verificationDigest: string
): Promise<ApplicationReviewReceipt> {
  if (!isTauri()) throw new Error("Native review is unavailable.");
  return invoke("confirm_project_application_review", { request, verificationDigest });
}

export type ApplicationAdoptionOutcome =
  | { outcome: "declined" | "failedBeforeCommit" | "commitUncertain" }
  | { outcome: "ownershipRecorded"; historicalReceipt: HistoricalApplicationOwnershipReceipt; receipt: {
      operationId: string;
      scopeDigest: string;
      applicationObjectId: string;
      applicationClientId: string;
      ownershipSource: "explicitAdoption";
      stateSha256: string;
    } };

export async function adoptProjectApplicationOwnership(
  request: ApplicationReviewRequest, receiptDigest: string
): Promise<ApplicationAdoptionOutcome> {
  if (!isTauri()) throw new Error("Native application adoption is unavailable.");
  return invoke("adopt_project_application_ownership", { request, receiptDigest });
}

type CheckpointResult = "unchanged" | "matchesProjection";
export interface ApplicationCheckpointInspection {
  result: CheckpointResult;
  bytes: number;
  checkpointSha256: string;
}

export async function hasPendingApplicationCheckpoint(projectPath: string, environment: string): Promise<boolean> {
  return isTauri() && invoke("has_pending_application_checkpoint", { projectPath, environment });
}

export async function inspectPendingApplicationCheckpoint(
  projectPath: string, environment: string
): Promise<ApplicationCheckpointInspection | null> {
  if (!isTauri()) throw new Error("Native checkpoint inspection is unavailable.");
  return invoke("inspect_pending_application_checkpoint", { projectPath, environment });
}

export async function resolvePendingApplicationCheckpoint(projectPath: string, environment: string): Promise<CheckpointResult | null> {
  if (!isTauri()) throw new Error("Native checkpoint resolution is unavailable.");
  return invoke("resolve_pending_application_checkpoint", { projectPath, environment });
}

export async function signInForApplicationReview(
  projectPath: string, environment: string, account: string, clientId: string
): Promise<void> {
  if (!isTauri()) throw new Error("Native application review sign-in is unavailable.");
  const selection: RequirementSelection = { projectPath, environment };
  const snapshot = await invoke<RequirementSnapshot>("get_effective_requirements", { ...selection });
  await requestGraphSession(selection, snapshot, account, clientId);
}
