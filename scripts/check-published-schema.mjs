import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { setTimeout } from "node:timers/promises";
import Ajv2020 from "ajv/dist/2020.js";
import addFormats from "ajv-formats";

const [commit] = process.argv.slice(2);
if (!/^[0-9a-f]{40}$/.test(commit ?? "") || process.argv.length !== 3) {
  throw new Error("Pass the full 40-character commit SHA of the published main snapshot.");
}

const path = "schemas/azd-gui.schema.json";
const raw = "https://raw.githubusercontent.com/nathanmcnulty";
const latestUrl = `${raw}/azd-gui/main/${path}`;
const pinnedUrl = `${raw}/azd-gui/${commit}/${path}`;
const externalUrl = `${raw}/azd-pim/48bdbadb6a02c06fb4144e616ed9562b905b36ec/azd-gui.json`;

function source(path) {
  return execFileSync("git", ["show", `${commit}:${path}`]);
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

async function download(url) {
  const response = await fetch(url, {
    credentials: "omit",
    redirect: "error",
    signal: AbortSignal.timeout(15_000)
  });
  if (response.status !== 200) throw new Error(`${url} returned HTTP ${response.status}`);
  const contentType = response.headers.get("content-type") ?? "";
  // GitHub raw serves JSON source as text/plain.
  if (!/^(application\/json|text\/plain)(?:\s*;|$)/i.test(contentType)) {
    throw new Error(`${url} returned unexpected content type ${contentType}`);
  }
  const bytes = Buffer.from(await response.arrayBuffer());
  console.log(`HTTP 200 ${contentType} SHA-256 ${sha256(bytes)} ${url}`);
  return { bytes, json: JSON.parse(bytes.toString("utf8")) };
}

function assertMatch(url, actual, expected) {
  if (!actual.equals(expected)) {
    throw new Error(`Published schema drift at ${url}: expected ${sha256(expected)} from ${commit}, got ${sha256(actual)}.`);
  }
}

const expected = source(path);
const pinned = await download(pinnedUrl);
assertMatch(pinnedUrl, pinned.bytes, expected);

// The main alias can lag a push. Retry the exact consumer URL and report every
// failure. Persistent mismatch fails the check against the same main snapshot.
for (let attempt = 1; ; attempt++) {
  try {
    const latest = await download(latestUrl);
    assertMatch(latestUrl, latest.bytes, expected);
    break;
  } catch (error) {
    if (attempt === 4) throw error;
    console.warn(`Attempt ${attempt}/4: ${error.message} Retrying in 15 seconds.`);
    await setTimeout(15_000);
  }
}

const ajv = new Ajv2020({ allErrors: true, strict: true, allowUnionTypes: true });
addFormats(ajv);
const validate = ajv.compile(pinned.json);
const external = await download(externalUrl);
if (external.json.$schema !== latestUrl) {
  throw new Error(`Expected the pinned external template to declare ${latestUrl}.`);
}
for (const [name, manifest] of [
  ...["myworkid", "deployment-check"].map((id) => {
    const path = `catalog/manifests/${id}.json`;
    return [path, JSON.parse(source(path).toString("utf8"))];
  }),
  [externalUrl, external.json]
]) {
  if (!validate(manifest)) {
    throw new Error(`${name}: ${ajv.errorsText(validate.errors)}`);
  }
  console.log(`Validated ${name} against the published schema.`);
}
