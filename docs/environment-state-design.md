# Environment state design

Keep local Azure Developer CLI environments as the default. If shared state is
needed, qualify Azure Blob remote state as a project-level opt-in through
`azd`. Defer GUI support for Dev Center provisioning and ADE catalog import.

| Option | Decision |
| --- | --- |
| Local `azd` environment | Continue using the project workspace and the selected local environment. |
| Azure Blob remote state | Preferred candidate for an opt-in shared environment. Let `azd` synchronize state using the operator's existing authentication. |
| Azure Deployment Environments (ADE) | Existing ADE users should follow Microsoft's migration guidance. The service retires on February 22, 2027. Dev Center mode obtains infrastructure from its remote catalog, so a local solution commit cannot bind those infrastructure bytes. |

Azure Blob remote state shares azd environment values and configuration. The
workspace, application source, hooks, immutable catalog revision and deployment
approval still belong to the selected project. Treat both synchronized files as
sensitive. [azd remote environments][remote] · [ADE integration][ade] ·
[ADE retirement][retirement]

## Boundary for an opt-in implementation

- Determine effective state from the selected project and effective azd user
  configuration before reading, applying or verifying environment values.
  When those inputs cannot be verified, leave managed operations unavailable.
  Keep the project's existing configuration intact.
- Use the registered azd command arguments and operator credentials for
  discovery and synchronization. A remote-only entry can be offered for
  explicit selection. Selection can create a local copy, so ask before
  initiating that synchronization. Avoid a second implementation of storage
  authentication, conflict resolution or secret handling.
- Reconcile the chosen environment and synchronized source and target bindings
  before evaluating requirements or accepting existing receipts. When a local
  snapshot can be outdated, mark it stale and request fresh CLI readback before
  showing any environment-specific state as current.
- Keep project-local proof, operation logs and ownership receipts local unless
  their sharing and retention are separately designed. An environment name or
  remote entry alone does not establish ownership.

## Qualification before enabling it

Use a private disposable Blob container and two isolated azd profiles. Verify
local-only use, remote-only discovery, explicit selection, a second machine's
updates, stale local state, denied and offline remote operations, and conflicting
writers. Retain the differing results and verify that cancellation and errors
produce no unapproved writes or secret-bearing logs. Check effective project and
user configuration independently. Do not enable a workspace's shared storage
without the operator's explicit selection and scoped access.

[remote]: https://learn.microsoft.com/en-us/azure/developer/azure-developer-cli/remote-environments-support
[ade]: https://learn.microsoft.com/en-us/azure/developer/azure-developer-cli/ade-integration
[retirement]: https://learn.microsoft.com/en-us/azure/deployment-environments/deployment-environments-retirement-guide
