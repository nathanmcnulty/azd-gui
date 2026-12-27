import deploymentCheckLock from "../../catalog/component-locks/deployment-check.json";
import legacyMaesterAutomationLock from "../../catalog/component-locks/maester-automation.json";
import maesterAutomationLock from "../../catalog/component-locks/maester-azureautomation.json";
import pimPilotLock from "../../catalog/component-locks/pim-pilot.json";
import type { CatalogEntry } from "./types";

// Each bundled lock is a byte-for-byte snapshot from its exact reviewed template.
const reviewedLocks = [
  {
    id: "deployment-check",
    repository: "https://github.com/nathanmcnulty/azd-reference",
    commit: "abc6e896620990e68360a63dd14efda66a3f75cd",
    subdirectory: "examples/deployment-check",
    lock: deploymentCheckLock
  },
  {
    id: "maester-automation",
    repository: "https://github.com/nathanmcnulty/azd-maester",
    commit: "1cbaf9064a6ac4c61dd175bf2f61ca08367de0ff",
    subdirectory: "automation-account",
    lock: legacyMaesterAutomationLock
  },
  {
    id: "maester-automation",
    repository: "https://github.com/nathanmcnulty/azd-maester-azureautomation",
    commit: "b0e2c791e567dde86cff5effb903b040fc663b06",
    subdirectory: undefined,
    lock: maesterAutomationLock
  },
  {
    id: "pim-pilot",
    repository: "https://github.com/nathanmcnulty/azd-pim",
    commit: "88dd0144e76477ce8cb5136f505b2c4f476603a8",
    subdirectory: undefined,
    lock: pimPilotLock,
    updateGuideUrl: "https://github.com/nathanmcnulty/azd-pim/blob/88dd0144e76477ce8cb5136f505b2c4f476603a8/docs/component-updates.md"
  }
];

export function reviewedCatalogComponentSnapshot(entry: CatalogEntry) {
  if (entry.source !== "bundled" || entry.trusted !== true) return undefined;
  return reviewedLocks.find((snapshot) =>
    snapshot.id === entry.id && snapshot.repository === entry.repository &&
    snapshot.commit === entry.commit && snapshot.subdirectory === (entry.subdirectory ?? undefined)
  );
}
