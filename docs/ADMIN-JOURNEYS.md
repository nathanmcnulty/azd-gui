# Catalog, project recovery and verification

This milestone supports two complete paths: the selected-role native PIM pilot
and the pinned Azure deployment-check example. It reuses the existing planner,
application/checkpoint engine, operation manager, evidence contract and report
views. Portfolio deployment/inventory, general script execution, broad PIM
rollout and automatic component updates remain outside this milestone.

## Selected-role PIM

Choose **Selected-role PIM pilot** in Catalog, or open a saved PIM project from
Home or Projects. The bundled entry routes to the native workflow; its Graph
metadata keeps generic azd preparation and lifecycle hooks blocked. A dedicated
pilot workspace needs no azure.yaml and opening it never invokes azd or Graph.
Existing reviewed projects from the exact azd-pim repository use the same native
experience and pinned embedded engine; their project revision is retained as
source context, not permission to execute their scripts.

Register a private workspace, choose its environment, configure identity and
selected-role controls, and **Save pilot configuration locally**. No sign-in is
needed to save, restore or inspect existing records. Environment selection is
persisted locally. The overview identifies saved drafts, attempt counts, latest
application status, pending writes and recovery guidance. Sensitive receipt and
checkpoint contents require explicit reveal and disappear on context changes.
Malformed, unsafe or oversized records are unavailable, never inferred clean.

Restoring copies identity and configuration only. It restores no session,
approval or live verification. Review the identity, then explicitly choose
**Review sign-in and recheck pilot**. Existing consent is required; stop on any
new consent prompt. The session requests the existing core pilot permissions,
but its recheck uses only registered reads. **Read-only recheck** reruns that
same supported planner in the owned session. A matching result covers only the
planner-managed subset and no pending intents. Application is a separate exact,
single-use approval; activation tests remain a separate administrator task.

After cancellation, authentication loss or partial application, preserve every
checkpoint and attempt receipt, restore the original selected roles and controls,
reconnect and recheck before approving any remainder. Absence after an uncertain
create never permits replay. Saved reports are historical evidence only.

## Azure deployment check

Configure the existing Catalog template, deploy only under its applicable
approval, then reopen its project overview. **Run read-only validation** invokes
the exact pinned example's validation engine and three checks: project files,
existing Azure CLI tenant/subscription context, and resource group read access.
Opening this overview does not refresh live resource state. It retains the
project’s saved environment even when the external azd default changes; choosing
another target is explicit. Validation performs no sign-in, delivery probe,
deployment or cleanup. The target is the
saved environment's tenant, subscription and resource group. A private local
reports/deployment-validation.json records the outcome using the existing v1.1
evidence contract and operation history.

Only the exact supported repository/revision/subdirectory is admitted natively.
Scripts are embedded from that revision, never loaded from the project. The host
adapts their root to the registered workspace, requires the observed Azure CLI
cloud to be public Azure, and adds the existing operation
correlation envelope; the pinned vendored files and hashes remain unchanged.
Windows directory handles pin the project/report ancestry during validation.
A handle-relative, delete-on-close guard keeps the final directory nonempty while
writer-compatible sharing permits atomic report replacement; the original checked
handles remain held throughout that transition. Saved PIM reads traverse native
Windows child handles rather than resolving child paths again. The Windows fixture
tests an actual empty-directory reparse conversion, rejection under the guard,
rename/delete rejection, existing-report replacement and automatic guard cleanup.
The normal operation manager supervises and cancels the child process tree.

The existing validation and receipt views show historical records, even when
source/environment correlation matches. Current-session validation is displayed
separately. Account, environment, source and configuration changes invalidate
that session result and hide/reload report content. Current-session verification
shows when the native process finished and its exit code when available. A
cancellation request stays pending until the native terminal result arrives.
Context is observed when
refreshed; an external account/configuration change cannot be detected before
the app refreshes or runs a new check. Failed/cancelled checks can be retried
explicitly. Old completion replies cannot validate a different project context.

## Reconciliation and validation

PR #164 (a7fdd02) and #167 (1f269d1) were inspected as independent drafts. This
milestone reconciles #164's pinned-handle local-reader approach for private PIM
records and #167's explicit reveal/context reset behavior. It does not merge
either draft or create a competing general provenance/report browser. The
existing sanitized deployment receipt and validation views remain the common
report surface. Report text and source strings remain inert.

Interactive templates retain a validated project directory and a copyable
environment command even when no terminal can be opened. A terminal launch is
recorded as a handoff, separately from azd lifecycle operations: **Prepared,
deployment not observed**. Windows tries the next fixed provider when an app
execution alias or launch fails. Retry opens the terminal only; it does not
prepare again or run the command. Reopening restores the last handoff as history
and never launches it automatically. The administrator runs the command and
reviews the resulting reports independently; a handoff creates no deployment
receipt.

Handoff history does not replace a running or completed lifecycle operation's
project status or timestamp. Primary Terminal and Retry are blocked while an
operation is active. Wizard retry rechecks current source/hook approval after
permission checks finish. Restored instructions are subject to the current
native contract; a contract that blocks handoff also blocks restoring a copyable
command.

The generic wizard shows readiness for the current configuration on its
configuration, environment and review pages, using the existing effective
requirement snapshot and provider target checks. Tool rows explain their local
purpose, conditional choice, detected version and next action. Optional tools
and available upgrades do not block continuing. Account rows separate a detected
connection from a fresh check for the selected tenant/subscription; neither
proves the operator's write authority or the deployed identity's grants. Target
edits invalidate target verification and late results cannot restore it.
Tenant-only providers (azd and Graph) explicitly say that they do not check
subscription access; their connected status is not subscription evidence.
Tool checks also bind a monotonically increasing request number, configuration
edit generation and required providers' observed identities. Returning A → B → A
cannot revive an earlier success or error. Account, reported provider cloud and
derived-tenant changes discard earlier tool and permission results. The existing
Azure CLI account probe retains its reported cloud; known non-public contexts,
or a cloud change between current and target probes, cannot pass readiness.
The existing-project wizard omits Retry because its route does not use the
new-project preparation approvals. Use its Open external terminal action to run
that route's current checks again. Projects and newly prepared wizards retain
their supported launch-only Retry.

Run npm run verify, then tools/Test-AdminJourneys.ps1 -BuildRoot <private-dir>
with Node.js 26.x LTS, PowerShell 7.6+, .NET 8 and Rust. The latter runs real frontend
fixtures, the pinned validation scripts through the native process boundary with
a fake Azure CLI, and the existing real PIM worker/engine mutable HTTP fixtures.
These tests use no live sign-in or tenant changes. Live account access,
Conditional Access propagation and actual administrator activation behavior
remain manual qualification checks.

A live packet must bind the exact rebuilt executable hash, Git commit/tree,
embedded engine source, selected identity/client and project/environment. Any
code or recovery fix invalidates an earlier packet. Rebuild and regenerate it
before requesting live sign-in/read-only checks. Tenant changes require their
own fresh exact-plan approval; consent, deployment, signing and releases require
their applicable authorization.
