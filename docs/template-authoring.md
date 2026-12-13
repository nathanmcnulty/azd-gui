# Guided template metadata

Keep infrastructure, hooks, and optional-component behavior in the template. An `azd-gui.json` describes inputs and required tools; it does not supply executable commands or authorize deployment. The schema is [azd-gui.schema.json](../schemas/azd-gui.schema.json).

## Public manifest schema

The canonical latest URL is
`https://raw.githubusercontent.com/nathanmcnulty/azd-gui/main/schemas/azd-gui.schema.json`.
It follows the schema checked into azd-gui's public `main` branch.
For reproducible validation, use the same path with a full azd-gui commit SHA
in place of `main`. Both URL forms support anonymous HTTPS GET.

For example, save this as `azd-gui.json` at the root of an external template
and open it in VS Code with JSON schema downloads enabled:

```json
{
  "$schema": "https://raw.githubusercontent.com/nathanmcnulty/azd-gui/b7caa050e995223e86af806fb8057d327df6c9ee/schemas/azd-gui.schema.json",
  "schemaVersion": "1.0",
  "prerequisites": [],
  "connections": [],
  "configuration": { "groups": [] }
}
```

`schemaVersion` selects the manifest contract understood by the GUI. The commit
in the URL selects the exact schema bytes an editor or validator uses. Choose
a schema commit and GUI version that both support the manifest features you
use. The latest schema should continue to accept manifests valid under the
currently supported versions. Introduce incompatible changes under a new
manifest version with an explicit migration and a documented immutable URL.
Keep existing consumers on their working pin until their manifest and minimum
GUI version are ready to migrate. The schema's internal `$id` identifies the
schema to validators. Use the GitHub raw URLs for downloads.

Existing templates using the canonical latest URL can keep that reference.
Bundled sidecars can use checkout-relative schema paths for offline authoring.

### Check the published bytes

In a GUI checkout with dependencies installed, run:

```sh
git fetch --no-tags https://github.com/nathanmcnulty/azd-gui.git refs/heads/main
node scripts/check-published-schema.mjs "$(git rev-parse FETCH_HEAD)"
npm test -- src/lib/schema.test.ts
```

The manual CI workflow runs the publication check with a fresh snapshot of the
public `main` base, including when dispatched from a proposed change. It
compares both anonymous raw responses byte-for-byte to that revision and
validates representative bundled manifests from that revision and a pinned
external PIM template. The ordinary frontend tests validate the checked-out
candidate schema and its fixtures. After merging a schema change, run the
publication check again on `main`. If the raw alias is still cached after the
bounded retries, or `main` moved during the check, fetch a fresh snapshot and
rerun. Persistent mismatches fail validation.

## Optional feature requirements

Prerequisites, connections, and registered permission checks can declare a boolean condition:

```json
"condition": { "field": "includeExchange", "equals": true }
```

With `schemaVersion: "1.0"`, the controller must be a non-sensitive boolean configuration field with a boolean default, outside conditional fields/groups. Version `1.1` also supports declared select options and conditional Graph scope groups; see [conditional requirements](conditional-requirements.md). Feature groups containing these controllers appear before tools and connections so administrators can make the choices that determine readiness. Other configuration groups retain their normal placement after environment selection.

The GUI recalculates tools, connections, and read-only checks after edits or profile application, invalidates review/preview, and ignores stale check results. One native snapshot binds the effective set to source, environment, target and controller values. Native preparation uses submitted values; existing-project lifecycle commands reread the selected environment before checks and immediately before launch. Boolean values must be literal `true` or `false`; absent values use the declared default. These reads do not lock out external editors or freeze files after a process starts.

Keep requirements needed by baseline setup unconditional. The Maester contract gates its host `ExchangeOnlineManagement` module on Exchange coverage and a dashboard-specific Graph reachability check on the dashboard option. ARM and Graph baseline access remain required even for the Minimal pilot profile. Read-only checks do not prove write, role-assignment, or consent authority. Templates must implement the same feature choices themselves.

The exact source-to-question review for the bundled candidate is recorded in
[Maester Automation Account qualification](maester-automation-qualification.md).
It includes baseline roles, optional tenant changes, cost drivers, redeployment
behavior, evidence, cleanup, and the limits of the pinned source boundary.

## Security group input

Set `"lookup": "securityGroup"` on a non-sensitive `entraObject` field to offer a name-prefix search alongside manual GUID entry. Maester's optional dashboard uses this for its allowed security group. Unknown lookup names and lookups on other field types are rejected.

The deployment wizard searches only after an explicit administrator action and after a tenant/subscription is selected. It verifies the cached Azure CLI account and Graph organization against that target, queries public-cloud Microsoft Graph for security-enabled groups, and shows at most 25 names and IDs. Names are not unique: the administrator must explicitly select a result. Refine the prefix when more matches exist. Changing the Azure target clears these fields, including manually entered IDs; changing a search discards stale results.

Search uses existing Azure CLI authentication and directory read access. It never signs in, grants permissions, changes membership, or proves deployment authority. Failures preserve manual ID entry. The existing-project configuration editor currently offers manual entry only. Search results are not saved; the selected ID becomes ordinary template configuration.

## Recommendation profiles

Profiles are optional starting points that an administrator explicitly applies. Keep existing template defaults unchanged. Explain permission, resource, and operational consequences in each profile description; do not claim that a smaller deployment needs no administrative permissions.

```json
"recommendationProfiles": [{
  "id": "minimal-pilot",
  "title": "Minimal pilot",
  "description": "Disable optional service integrations. Baseline identity permissions still apply.",
  "values": {
    "includeExchange": false,
    "permissionProfile": "Minimal"
  }
}]
```

Keys in `values` are declared configuration **field IDs**, not environment variable names. Values must match field types and allowed options. Profiles cannot set secrets, sensitive fields, or standard target/source controls. Applying a profile preserves unrelated values and invalidates previous wizard review. Administrators can adjust the resulting choices before preparation.

## External catalog sidecars

Each external catalog entry with a `manifest` sidecar must also declare `manifestSha256`. Calculate it from the exact UTF-8 file bytes that will be served, including whitespace and line endings; publishing a reformatted file requires a new digest.

```powershell
(Get-FileHash -LiteralPath ./manifests/sample.json -Algorithm SHA256).Hash.ToLowerInvariant()
```

The GUI checks the digest before parsing and retains the accepted contract for preparation. The sidecar must remain on the catalog's exact HTTPS host and port. A digest without a sidecar is invalid. Bundled manifests and manifests embedded in an inspected local or pinned GitHub template do not use this external-sidecar field.

For new external-gallery preparation, embed the exact sidecar bytes as `azd-gui.json` at the selected template root (inside `subdirectory` when specified). The GUI verifies this file's digest in the pinned checkout and compares the parsed effective contract, including interactive hooks discovered in `azure.yaml`, with the reviewed sidecar. Missing, mismatched, or understated contracts stop preparation before creating the destination, registering a project, or initializing with azd. The verified checkout is retained for initialization. A gallery with no sidecar can still be browsed but cannot prepare through this route; inspect its repository directly instead.

This binds the new preparation's reviewed metadata to the fetched pinned revision. It does not authenticate the publisher or prove that the template implements every declaration correctly. Review the immutable template commit and its hooks. Existing project registrations are not retroactively verified, and prepared working trees remain mutable. The temporary checkout is not protected against a hostile process running as the same local user or administrator. Old external contracts without a digest require a fresh catalog review.

| Project state | Review evidence | Current files |
| --- | --- | --- |
| Bundled | Included app entry and persisted reviewed snapshot | Mutable; not compared with the snapshot. |
| External pinned | Exact revision and reviewed sidecar digest | Mutable; recovery requires reviewing and adding the exact revision. |
| Locally copied | Locally inspected contract snapshot | Mutable; no generic working-tree hash is maintained. |
| Reopened mutable | Saved repository, revision, and local-consistency digest | Mutable; preview, provision, deploy, up, and down require the valid persisted snapshot. Use the external terminal for independent cleanup while re-reviewing. |

## Interactive hooks

Declare `requiresInteractiveTerminal` when lifecycle scripts require prompts. Local and direct GitHub inspection also detect interactive project, service, and infrastructure-layer hooks from parsed YAML and preserve that requirement when the project is reopened. The GUI routes these templates to approved preparation and an external terminal; it does not treat terminal launch as successful deployment.
