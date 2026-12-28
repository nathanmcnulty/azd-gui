# Azure Deployment Studio

A lightweight Windows desktop experience for discovering trusted [Azure Developer CLI (`azd`)](https://learn.microsoft.com/azure/developer/azure-developer-cli/) templates, understanding their requirements, configuring environments, and deploying them without losing the power of the CLI.

The application uses Tauri 2, Svelte 5, TypeScript, and Rust. It does not bundle Chromium, store Azure tokens, or permit catalog manifests to run arbitrary commands.

## Windows beta

The planned beta supports Windows 11 on x64. Windows 10, macOS, and Linux are outside beta acceptance.

- Compact VS Code-inspired shell with one persistent, collapsible navigation tree for Catalog, Projects, Connections, Tools, and Settings.
- System, light, and dark appearance preferences persisted with the navigation state.
- Dynamic deployment wizard with conditional manifest pages and preserved values.
- Bundled catalog containing the supported native selected-role PIM pilot and pinned Azure deployment check, MyWorkID, Maester Automation, and Entra Health Monitoring templates. Start with Azure deployment check to create and validate one dedicated empty resource group before trying an application template.
- HTTPS/GitHub external catalog preview and explicit trust gate.
- Direct GitHub templates resolved to immutable commits before use.
- Local existing-project and copy-as-template workflows.
- Detection for azd, Azure CLI, PowerShell, Az PowerShell, and Microsoft Graph PowerShell.
- Native login orchestration for azd, Azure CLI and Az PowerShell. Explicit Graph sign-in and registered reads share an owned PowerShell process, with exact account, tenant, application and delegated grant verification.
- Registered read-only Azure and Microsoft Graph permission checks with structured preflight results and required-failure blocking.
- Fresh exact-commit template checkouts, explicit template-execution consent, environment value application, conservative hook-aware preview, and `azd up --no-prompt`.
- Streaming operation output, cancellation, redaction, structured resource-change outcomes, safe retry actions, and local operation/project persistence.
- [Administrator journeys](docs/ADMIN-JOURNEYS.md) with local PIM draft/recovery inspection, explicit read-only PIM recheck and pinned deployment-check validation.
- Project workspaces with environment management, lifecycle history, service endpoints, and validated Azure portal links from `azd show`. See the [environment state design](docs/environment-state-design.md).
- Explicit external-terminal fallback for interactive hooks, opened in a validated azd project with a copyable interactive `azd up` command.
- Explicit approval for vetted current-user module installs, including the provider, source, scope, destination, exact command, and official documentation.
- Read-only `azd tool list/check` integration for Azure CLI inventory and non-blocking update guidance, with copyable dry-run commands.
- Browser preview mode for UI development without Rust or Azure credentials.

## Development

Prerequisites:

- Node.js 26.15.1 or a later 26.x release
- Rust stable (1.94 or newer)
- PowerShell 7.6 or newer for maintained tooling and PowerShell-based template operations
- Pester 6.2.0 (stable release) for offline signing and verifier tests
- .NET SDK 11.0.101 or a later patch in the 11.0.1xx feature band for native builds, tests and linting. The Graph adapter targets .NET 10 for PowerShell 7.6 compatibility.
- Windows: Visual Studio Build Tools with the C++ workload
- macOS: Xcode command-line tools
- Linux: the [Tauri Linux prerequisites](https://v2.tauri.app/start/prerequisites/#linux)

```powershell
npm install
npm run dev
```

Run the native desktop application:

```powershell
npm run tauri dev
```

Build the portable application:

```powershell
npm run tauri build
```

The Windows build uses the installed WebView2 runtime and does not install a fixed runtime into the bundle.

Native builds publish the managed Graph adapter in locked mode and embed its DLL. Graph sessions require PowerShell 7.6 and Microsoft.Graph.Authentication 2.42.0 or later. Templates declaring Graph requirements use reviewed adapters for protected operations. [Graph session and supported operations](docs/graph-session-boundary.md)

## Signed Windows releases

The `Signed Windows release` workflow runs for `v*` tags and by explicitly confirmed manual dispatch. It rejects disagreement between the tag, npm, Cargo, and Tauri versions before validating the frontend and native code once on Windows. It uses GitHub OIDC—there is no client secret—to authenticate the `github-azd-gui` Entra application. Tauri's signing hook signs the patched NSIS payload, uninstaller, and installer with the `kvpp-public-trust` Azure Artifact Signing profile; the restored portable executable is signed afterward. Before uploading SHA-256 checksums and artifacts, the workflow installs the package, verifies its payload against the signing receipt and expected signature/version, and uninstalls it. Tagged runs stage the verified files in a draft GitHub Release; the draft becomes public only after clean-VM beta acceptance. Manual runs retain them as a 14-day workflow artifact only.

The Azure IDs are stored as secrets on the dedicated `artifact-signing` GitHub Environment. The signing endpoint, account name, and certificate profile are non-secret workflow configuration. Security-sensitive Azure actions are pinned to immutable commits.

## Validation

Use PowerShell 7.6 or newer and install the pinned Pester test module before
running the offline signing and verifier suites.

```powershell
Install-Module Pester -RequiredVersion 6.2.0 -Scope CurrentUser -Repository PSGallery
npm run test:powershell
```

`npm run verify` includes the same suite. The tests mock signing and
Authenticode checks. Native signatures and installed-package acceptance have
separate checks.

```powershell
npm run verify
npm run audit:dependencies
```

Local validation is the normal development path. The dependency audit requires `cargo-audit` 0.22.2 (`cargo install cargo-audit --version 0.22.2 --locked`); the signed release installs that pinned version and runs both npm and RustSec audits before building. RustSec fails on vulnerabilities and every unrecognized maintenance warning; the narrowly documented temporary upstream exceptions and their removal criteria live in `.cargo/audit.toml`. Pull requests and branch pushes do not start GitHub Actions. The `Manual validation` workflow must be explicitly dispatched for one selected platform when hosted validation is genuinely necessary; validating all three platforms requires three intentional dispatches. Tagged releases run the Windows validation, audit, build, and signing workflow once. Live Azure authentication and deployment checks remain manual because automation must not contain interactive user credentials.

See [docs/actions-policy.md](docs/actions-policy.md) for the hosted-runner budget policy and release checklist.
Use [docs/windows-beta-acceptance.md](docs/windows-beta-acceptance.md) for the required clean-VM release acceptance and publication gate.
The [Windows readiness roadmap](docs/windows-readiness-roadmap.md) tracks template adoption and remaining acceptance work.

Use a build directory specific to the checkout when working across drives or worktrees. Tauri-generated build metadata contains absolute paths; copying an existing `target` directory can retain references to a previous checkout. Set `$env:CARGO_TARGET_DIR` to a fresh directory on a drive with sufficient space, then rerun validation. Release-equivalent validation uses Node.js 26.

## Catalog contracts

- [`schemas/azd-gui.catalog.schema.json`](schemas/azd-gui.catalog.schema.json) defines a catalog and requires every template to use an exact 40-character Git commit.
- [`schemas/azd-gui.schema.json`](schemas/azd-gui.schema.json) defines prerequisites, connection requirements, permission checks, conditional groups, and supported field types.
- [`catalog/azd-gui.catalog.json`](catalog/azd-gui.catalog.json) is compiled into the application and remains available offline.

An external catalog can be a direct HTTPS JSON URL or a GitHub repository containing `azd-gui.catalog.json` at its root. External content is previewed as untrusted and cannot enter the active catalog until the user explicitly accepts it.

Template manifest resolution is:

1. Catalog-selected authoritative manifest.
2. An embedded `azd-gui.json`.
3. Safe inference from `azure.yaml`.

Inference never creates executable commands. Manifests can declare that a pinned workflow requires interactive terminal input, and inferred interactive hooks receive the same handoff. The renderer cannot select a terminal executable or pass a shell command; Rust chooses from fixed platform providers after validating the project and environment.

Local and remote `azure.yaml` inspection share a bounded YAML parser. Inspection preserves string/boolean distinctions, follows bounded aliases, and traverses hooks at the root, service and infrastructure-layer levels. Duplicate or non-string mapping keys, unsupported tags, multiple documents and inputs exceeding size, nesting or expansion limits fail inspection. Merge keys retain their previous behavior as ordinary nested values. External file includes and property interpolation are disabled, so azd substitutions remain literal text during review.

### Shared-workspace CLI pilots

Queue **PIM notifications (CLI-assisted)** and **Risk-Based Conditional Access (CLI-assisted)** in the catalog, then select one existing Log Analytics workspace. Prepare each project into a separate local folder and select a dedicated resource group for each. Keep the shared workspace in an independently managed group. The app saves the reviewed workspace ID and region and presents the CLI handoff in each saved project. Review the saved scope before launching deployment or removal in an external terminal. The template's standard azd and Graph prompts run there, and the app records only the handoff. The project also provides copyable commands for manual use. The selected-role PIM planner and application adoption retain their own catalog entries.

The two CLI-assisted entries pin both the source commit and the SHA-256 of its upstream `azd-gui.json`. Their bundled manifests describe local preparation. When updating an entry, review the source's environment variables, lifecycle hooks and CLI instructions together with the local preparation fields. Recheck local initialization, workspace value readback, and terminal scope review against the new pin before shipping. Solution updates offers a local preview and a separate Apply action when it can verify the installed and target release tags. The GUI obtains the exact target checkout and uses its updater. A verified apply advances the installed pin, retains the original source revision, and preserves saved azd environments.

### Standalone CLI catalog

Device Notifications, Emergency Access, Sysmon, and the
four Maester hosts use the standard interactive terminal workflow. Preparing a
project initializes the pinned source and saves the selected environment.
Run the template's setup and deployment commands in that terminal.

Auth Notifications and Entra IGA are available in the catalog on Windows,
macOS, and Linux. Both also support standalone initialization from their
repositories and a manual CLI workflow. Existing saved projects can reopen
their terminal handoff. Auth Notifications requires Node.js 26 and `npm ci`
in the prepared project. For Entra IGA, review the workload identity grants,
licensing, and reconciliation scope in the project terminal before deployment.

Advanced Auditing and Entra Health Monitoring are listed for Windows. Device
Cleanup, Global Secure Access, Verified ID, and the Santa Intune
Monitor pilot use the same terminal handoff on supported management hosts.
MyWorkID retains its existing GUI flow. Before Device Cleanup provisioning,
run the preprovision hook for the saved environment and review its deployment
plan. For Santa, follow the one-device Intune staging guide in the prepared
project. The VM experiment is outside the catalog.

Cloud PC Recommendations starts in dry run, with Graph role assignments enabled
by default. Review the grants before provisioning. On macOS and Linux, run
`sh ../../scripts/assert-source-package-modes.sh` from `src/cloud-pc-monitor`
before packaging. Keep the project directory private.

Defender Reporting hands off only `azd env select` for the chosen environment.
Verify tenant, subscription, resource group, the upstream application lock and
dashboard access. In PowerShell 7.6 run `./scripts/Deploy.ps1 -PlanOnly` and
follow the prepared README to publish through the wrapper. Generic `azd up`
does not publish the application.

The queue can supply Auth and Device Notifications with
`AZD_MONITOR_WORKSPACE_RESOURCE_ID` and `AZD_MONITOR_WORKSPACE_LOCATION` when
the workspace matches the deployment subscription and region. Leave both
fields blank for the solution-owned default.

For reviewed standalone projects, Solution updates can preview a direct
transition declared by a stable release. The app verifies both tags, checks
the target template's identity and version, and runs its updater in a private
staging directory. Apply preserves local environment state and advances the
saved pin after verification. Run deployment separately in the project
terminal. A pin without a published matching tag remains unknown.

## Security model

- The Svelte renderer has no shell capability.
- Rust accepts only registered executables and fixed operation/provider IDs.
- Process arguments are arrays, never renderer-supplied shell strings.
- Template execution requires a one-use native approval bound to the exact action and project context; resource removal has a separate destructive confirmation.
- Catalog repositories require HTTPS and pinned commits are reverified after checkout.
- Catalog and repository URLs reject embedded credentials, query strings, and fragments before use or persistence.
- Tokens, bearer headers, JWTs, and secret-like environment assignments are redacted from operation events.
- Environment configuration is passed to `azd env set --file` through a temporary file instead of process arguments; this transport is used for ordinary values as well as sensitive ones.
- Sensitive wizard values are held only for the active deployment and are excluded from application drafts and logs. Rust independently whitelists typed draft fields, reapplies manifest sensitivity, and scrubs older drafts when they are loaded.
- Settings can securely clear app-owned project references, operation history, drafts, catalog trust, preferences, and cached templates without deleting project folders or credential caches owned by external CLI tools.
- Azure CLI and azd own their credential caches. Microsoft Graph PowerShell owns the delegated session in the GUI's private PowerShell worker. The renderer receives validated operation results and connection evidence.
- The Tauri content security policy blocks remote scripts, objects, and frames.
- The native URL opener capability is scoped to HTTPS links.

See [docs/architecture.md](docs/architecture.md) for the subsystem and data-flow description.

## Read-only PIM pilot planning

Open **Home > Plan PIM solution**. Enter the expected account, tenant and existing public client. Review configuration with an empty pilot, approve the native read-permission confirmation, sign in, and select **Refresh tenant roles**. Search role names and check individual roles; selections use stable definition IDs. Configure each tier's authentication and device requirements, review again, approve sign-in, then **Generate read-only plan**. Configuration edits close the previous reviewed session, so selecting roles after discovery requires a fresh review/sign-in. Manual comma/newline GUID entry remains available.

The tenant picker fetches all pages of Graph v1.0 directory role definitions, including custom roles. It joins stable IDs with the documented beta `isPrivileged eq true` and `false` queries. This classification is a preview dependency; a role absent from both sets is **unknown**, never less privileged. New Microsoft roles appear on refresh and remain unselected. Unknown/disabled roles are visible but cannot be newly selected.

Only a complete successful refresh replaces the local normalized cache, separately per tenant, in the application's `pim-role-cache-v1` directory. **Live** means this reviewed session completed a refresh; **Cached** includes the original retrieval time and tenant. Identity changes and cancellation cannot publish late results. A failed/partial refresh retains the last complete list and timestamp and closes the failed session. There is no bundled fallback and no tenant data in the application package. Custom role names in the local cache are tenant data: keep that app data private.

Selected IDs survive tenant changes, removal and reclassification; the UI shows problems for explicit correction. Renamed or otherwise changed selected metadata requires review and acknowledgement. Generation requires a fresh complete tenant list and checks every selected role's existence, availability and explicit classification. The native command checks selected metadata again before invoking the existing pinned planner, which independently resolves roles. Graph provides no transactional snapshot across these reads; changes during planning can fail the plan. When refresh is unavailable, cached/manual selections can be prepared but generation stops with an explicit error.

Review the named pilot, proposed changes and **complete plan JSON**, including the fresh role inventory and timestamp. Existing-object preview is optional and read-only. This workflow establishes no ownership, applies no policy, and does not deploy optional notifications/revocation components. Enforcement and release packaging remain separate milestones. Existing authenticated-session qualification does not qualify changed provider code; live checks need a current bounded sign-in approval.

### Selected-role core PIM pilot

The merged named-role picker now continues into explicit project-bound application, durable checkpoint/receipt recovery and read-only rechecks. See [the administrator workflow and recovery boundaries](docs/PIM-SELECTED-PILOT.md). Consent and live application each require the appropriate explicit approval.
