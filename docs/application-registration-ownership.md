# Application registration ownership evidence

This provisional internal contract is the first local slice of #59 and the
input to #161. It defines one host-owned verifier for an existing Entra
application registration. The ownership path must keep the template's CLI
validation authoritative. The local review path uses the contract with an offline transport boundary.

## Verification

The registered provider declaration names a field containing the exact
application **object ID**. The optional application ID field identifies the
client ID the operator expects to find. Both fields must resolve from the
reviewed source to non-sensitive stable UUID values. The provider owns the
single application read and its credentials. Display names are presentation
only. The contract carries field names and has no endpoint or executable input.

The first fixture models azd-pim's revocation application
`AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID` and
`AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID`. The expected verified properties
for this slice are one exact object ID and application ID, single-tenant
audience, the template's derived identifier URI matching, and access-token
version 2. A legacy record with only an object ID can be matched by that exact
ID and its safe app ID then projected from the verified result. A client-ID-only
fallback is outside the first GUI verifier. The CLI retains its current guards.

Bind a result to the verified public cloud, tenant and operator, the exact
subscription, intended target resource and environment, reviewed source and
normalized current inputs. The native host supplies those bindings. Use
`foreign` for a different verified tenant or operator, `mismatch` for changed
object or expected properties, and `unknown` for cancelled, denied,
unavailable or incomplete reads. Unverified results carry a fixed reason and
omit observed foreign identifiers, raw Graph data and proof fields. The safe
verified projection carries UUIDs, Boolean comparisons and token version.
It never contains the actual identifier or callback URI.

## Offline application lookup

The native verifier constructs one Graph v1.0 GET for the saved application
object ID. It selects id, appId, signInAudience, identifierUris, and api.
The owned transport must attest the authorized tenant and operator before
and after the read. The single-object response must identify the application
resource type. The projection rejects collection responses, service
principals, agent identity blueprints, and unsupported shapes.
See [Microsoft Graph Get application](https://learn.microsoft.com/en-us/graph/api/application-get?view=graph-rest-1.0).

The pinned azd-pim producer derives the expected URI as
api://{workflowHost}/{applicationId}. The native verification needs a
workflow DNS host independently bound to the saved deployment target.
An unavailable host keeps verification unavailable, including when the
Graph body contains a plausible URI. Confirmation consumes the pending verification once and checks the same
host again. Any failed recheck requires another verification.
See [the pinned azd-pim producer](https://github.com/nathanmcnulty/azd-pim/blob/97054a7c8bb67c4a4de52caccb68442c1e1ce769/scripts/AzdPim.Optional.psm1#L562-L587).

An explicit null requestedAccessTokenVersion has effective version 1,
which mismatches this provider's required version 2. An omitted version
or api projection leaves verification incomplete.
See [the Microsoft Graph apiApplication contract](https://learn.microsoft.com/en-us/graph/api/resources/apiapplication?view=graph-rest-1.0).

The owned Windows worker implements this read as a fixed application action.
It requires a completed session probe, the same tenant and operator, an
existing credential for that identity, and Application.Read.All in both the
configured and observed delegated scopes. It sends one GET with a ten-second
deadline and accepts at most 8 KiB of a successful response. The native verifier
consumes that response and exposes only the documented safe evidence.

For a general-purpose binding that explicitly requests Application.Read.All,
the worker retains the credential it already validated through the protected
probe. The application lookup rechecks its current validity and uses it in
that worker, without acquisition or refresh. It clears the retained result
when the worker closes. The PIM-specific worker purposes cannot use this path.

## Existing deployment review before azd

For an enabled saved review, **Verify existing application** first invokes
`select_project_application_deployment`. Its only request fields are
`projectPath`, `environment` and the displayed `contextDigest`. The Linux x64
host checks the registered path and selected environment in its database,
then checks the digest against the revision captured at ticket reservation.
A native GTK dialog on the main window asks for one full ARM
deployment resource ID, with cancellation as the default.
The picker has no default from reports, saved variables, the azd locator or
renderer state. Names, URLs, queries and IDs outside the selected resource
group are rejected. There is no search or latest-deployment fallback.

Before displaying the picker, the host checks the exact registered template
against its trusted bundled entry and immutable azd-pim revision. The manifest
must opt into the typed GUI-only fields. The host requires exactly one saved
`AZD_GUI_PIM_REVIEW_ENABLED=true` and the two distinct saved review IDs.
It resolves the saved requirements and acquires the completed scoped Graph
worker under the same registry lock used for local status, checking
its approved scopes, tenant, account, verified principal and generation.
The picker reuses the verified Graph credential. The owned worker may silently
acquire the separately consented ARM `user_impersonation` credential for the
same account. Only the sign-in action opens the browser for authentication.

The ID is an untrusted locator. Authenticated ARM reads check the enabled
subscription and tenant, exact succeeded deployment, workflow output, workflow
resource ID, managed identity and projected callback host. The owned Graph
read checks both application IDs and the registration properties against that
host. The native confirmation displays the verified selection. Acceptance
repeats the reads and checks the saved input snapshot, source and selection
revision, worker and principal again. A single-use ticket expires after five
minutes. A cancelled, replaced or stale attempt cannot install a selection.

The command returns only `{"state":"cancelled"}` or
`{"state":"selected","contextDigest":"…"}`. Errors, including a pending
recovery, return a generic refusal. The panel reloads local status and requires
the new digest, unchanged target and verified scoped sign-in before calling
`verify_project_application_ownership`. Cancellation also reloads the spent
context. Recording a decision still requires separate acknowledgement.
The installed selection grants no checkpoint write or lifecycle action.
The wizard receives no ticket, credential or deployment capability.
The host validates the request and rechecks the saved binding, worker and
review revision before reserving a ticket. A rejected request leaves the
current review intact. Reservation spends the old review even if the user
later cancels. The environment and operation guards cover both dialogs.
Installation holds the review lock, Graph registry and ARM lease in that order.

The GTK picker and selection confirmation share the remaining five-minute
ticket lifetime. Worker revocation and ticket invalidation wake the host
directly. The host also rechecks saved inputs once per second while waiting
and again on response. Revocation, detected drift, request cancellation or
expiry releases the guards and signals the GTK main thread to dismiss the
dialog. Parent destruction, Escape and closing the window cancel the interaction.
Only an
explicit affirmative response received before expiry can proceed. Adoption
and journal resolution use the same dialog lifetime rules with their own
original review and inspection deadlines.

The bundled **Existing PIM application ownership** profile pins the shipping
PIM source and opts in to the Linux x64 native picker. It refuses generic
deploy, provision, preview and teardown. Ordinary PIM profiles retain their
existing lifecycle admission.

The prior-deployment reader uses the same process-owned MSAL application
and account as the verified Graph session. It silently requests only
`https://management.azure.com/user_impersonation`. Existing delegated
permission is required. The worker compares the ARM authentication result's
home account, tenant and local subject to the verified Graph result, which
was independently matched to Graph `/me?$select=id`. Tokens remain inside
that process. A missing scope, interaction requirement, or changed identity
invalidates the review.

The native lease is exclusive to the exact saved subscription and verified
worker generation. It checks currentness at dispatch and again after the
response. The worker exposes exactly four fixed HTTPS operations for the
subscription, identified resource-group deployment, Logic workflow, and
manual trigger callback metadata. The successful archived deployment must
contain both `AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID` and
`AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID` matching the saved environment.
A missing or different archived principal blocks before the live workflow
read, including when an older deployment names the same resource ID after
the workflow was recreated. The current workflow principal must also match
before the reader requests callback metadata. The worker bounds and projects
the response. It never returns the callback signature or gives the renderer
the authority to specify a URL.

The ignored Linux x64 test
`saved_pilot_selection_reaches_verifier_without_writes` uses only the
test-only `arm::offline` issuer, synthetic dialog responses and the offline
Graph worker. It checks cancellation, stale and revoked inputs and a held
review against the database, WAL, saved environment and operation history.
Run it with explicit ignored-test inclusion alongside the existing typed
review and ARM lease tests. It provides no live tenant or platform qualification.

## Explicit adoption transaction

The lifecycle runner has no adoption decision or checkpoint capability.
The reviewed deployment producer is restricted to the offline Windows
fixture. Generic Graph hooks remain blocked. Neither an azd deployment
locator nor a serialized UI review can start an adoption.

The registered confirmation command returns only the public review fields.
The host retains the complete receipt and its single-use random handle.
Starting another verification or invalidating the selection discards them.
The displayed receipt digest and review context can reject stale actions.
They cannot reconstruct a receipt or authorize an adoption. The registered
adoption command hands the stored receipt to its private native transaction
on the first matching attempt,
including refusal or contention. It excludes GUI operations and environment edits and takes a
nonblocking lock on the existing private `.azure` directory. The host keeps
the lock through checkpoint readback. The PIM writer separately locks the
project root. No lock file, operation history, requirements snapshot or
lifecycle process is needed.

The host rechecks the canonical registered target, saved selection, exact
ARM evidence and Graph application before and after the native dialog.
The original worker and generation must still be active. The dialog names
the exact application, operator, workflow, managed identity, source,
environment, checkpoint digest or absence, deadline and operation nonce.
Only the affirmative action permits the private checkpoint call.

The four staged checkpoint files are pinned by length and SHA-256 to azd-pim
`681073e4ac4204c43bd6de2ef662fd2c6328ce9d` ([PIM PR #47](https://github.com/nathanmcnulty/azd-pim/pull/47)).
The staged producer revision is independent of the existing saved-review
catalog binding and the embedded core pilot.
GUI qualification uses the four exact files from the merged PIM main tree.
An exact main ancestor and matching file hashes are prerequisites for
production admission. The synthetic runtime and coordinator remain offline. The synthetic
saved-review fixture retains its separate contract revision so ordinary PIM
projects on the shipping producer revision keep normal lifecycle dispatch.
The in-process contract takes
an immutable decision, a read-only evidence callback and a one-shot Boolean
recheck. The latter compares the whole decision, saved inputs and checkpoint
and consumes authority under the Graph registry lock before staging.
No decision travels via a child environment, renderer or editable script.
Linux x64 qualification requires a canonical owned project, safe ancestors,
private 0700 directories and an absent or single-link 0600 checkpoint.
Normal checkpoint reads and serialized adoption output share an inclusive
1 MiB limit (1,048,576 UTF-8 bytes). The producer rejects larger output
before either callback or staging. Windows persistence is disabled.

Only `ownershipRecorded` yields a scoped receipt after matching the producer
receipt to the actual checkpoint bytes and application record. A refusal
yields `declined`, a known pre-commit failure yields `failedBeforeCommit`,
and ambiguous results yield `commitUncertain`. Ownership recording says
nothing about deployment eligibility, permission grants, activation or delivery.

### Checkpoint validation and recovery

The host projects the only permitted update from the exact pre-dialog bytes.
The PIM 1.1 schema requires the selected tenant and object-valued
`contexts`, `conditionalAccessPolicies`, `appliedRoleRules` and
`pendingRoleRules`. An existing application, ambiguous keys at any depth,
or invalid optional sections block the attempt. For a new checkpoint the
four sections start empty. The host verifies the exact application fields,
identical seven-digit UTC `updatedAt` and `recordedAt` values, and preservation
of unrelated data, including custom extensions. Key order and whitespace
are immaterial. Existing numeric tokens retain their precision. The receipt
must also match the SHA-256 of the actual file.

After acceptance and fresh evidence, the host commits a pending operation
to the GUI SQLite database (schema 7) before invoking the writer. Its key
covers the canonical project path, environment, tenant and both application
IDs. The row contains the operation nonce, the previous file digest or
absence, and a digest of the projected state excluding the two generated
timestamps. It contains no decision, checkpoint contents or authority.
An unresolved row blocks review, confirmation and adoption across restarts
using that database. Removing a project does not clear the row.

Generic connection refresh skips saved application review workers. The
native sign-in probe checks the saved selection after acquiring the worker
transport. Each ARM request and the queued application read require current
review authority, the same worker and compatible saved and checkpoint state.

Switch-off inspection in the disabled review fixture requires a retained
prior deployment, its current verified worker and the original selection
revision. Only the switch may differ. A normal GUI save revokes the worker
and advances the revision before calling azd. A requirements change may
also revoke the worker. After a GUI switch-off or restart the pending marker
therefore remains unresolved. Broader recovery would need a separately
validated read-only authority. The marker alone cannot authorize a read.

Recovery requires two separate native actions. The host uses the current
admission to inspect a pending checkpoint under GUI exclusion and both
directory locks. It retains private evidence for at most five minutes.
After explicit native confirmation it reacquires the locks, checks the same
admission, and repeats the inspection before a conditional journal update. Only the unchanged original or a complete
matching projection permits resolution of that specific nonce. Unsafe,
foreign or malformed files remain blocked. Recovery updates only the GUI
journal. It never writes a checkpoint, returns an ownership receipt or
retries the operation. The retained nonce invalidates stale reviews even
after resolution. Another attempt needs a fresh review and native decision.
Existing ownership blocks a second insertion.

For a legacy oversized checkpoint, a separate read-only inspection admits
1,048,577 through 6,295,552 bytes inclusive. Explicit resolution repeats
inspection and checks the same binding, operation, original and projected
digests, byte count and file SHA-256 before clearing only that pending
marker. Larger files remain blocked. No recovery action raises the ordinary
adoption limit or rewrites the checkpoint.

The Linux x64 native adoption action requires a reviewed installer package at
the application resource directory's `application-adoption` subdirectory.
`powershell-7.6.6/` contains the exact measured distribution, and `producer/`
contains the four pinned source blobs. The native host checks both pins and
uses one private scratch directory under app data. Missing or modified
package files make the action unavailable. To stage the package and a Tauri
config for a qualification build, run the following from the repository root
with an empty, existing staging directory.

```sh
tools/stage-application-adoption.py --tauri-config \
  <pim-checkout> <verified-main-ref> <measured-pwsh-dir> <staging-dir>
npm run tauri -- build --bundles deb --config <staging-dir>/application-adoption.tauri.json
```

The staging tool verifies main ancestry, all four producer blobs and the
PowerShell inventory. The config preserves the bundled catalog and schemas.
Verify the installed package on the standard-user qualification host. The
default build continues to omit the worker package.
The tests use `AZD_GUI_TEST_ADOPTION_PIN_DIR` and
`AZD_GUI_TEST_ADOPTION_PWSH` only in the test build.

The saved-project worker uses a tenant-local public client (`AzureADMyOrg`)
with the desktop redirect `http://localhost`. MSAL opens the operator's system
browser and listens on loopback. The route requires neither a broker nor a
client credential. Enter this registration's client ID for GUI sign-in. Its
delegated Graph scopes are `Application.Read.All` and `User.Read`. An authorized
tenant administrator must consent to `Application.Read.All`. The same MSAL
account must silently acquire the already-consented ARM `user_impersonation`
scope. The worker verifies Graph `/me` and the same tenant-local ARM subject.
The operator needs Azure RBAC to read the subscription, exact deployment and
workflow, and to request the workflow's `listCallbackUrl` metadata. The
worker returns the `basePath` only and keeps the signed URL inside the process.

Supply the reviewed target application's object ID and client ID separately
from the public client used for sign-in. The target must be tenant-local, use
v2 access tokens and have the exact registered identifier URI derived from the
verified workflow host and target client ID. Recording ownership is a local
checkpoint change. Registration, consent and resource cleanup belong to the
separately approved qualification scope.

After a verified checkpoint commit, the GUI stores the sanitized historical
receipt in the same SQLite transaction that resolves the pending journal
marker. Reopening the project allows the operator to load and export the
recorded receipt for the exact saved target. A receipt from an earlier target
must pass the same binding checks as an imported document. An uncertain
checkpoint remains fenced for separate inspection and resolution. Inspect
the pending checkpoint from the saved project. If the prior deployment lease
has expired or the app restarted, use the scoped sign-in and native picker to
establish it again. The resolution action displays a separate native dialog
and repeats the file and binding checks before clearing the GUI journal marker.

The staging tool also accepts `--workflow-source`. It collects the raw source
for the revocation-only workflow path, including the nine pinned producer
files, native checkpoint helper, preprovision validation, and complete local
Bicep entry point, parameters and module tree. The installer source retains
the original manifest in `workflow-source` and places the exact projected
manifest in the separate `workflow-provision` view. The production verifier
checks the projected bytes and pinned local dependencies. The workflow source
flag supplies files for qualification while live admission remains gated.

The native coordinator can prepare its own private provisioning directory from
the installer resource `application-adoption/workflow-source`. It verifies
the complete pinned inventory, copies the checked bytes, and derives the
deferred manifest in the new directory. It imports no `.azure` directory,
report, or unlisted project file from the installation. The coordinator owns
that directory through child completion. The initial inventory contains
neither `.azure` nor `reports`. A separate native projection can seed only
`.azure/config.json` and the selected environment's `.env`. It compares the
reviewed Azure target and location with the registered project's saved
values. The revocation workflow requires saved enforced mode and explicit
session revocation. The projection accepts the template's failure behavior
choices and leaves notification channels and external alert destinations
outside this workflow. It copies no credentials, webhook, arbitrary
environment setting, or deployment output. The default environment supports
the pinned hook's unqualified `azd env get-values` call.

Before launch the stage must still contain the pinned files and exactly the
projected input bytes, and the registered selection generation and values
must still match. After child exit, the source check permits generated
directories. Their contents do not supply saved inputs or receipts. Saved
inputs and operation history remain bound to the separately registered
project. A reviewed deployment cannot substitute that project directory for
the native stage.

This stage is Linux x64 only. The pinned `AzdPim.Checkpoint.cs` rejects other
platforms, and the existing measured checkpoint worker depends on Linux file
descriptors and process containment. Windows tests qualify the read-only Graph
worker and offline dispatch controls. Native checkpoint execution on another
platform requires a separately reviewed producer and worker implementation.
Neither installer staging nor the offline coordinator authorizes a live
deployment or invokes the pinned apply hook. Stock azd qualification only
dispatches postprovision in the staged view. The preserved preprovision hook
would resolve an Azure CLI operator and Graph context and can prompt for
enforced approval. A real operation still requires a native issuer and
reviewed owned authentication and approval for both hooks. The source
projection does not enable either lifecycle path.

## Workflow hostname producer contract

The pinned azd-pim ARM deployment outputs
`AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID`. Its post-provision hook obtains
the callback for that exact workflow and uses its hostname to build the
application ID URI. The deployment report, applied report, state, and AZD
environment values are mutable project files. Even a generic deployment
receipt with a `current` correlation state establishes context only. The GUI
operation history does not capture any of these output bytes.

The provisional [observation schema](../schemas/internal/azd-pim-workflow-host-observation.schema.json)
specifies the two values the producer would emit. Take the lowercase ARM
resource ID from the exact workflow output and the hostname from the ARM
callback the hook already obtained for that resource. Keep the candidate pair
in memory until the optional session-revocation stage, role linking, and the
complete deployment finish successfully. The current hook can write a partial
report after observing the host and then fail. A partial report supplies no
evidence, even when it contains matching fields. Emit the pair only on
success. Reuse the existing callback observation without another ARM
request or a substitution from `accessEndpoint`. The hostname uses lowercase ASCII DNS
labels of 1–63 characters and a final label of 2–63 ASCII letters, with at
most 253 characters in total. Keep the callback URL, path, port, query,
signature and Graph ID URI out of the payload. The
[fixture](../src-tauri/tests/fixtures/azd-pim-workflow-host-observation.json)
uses synthetic values in the shape of the Bicep output and callback hostname.

The native operation runner has a separate opt-in for a registered producer.
It checks the reviewed revision and the digest of the producer bytes it
executes. The native caller must supply the independently resolved workflow ID
for that exact deployment. The child receives a private output pipe reserved
for one UTF-8 JSON observation of at most 1 KiB. Ordinary azd stdout, deployment
reports and environment output files never enter that pipe. The capture checks
the full resource ID, public cloud, tenant, subscription, resource group,
registered project, environment generation and reviewed source contract.
It issues a process-local receipt only after the matching operation succeeds
and that terminal result is persisted. For the pinned single-layer resource-group deployment, the readback contract takes the
unique locator that the owned azd process emits to a private
`AZD_DEPLOYMENT_ID_FILE`. Azd 1.40.0 emits it just before Bicep submission and
omits it on its cached or canceled path. The native binder accepts exactly one
locator for the selected subscription and resource group. It then checks the exact deployment ID,
successful provisioning state, workflow resource ID and managed identity principal
in the bounded ARM response. The workflow must be in the admitted resource group.
The native reader checks the live workflow principal against the deployment output
before reading callback metadata or dispatching the hook. A successful
readback is consumed once and binds to the full admitted operation context.
Capture retains the normalized deployment and workflow IDs, verified principal,
and callback hostname.

The binder reads through the original native-owned handle. Same-invocation
readback requires the owned Graph worker's same-user ARM lease. It checks the
enabled subscription and exact resource-group deployment before requesting the
workflow named in the deployment output. The ARM adapter projects only the
required fields, including the unsigned callback base path. Native code
validates that path and retains only its DNS hostname. The readback does not
invoke Azure CLI or use an ambient account. Production admission still
requires a lifecycle issuer to supply the worker lease.
The later hook
observation must agree on both the workflow ID and hostname. This later capture cannot establish authority for the wizard's
pre-lifecycle review. The private locator is issued too late for that purpose.

The capture permits writes to the pinned
producer's known deployment outputs. Every other saved value must match the
admitted inputs. The application object and client IDs are also legacy selectors.
Each nonempty admitted ID must remain the same. A missing ID may be filled by a
successful producer, which must write a complete pair of valid IDs. The final
saved workflow ID must match both the independent native ID and the child
observation. The saved principal must match ARM readback. The saved file
corroborates those IDs without supplying hostname provenance. Failure, cancellation or incomplete
output leaves the capture unavailable.

The receipt binds the exact final environment snapshot and the native project's
monotonic selection revision. The revision advances on saved environment or
source changes and explicit GUI target edits. The PIM picker shares the native
operation guard with generic selection. Returning to an earlier environment or
source cannot restore a prior receipt. A later operation that could have
affected resources, including a pending or failed operation, supersedes it.
Graph application properties supply no hostname evidence.

The offline registry pins 21 raw provisioning source files from azd-pim
`681073e4ac4204c43bd6de2ef662fd2c6328ce9d`. Its projected provisioning view
changes only the manifest to defer the project postprovision hook. The package
includes `AzdPim.OwnedLifecycle.psm1` for the explicit in-process transport.

The native capture coordinator keeps both launch paths closed. The PIM
producer supports explicit owned Graph and ARM transport inputs, while the GUI
still needs a qualified worker and issuer to provide them. The worker must
hold both delegated credentials, verify the same tenant, client, home account
and tenant-local subject, and consume approval for the exact plan and
deployment. The ordinary PIM CLI hooks retain their own CLI and Graph SDK
authentication. The GUI's existing owned read planner remains limited to
plan mode without revocation. Offline parity tests use synthetic boundaries.

The Windows offline qualification verifies all pinned bytes before running
the actual entry point with a synthetic nested hook. It uses the same executable
resolver as the app, checks the selected executable against the independently
measured local file, and launches with the native operation metadata, a private
working directory, and isolated PowerShell module search. It exercises
successful and partial outcomes, source drift, and independent workflow ID
mismatch. It runs no production hook, Azure CLI, or Graph module.

The synthetic coordinator reserves one operation before launching a fixture
azd invocation. It creates the private locator before spawn and holds its
original handle. Following azd success, it checks the pinned inputs again
and reads the exact deployment through the fixture ARM transport. The
coordinator checks the exact synthetic provisioning manifest before
reservation, under the spawn guard, and after provisioning. The reviewed
package can stage a separate manifest that defers only the pinned project
postprovision block. It preserves all other hook declarations. The original
hook-bearing manifest and changes to the staged manifest are refused.
The reviewed hook runs once under the same reservation and operation ID. Only
its dedicated observation pipe can supply the workflow ID and hostname.
Failure, cancellation, locator substitution, and input drift suppress the
handoff. The test discards deployment stdout and exercises the real runner.

Production verification stays unavailable. Ordinary azd lifecycle launches
may run their own post-provision hook with ambient authentication and module
resolution. `tools/Test-WorkflowDispatch.sh` uses stock `azd hooks run`
against the original and projected synthetic manifests. It checks project
preprovision and layer postprovision validation, one synthetic locator, and
one sanitized observation from the exact pinned wrapper and exported
validator. The provider and the wrapper's nested deployment action are
synthetic. Stock `azd provision` required an Azure login even with the test
provider in the isolated credentials-free probe.

Before live admission, qualify the exact isolated PIM package through one
real deployment with the deferred project hook, all other reviewed hooks,
one Bicep locator, and independent ARM readback. The exact reviewed wrapper
must execute once only after readback. The separate deploy-time capture cannot establish pre-lifecycle
adoption authority. The internal schema remains provisional.

## Ownership receipt

A verified result describes the exact object at a point in time. It does not
establish ownership by itself. Migration requires matching legacy stable IDs
and an explicit reviewed migration. Adoption requires a separate exact
acknowledgement of the current verified result. The host must record the choice
only after the supported action confirms its outcome. A `created` receipt
requires evidence from registered creation. A GET or a matching display name
cannot create a receipt. A missing or mismatched binding blocks adoption.

The immutable receipt carries its original binding, app ID, verification time,
record time, ownership source and digests. The digests detect changes. An
exported receipt carries historical evidence and does not establish trusted
local ownership on import. The native operation that recognizes durable state
must compare the original binding and its own operation provenance. Edits or
rebinding require a new verification and, where applicable, a new explicit
decision. Keep old receipts as historical records.

Use SHA-256 over UTF-8 compact JSON arrays. Lowercase UUIDs and hexadecimal
digests before serialization. The fixed binding array is `[provider, cloud,
tenantId, subscriptionId, environment, operatorDigest, targetResourceDigest,
sourceContractDigest, inputsDigest, objectId, expectedApplicationIdOrNull]`.
Verification uses `["application-registration-verification", bindingArray,
checkedAt, [objectId, applicationId, singleTenant, identifierUriMatches,
accessTokenVersion]]`. A receipt uses `["application-registration-ownership-receipt",
bindingArray, applicationId, ownershipSource, verifiedAt, recordedAt,
verificationDigest]`. Preserve the authoritative timestamps exactly.

The [internal schema](../schemas/internal/application-registration-ownership.schema.json)
and [synthetic fixture](../src/lib/fixtures/application-registration-ownership.json)
exercise this contract offline.

The project review panel can open an existing receipt for the exact saved
target and export the validated record. The native inspector validates the
binding, timestamp order, verification and receipt digests, and bounded schema, then returns the
historical record. It makes no Graph or deployment call and does not set a
review decision or persist ownership. Changing project context discards the
displayed receipt.

## Local review

A saved project can opt in with a reviewed applicationOwnership declaration.
The declared fields stay ordinary typed configuration inputs. The project
Overview and the registered PIM workspace share the review panel. A reviewed
PIM contract must opt in. The bundled pilot's existing contract and behavior
stay unchanged.

The native context command reads the exact registered project and the same
bounded environment file for the public Azure tenant, subscription, resource
group and stable application IDs. It returns those typed values, the
reviewed source and target digests, and an opaque context digest. The general
environment view keeps its existing redaction rules. Neither context nor
review returns raw environment content. The target resource digest binds the
saved resource-group scope.

### Checking review sign-in locally

For an enabled saved review, the context response adds only
`reviewSignInVerified`, a boolean observation. Ordinary contexts omit it.
The native host records completion after authentication, the existing
selected probe and the final saved requirements check. The review sign-in
returns no worker binding to the renderer. Rechecking the context reads
local evidence for the exact installed worker, registered project, source,
saved inputs and selection revision. It does not authenticate, refresh a
credential, probe Graph or read ARM. Replacing or revoking the worker clears
the observation. A changed or disabled target cannot reuse it.

The panel reports the last local check. A generic connection refresh can
trigger another local check but cannot establish a review sign-in or show
that worker as a connected generic account. The observation grants no
authority to verify, confirm, write or recover. Each operation retains its
own native checks. The saved sign-in path discloses the silent ARM scope for the bundled review
profile. The offline fixture exercises sign-in completion with a synthetic
identity and transport.

Verify and Confirm reread the exact native target and require the displayed
context digest. It also binds the environment's modification time and a
native revision that advances on GUI environment writes, including selecting
a saved PIM environment, and on source refresh. Failed verification,
confirmation, or context retrieval discards the pending native review.
A context read that observes a changed target also discards the review.
When an Overview refresh finishes for the displayed project and environment,
the ownership panel clears its evidence and reloads that saved target.
The operator can inspect the current target before another verification.
If the source changed, reopen the project to load its current contract.

The verifier requires a privately admitted existing deployment. Synthetic
tests exercise the native registered caller and the project review view.
An unverified IPC response is only a status and fixed reason, since an
unavailable or foreign identity cannot supply the verified evidence binding.
The verified response uses the internal evidence format.
A verified observation can enable the explicit review decision. Context edits
clear the view. The native decision consumes the prior verification once
and checks the current saved context and verified operator. The review receipt
is session evidence. It has its own `ownershipReviewDecision` kind and carries
no ownership source. It cannot authorize a write on its own.

On an eligible Linux x64 installation, **Request ownership adoption** sends
the held review receipt digest and selected context to the native host.
The host checks the saved binding and verified properties, requires a
separate one-use native confirmation and repeats its checks before the
pinned worker may write the local PIM checkpoint. Only a verified commit
produces the recorded historical receipt for explicit adoption. Imported
receipts remain historical evidence.

The panel consumes the review after each adoption response. A declined
decision or a failure before commit requires fresh verification. An uncertain
commit requires inspection and a separate resolution action. Resolution
updates only the journal and never retries adoption.

When the saved review switch is enabled but the target cannot load, the
panel offers local guidance and a reload action. The switch alone grants
no sign-in, verification or adoption authority. A disabled profile stays
hidden unless there is a pending checkpoint to inspect.

The review receipt hash uses `["application-registration-review-receipt",
bindingArray, applicationId, verifiedAt, reviewedAt, verificationDigest]`,
with the same compact UTF-8 JSON encoding as the verification.
