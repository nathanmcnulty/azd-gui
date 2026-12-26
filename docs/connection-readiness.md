# Connection readiness and permission evidence

Each provider's status is a snapshot. A connection can identify an account
while leaving the selected Azure tenant or subscription unverified. The GUI
also distinguishes a reported wrong active account from a provider whose
target could not be verified. These states keep readiness blocked. Use the
provider's existing broker or system browser for an explicit reconnect, then
check the selected target again. Canceling sign-in leaves its result
unverified and ends the current reconnect sequence.

A known credential deadline is applied to incoming status and to the
displayed status while the app stays open. The renderer reevaluates absolute
time when the timer wakes or the window resumes. It interprets explicit UTC
offsets and expires at the first wall-clock millisecond at or after the
native deadline. For a verified azd tenant, the deadline is the earlier of
the current-account and target-bound probe expiries. A provider that supplies no deadline retains its reported
status until the next check. Expiry clears the displayed scope evidence
and invalidates current wizard permission and preview evidence when the
expired provider is required. A completed preview loses its readiness when the
connection proof changes, even if the operator already reached the Deploy page.

A new connection check or sign-in invalidates the wizard's earlier permission
results. Pending checks are bound to the selected configuration and connection
observation. Expiry, cancellation, account or target changes cannot restore
old proof when a result returns. Use **Check accounts again** to verify a
refreshed credential. The deadline listener never starts a sign-in or reads
a credential cache.

The #151 offline cases use synthetic provider responses, a canceled native
operation event, and a fake clock. They cover target and account mismatches,
a timer at the exact deadline, a late wake and a delayed status or permission
response. The [historical Windows record](windows-acceptance-status.md) distinguishes cached
tenant-probe evidence from a clean-profile mismatch trial. The clean-profile Windows broker/browser and multi-account
qualification tracked in [#143](https://github.com/nathanmcnulty/azd-gui/issues/143)
remains separate.
