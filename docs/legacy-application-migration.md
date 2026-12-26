# Verify and save a legacy PIM application

The migration command is disabled in shipped builds. The integration tests use an isolated PIM #51 worker and synthetic service responses. No package enrollment, project update or production execution is part of this change.

## Administrator experience when qualified

Open the saved, trusted PIM review project and select its existing environment. New installations need no migration. A previously completed migration makes no new request. The GUI reads the exact application object ID and client ID privately. Do not retype them, enter a hash or import a receipt.

1. If prompted, enable and save read-only application review and use the existing delegated sign-in.
2. Choose **Verify and save** and select the existing ARM deployment by its exact resource ID.
3. Check the verified tenant, operator, application IDs, workflow, principal and identifier URI in the native window. **Save locally** lets PIM create the missing checkpoint once. Cancel leaves the checkpoint unchanged.

A missing ID, conflicting selection or unavailable evidence stops the operation. An existing checkpoint, including one with only core state, is left untouched. A local file alone cannot prove how it was created. An interrupted save needs independent inspection. Do not retry, remove the file or clear a marker to make the operation available.

If an earlier explicit adoption needs inspection, choose **Inspect pending checkpoint**. That recovery remains available with one matching legacy ID missing. A pending migration has its own fence and cannot be resolved through explicit adoption.

After a completed migration, reopen the same project and choose **Historical ownership receipt** to inspect or export the original receipt. No sign-in or second save is needed. The GUI rechecks the saved target and the exact checkpoint bytes before showing the receipt and again before export. A changed file, an ambiguous record or a receipt from an earlier build that lacks checkpoint evidence cannot be used to reconstruct history.

An administrator may need to update the PIM project separately to an approved version that preserves migrated application records during standalone saves. Updating the GUI alone cannot provide that protection. The GUI never updates the project scripts.

## Trust and limits

- Only an exact registered project, selected environment and retained, independently recognized review contract qualify. Opening a folder as a locally inspected template does not establish trust. The catalog revision identifies the review profile. A separate measurement binds the actual project writer. Neither substitutes for the other.
- The host reads only the saved lifecycle pair for the migration selection. Missing or malformed IDs, conflicting optional review fields, duplicate keys, state-path overrides, unsafe storage, a previous journal or incompatible writer stop migration. A matching explicit review remains a separate action. The application-only receipt cannot authorize deployment or any other lifecycle action.
- Before offering confirmation and again afterward, the host verifies the scoped subscription, archived deployment, live workflow identity, independently derived callback hostname and exact Graph application. The existing callback metadata request uses a fixed listCallbackUrl POST. No provider mutation, hooks, grants, new scopes or credential refresh are authorized. ARM outputs do not prove the legacy IDs or checkpoint provenance.
- One expiring native ticket binds the saved inputs, selection, worker generation and verified result. Only the host can construct the 20-field approved decision and 16-field evidence dictionary. The renderer receives a context digest and cannot supply approval, callbacks, a producer path or evidence. No preview handle crosses processes.
- The GUI locks the project environment and journals intent under a distinct project and environment binding before releasing authority. The isolated worker validates fresh evidence, locks the project and can only create an absent canonical checkpoint. The GUI checks the returned IDs, legacyEnvironmentValidated source, SHA-256 and complete checkpoint projection before recording a verifiedLegacyMigration historical receipt. Unknown or inconsistent results stay fenced across restart, including after saved IDs change. No automatic retry or explicit-adoption recovery shortcut is provided.

The migration journal and the receipt row must have one matching operation. A private record stores that ID, the project and environment binding, the checkpoint digest and its validated projection alongside the original sanitized receipt in the existing completion transaction. Only the receipt is exported. No raw checkpoint, private journal fields or operator account are exported.

## Offline qualification

The Linux x64 tests use the four exact PIM assets from f3217346733fc348ce5d07973809d5bd1035c3df. The separate project fixture measures azure.yaml, the three standalone hooks, Common, Checkpoint, Optional, Graph, Authentication and OwnedLifecycle in canonical paths. These files are read only. The production admission tables for migration remain empty. Existing adoption and workflow producer pins are unchanged.

Use the existing offline Graph test adapter, measured PowerShell 7.6.6 runtime and private native test scratch. Set AZD_GUI_TEST_LEGACY_PIN_DIR to the scripts directory of the disposable PIM fixture. The test project is constructed under the test temporary directory. Run the three ignored library cases matching legacy_saved_project, legacy_stale_cancel and legacy_pipe_faults with one test thread. The tests check successful transport, refusal before launch, malformed evidence, durable recovery after lost or incorrect results and absence of provider writes.

Production still requires an independently approved package and compatible project source, trusted enrollment of the actual existing project, and installed-runtime and native dialog qualification. A fixture result does not establish these conditions.
