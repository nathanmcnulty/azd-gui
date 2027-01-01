# Shared component update metadata

Each solution commits its own `azd-components.lock.json`. Reference's
`tooling/Sync-AzdComponent.ps1` writes the installed version, source commit,
managed paths, and SHA-256 hashes. It and
`tooling/Test-AzdComponentDrift.ps1` validate the lock against
`schemas/azd-components-lock.schema.json` in Reference.

Publishers already declare each component in `component.json`, record changes in
its changelog, and release with a signed annotated tag named
`component/<id>/v<version>`. Follow Reference's `docs/component-releases.md` for
release review and attestation. For the update hint, add one provisional
declaration to the annotation of the next new release:

1. Write JSON matching [the provisional schema](../schemas/azd-component-update.schema.json).
   Copy the component ID and exact version from the tag. Set `breaking` to
   `true` or `false` for that release. If it breaks existing use, include a
   short reason or migration step in `migrationNotes`. For a stable tag,
   compare with the previous stable release and carry forward any breaking
   changes introduced in its release candidates.
2. Validate the declaration in PowerShell 7.6 and generate the annotation line.
   Keep the existing release annotation and include this line in the same
   annotation before creating the signed tag.

   ```powershell
   $json = Get-Content ./component-update.json -Raw
   if (-not ($json | Test-Json -SchemaFile ./schemas/azd-component-update.schema.json -ErrorAction Stop)) {
       throw 'Invalid component update declaration'
   }
   "azd-component-update: $($json | ConvertFrom-Json | ConvertTo-Json -Depth 4 -Compress)"
   ```

The [consumer fixture](../src-tauri/tests/fixtures/deployment-validation-consumer-lock.json)
uses the deployment-validation entry from azd-pim's lock at
`4c6ddfdb1cc0d5f30c9cac817a259decd181cc31`. Its installed 1.1.1
commit matches Reference's signed tag. The [publisher fixture](../src-tauri/tests/fixtures/deployment-validation-component-update.json)
shows how the 2.0.0 PowerShell 7.6 requirement would be declared. The declaration
is an example for an unpublished tag. Consumers keep their installed pin
until they intentionally adopt a reviewed release.

The wizard can show declared component versions before preparation when the app
bundles a lock for that exact reviewed catalog entry. The bundled snapshots
match their respective source locks byte for byte.

- [Deployment check](../catalog/component-locks/deployment-check.json) uses
  `examples/deployment-check/azd-components.lock.json` in Reference at
  `043a564f4f3382a2e199e19dc072404252022b2b`.
- [Maester Automation Account](../catalog/component-locks/maester-azureautomation-065d4caa.json)
  pins the schema 1 viewer at host revision `065d4caa99e02281a8480c99a450defb9ad0d2ea`.
  The [previous schema 1 lock](../catalog/component-locks/maester-azureautomation-v1.json)
  remains bound to `5c17b3b92711df7cd6669648894aa205b731540b`.
- [Maester Container Apps Job](../catalog/component-locks/maester-containerappjob-402a999d.json)
  pins the schema 2 viewer at host revision `402a999d7cfdfb1e90f269b1f3fbd7855088a4df`.
  The [previous schema 2 lock](../catalog/component-locks/maester-containerappjob.json)
  remains bound to `8af8e1074ef01f56de458fce9e7f22f5925d5df4`.
  Keep each publisher and reader on the same report schema.
- [Previous Maester Automation Account](../catalog/component-locks/maester-azureautomation.json)
  uses the standalone `azd-maester-azureautomation` lock at
  `691100f37460b36df45109d03468769762ce1955` and
  `0cb0ec7178c9dc442952669c074ac9de88a6ebc5`.
- [Earlier Maester Automation projects](../catalog/component-locks/maester-automation.json)
  uses `automation-account/azd-components.lock.json` in azd-maester at
  `1cbaf9064a6ac4c61dd175bf2f61ca08367de0ff`.
- [Selected-role PIM pilot](../catalog/component-locks/pim-pilot.json) uses
  `azd-components.lock.json` in azd-pim at
  `13e2a5a9e6e672d26db5995de7dd397e1fce0a6c`. Its standalone planner shows
  these declarations when the catalog pin matches the bundled native source.
  **Open update guide** opens the azd-pim project guide in your browser. The
  guide has its own reviewed documentation revision alongside the template pin.
  An installed project on that same reviewed pin also offers the guide from
  **Shared components**. Review any modified or missing managed files shown
  there before following the guide in your browser.

Each snapshot applies only to its catalog entry, repository, revision and path.
When refreshing a pin, review the new source lock before updating the snapshot
binding. Local file integrity and update comparisons use the prepared project's
lock.

### Historical Maester viewer provenance

The standalone Automation revisions `0cb0ec7178c9dc442952669c074ac9de88a6ebc5`
and `691100f37460b36df45109d03468769762ce1955` both declare Reference
`b7c8e448022b86f6dc85376e4e2b03a57f3dfcb2` as the source of the Caddy viewer
0.2.2. Three of the declared source files under
`components/viewer/maester-caddy-viewer/` have different publisher bytes.

| Publisher path | Installed lock SHA-256 | SHA-256 at the declared Reference revision |
| --- | --- | --- |
| `content-policy-sources.json` | `a04eb94890dec27a3610a8d5fc15b8308da8e1a98d3c016acef6b0460964ea4c` | `ff654e9e48125c90a5b6874f14ddb93152f05f7a4de53de3eead272a02e2af67` |
| `scripts/Maester.ViewerContent.psm1` | `282a87ff709a0e4897498064434c2277700d7ec065ef3cc74a5c7d795b715b06` | `ce4eb9c5d95b190b03e6912beb50fffe1da7e20cbace8b535151dd15592a3713` |
| `viewer/Dockerfile` | `b386f91db1352b5d991af6f871d9c6729d6a3bee4e12e76ba23b460609cbbfd9` | `3f6fd228eb5fce9eb6758204597520a4d421053dbe5b50ab71fdb817b836d1a2` |

The vendored files in both historical host revisions match their installed
lock. In **Shared components**, **Verified** means the local bytes match that
lock. Keep the original snapshot and saved-project bindings as evidence. Any
update to a reviewed revision remains a separate operator decision.

### Checking for updates

The app currently queries only the reviewed first-party Reference repository.
It reads GitHub-verified annotated tags for availability. On startup, the app
checks installed locks for recent saved projects and shows available updates
on their Home cards. This check is read-only and uses the local installed
versions and revisions. Opening a template or saved project checks the tag
details relevant to its installed pins from that cached list, within the
shared request budget. After preparation registers a destination, the wizard
shows the installed pins and file integrity for that project, including for
catalog and GitHub sources. Exact installed tags and eligible upgrades take
priority over other release history. Repeated checks reuse results until
the feed refreshes. **Check for updates** rereads the local lock and its
managed files before comparing the current installed pins. Declarations for
skipped releases can contribute warnings. Missing or unsupported declarations
leave coverage incomplete. Schema validation describes the JSON shape. Source
review, catalog inclusion, release attestation, and execution approval each
have their own controls. This provisional declaration is for internal use
before the coordinated public contract.
