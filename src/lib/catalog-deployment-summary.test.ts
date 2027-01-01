import { expect, it } from "vitest";
import { deploymentFacts } from "./catalog-deployment-summary";
import { bundledCatalog } from "./mock-data";

it.each([
  ["maester-automation", "065d4caa99e02281a8480c99a450defb9ad0d2ea", "Automation Account"],
  ["maester-azuredevops", "0d4c405ef96ffc4c623ac5d5bc4bb3432086fef8", "Azure DevOps pipeline"],
  ["maester-containerappjob", "402a999d7cfdfb1e90f269b1f3fbd7855088a4df", "Container Apps job"],
  ["maester-functionapp", "65472c3e4fa94e4b85f5c59698bd6f0689afdb2f", "timer-triggered Function App"]
])("keeps the %s deployment summary attached to the reviewed revision", (id, revision, resources) => {
  const entry = bundledCatalog.entries.find((item) => item.id === id);
  expect(entry?.commit).toBe(revision);
  expect(deploymentFacts(entry)?.resources).toContain(resources);
});
