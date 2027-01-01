import automationBaselineLock from "../../catalog/component-locks/maester-azureautomation-065d4caa.json";
import automationSchemaOneLock from "../../catalog/component-locks/maester-azureautomation-v1.json";
import containerJobBaselineLock from "../../catalog/component-locks/maester-containerappjob-402a999d.json";
import containerJobLock from "../../catalog/component-locks/maester-containerappjob.json";
import deploymentCheckLock from "../../catalog/component-locks/deployment-check.json";
import legacyMaesterAutomationLock from "../../catalog/component-locks/maester-automation.json";
import maesterAutomationLock from "../../catalog/component-locks/maester-azureautomation.json";
import previousMaesterAutomationLock from "../../catalog/component-locks/maester-azureautomation-previous.json";
import pimPilotLock from "../../catalog/component-locks/pim-pilot.json";
import type { CatalogEntry } from "./types";

// Each bundled lock is a byte-for-byte snapshot from its exact reviewed template.
const reviewedLocks = [
  {
    id: "maester-automation",
    repository: "https://github.com/nathanmcnulty/azd-maester-azureautomation",
    commit: "065d4caa99e02281a8480c99a450defb9ad0d2ea",
    subdirectory: undefined,
    lock: automationBaselineLock
  },
  {
    id: "maester-containerappjob",
    repository: "https://github.com/nathanmcnulty/azd-maester-containerappjob",
    commit: "402a999d7cfdfb1e90f269b1f3fbd7855088a4df",
    subdirectory: undefined,
    lock: containerJobBaselineLock
  },
  {
    id: "maester-automation",
    repository: "https://github.com/nathanmcnulty/azd-maester-azureautomation",
    commit: "5c17b3b92711df7cd6669648894aa205b731540b",
    subdirectory: undefined,
    lock: automationSchemaOneLock
  },
  {
    id: "maester-containerappjob",
    repository: "https://github.com/nathanmcnulty/azd-maester-containerappjob",
    commit: "8af8e1074ef01f56de458fce9e7f22f5925d5df4",
    subdirectory: undefined,
    lock: containerJobLock
  },
  {
    id: "deployment-check",
    repository: "https://github.com/nathanmcnulty/azd-reference",
    commit: "043a564f4f3382a2e199e19dc072404252022b2b",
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
    commit: "691100f37460b36df45109d03468769762ce1955",
    subdirectory: undefined,
    lock: maesterAutomationLock
  },
  {
    id: "maester-automation",
    repository: "https://github.com/nathanmcnulty/azd-maester-azureautomation",
    commit: "0cb0ec7178c9dc442952669c074ac9de88a6ebc5",
    subdirectory: undefined,
    lock: maesterAutomationLock
  },
  {
    id: "maester-automation",
    repository: "https://github.com/nathanmcnulty/azd-maester-azureautomation",
    commit: "b0e2c791e567dde86cff5effb903b040fc663b06",
    subdirectory: undefined,
    lock: previousMaesterAutomationLock
  },
  {
    id: "deployment-check",
    repository: "https://github.com/nathanmcnulty/azd-reference",
    commit: "abc6e896620990e68360a63dd14efda66a3f75cd",
    subdirectory: "examples/deployment-check",
    lock: deploymentCheckLock
  },
  {
    id: "deployment-check",
    repository: "https://github.com/nathanmcnulty/azd-reference",
    commit: "9cd11a6a594ab0b51a4e998345759ee73bebb2d6",
    subdirectory: "examples/deployment-check",
    lock: deploymentCheckLock
  },
  {
    id: "pim-pilot",
    repository: "https://github.com/nathanmcnulty/azd-pim",
    commit: "13e2a5a9e6e672d26db5995de7dd397e1fce0a6c",
    subdirectory: undefined,
    lock: pimPilotLock,
    updateGuideUrl: "https://github.com/nathanmcnulty/azd-pim/blob/13e2a5a9e6e672d26db5995de7dd397e1fce0a6c/docs/component-updates.md"
  }
];

export function reviewedCatalogComponentSnapshot(entry: CatalogEntry) {
  if (entry.source !== "bundled" || entry.trusted !== true) return undefined;
  return reviewedLocks.find((snapshot) =>
    snapshot.id === entry.id && snapshot.repository === entry.repository &&
    snapshot.commit === entry.commit && snapshot.subdirectory === (entry.subdirectory ?? undefined)
  );
}
