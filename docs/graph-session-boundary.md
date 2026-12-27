# Owned Graph session boundary

Graph permission evidence applies only to the registered read performed in the
owned PowerShell worker. It cannot authorize independent `azd` hooks, initialization,
lifecycle commands (including removal), or external terminals. Templates declaring
a Graph connection or delegated-scope check are rejected at those execution routes
until their protected operations adopt a reviewed execution adapter. Successful
readiness checks do not establish write authority.

## Credential and evidence ownership

Install `Microsoft.Graph.Authentication` 2.42.0 or later in PowerShell 7.6
or later with `Install-PSResource Microsoft.Graph.Authentication -Scope CurrentUser`.
Sign in with the expected administrator and tenant. The
native approval presents the reviewed requirements and delegated scopes before
the worker calls `Connect-MgGraph -Scopes` with the SDK's default Microsoft Graph
Command Line Tools client and process context. No dedicated app registration or
client ID is required. Consent follows the tenant's policy.

The private `pwsh -NoProfile -NonInteractive` worker validates the live
`Get-MgContext` account, tenant, cloud, delegated mode, client and grants before
and after each registered request. Graph authentication stays inside the SDK.
The worker returns approved evidence fields and bounded, validated data. Process
disposal clears the owned session without signing out other tools.

The GUI uses the public Graph PowerShell SDK client factory for registered reads
and writes. Its one-request transport runs after SDK authentication and prevents
redirects, retries and 401 challenge replay. The native operator approval and
pinned PIM engine bind every write. [Microsoft Graph PowerShell authentication commands](https://learn.microsoft.com/powershell/microsoftgraph/authentication-commands)

The fixed read registry is:

| URI (public Graph v1.0) | A required permission that covers this read |
| --- | --- |
| `/organization?$select=id` | `Directory.Read.All` or `Directory.ReadWrite.All` |
| `/identity/conditionalAccess/policies?$top=1&$select=id` | `Policy.Read.All` or `Policy.ReadWrite.ConditionalAccess` |
| `/me?$select=id` | `User.Read` |

Only an already requested permission selects a probe; no extra permission is added
to manufacture evidence. Unknown-only scope sets and `.default` are rejected.
The renderer cannot supply URLs, scripts or protected requests.

## Lifecycle

A native generation ticket is reserved before approval or process startup.
Disposal, replacement, configuration/identity changes and a changed effective
requirement digest revoke both pending and installed sessions. Execution approvals
are cleared on these changes or failed evidence checks. Renderer request epochs
discard late sign-in and connection refresh completions.

Each response must match the worker PID, session nonce, request sequence, action
and requirement digest. Responses are bounded. Session lifetime is 15 minutes,
read timeout 30 seconds and initial sign-in timeout 180 seconds. Failure,
cancellation, timeout, EOF or a dropped native caller closes the process and its
process tree. A failed session cannot be reused. Disposal frees the in-memory
credential by ending its owning process; it does not sign out external tools or
change tenant consent.

## Build and offline validation

Native builds, lint and tests require .NET SDK **11.0.1xx**. The adapter's
`global.json` selects the latest installed patch in that feature band. Cargo
publishes the managed adapter with locked restore and embeds its DLL. The
validation and release workflows provision the build SDK.

After loading the normal native compiler environment, run:

```powershell
./tools/Test-GraphProcessAdapter.ps1 -BuildRoot <local-build-directory>
npm run verify
```

The adapter script verifies a fresh SDK sign-in with a local cmdlet fixture and runs the Rust → PowerShell → managed path with separate test transports. It never
authenticates or accesses Graph. Cases include separate processes, absent/expired
credentials, mismatched identity/client/resource/grants, scope expansion/reduction,
silent-refresh failure, denied/redirected reads, malformed/foreign/oversized replies,
cancellation during authentication/read, timeout, process death and late replies.
Production DLL initialization is also checked without authentication. App tests
cover cancellation, identity editing, close and stale connection refreshes.
To check the locally installed SDK's actual sign-in parameters, request settings
and public client factory without signing in, run
`./src-tauri/tests/fixtures/graph/Test-DefaultGraphPowerShell.ps1 -AdapterDirectory <local-build-directory>/managed-offline-adapter -CheckInstalledSdk`.

Live browser sign-in and Graph reads require a separate exact approval identifying
the account, tenant, scopes and registered operations. Stop on
unexpected consent, permissions, account selection or alternate flow. Offline
passes do not qualify live authentication or generic template execution.

## PIM role catalog

`refresh_pim_roles` is a fixed native operation on the existing `pimPlan` worker and reviewed digest. Templates/renderers cannot supply a URL, script, query or provider ID. The only added initial read is `https://graph.microsoft.com/v1.0/roleManagement/directory/roleDefinitions`, using the already declared `RoleManagement.Read.Directory` delegated permission. Existing beta classification routes are reused. Each collection is limited to 30 pages and 5,000 rows; existing session limits (100 total GET attempts, 4 MiB/page, 16 MiB/session, 15 minutes) still apply. Hitting a bound fails the refresh, never marks a truncated list complete.

The v1.0 [role definition schema](https://learn.microsoft.com/en-us/graph/api/resources/unifiedroledefinition?view=graph-rest-1.0) supplies metadata; the [beta schema](https://learn.microsoft.com/en-us/graph/api/resources/unifiedroledefinition?view=graph-rest-beta) documents `isPrivileged`. The [list API](https://learn.microsoft.com/en-us/graph/api/rbacapplication-list-roledefinitions?view=graph-rest-1.0) documents delegated read permissions and supported operator roles. The beta endpoint rejects common `$select`/`$top` options in the qualified tenant; retain the documented classification filters. Classification is nullable and joined by stable ID; it is never inferred from names or absence.

The native cache uses normalized IDs, names and nullable built-in/enabled/privilege flags, tenant ID and completion time. It has no tokens, raw Graph bodies or policy/assignment data. Publication uses a same-directory temporary file and atomic replacement while holding the session registry lock; cancellation, replacement and tenant changes revoke the result before publication. Corrupt/oversized caches fail explicitly. The native planner command refreshes again, checks all selected roles, compares supplied selected metadata, and attaches the complete normalized catalog to its artifact. Cache access is local per OS user; cached results do not prove present tenant access or current classification.
