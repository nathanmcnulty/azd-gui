# Solution updates

From a saved project's **Solution updates** panel, select **Check for solution
updates**. The check compares the saved GitHub source commit with the latest
stable GitHub Release and displays publisher-declared breaking, permission and
configuration changes. Open the release page to review its deployment
instructions. The check sends no tenant or environment data and leaves the
project and deployment untouched.

## Publishing the update declaration

Attach a file named `azd-solution-update.json` to a stable GitHub Release in the
solution repository. Use a stable SemVer release tag such as `v2.0.0` or
`2.0.0`. The asset describes repository-wide transitions.

```json
{
  "schemaVersion": 1,
  "version": "2.0.0",
  "transitions": [
    {
      "from": "1.4.0",
      "breaking": true,
      "permissionsChanged": true,
      "configurationChanged": false,
      "notes": "Run the documented migration and review the new consent requirements."
    }
  ]
}
```

Use plain stable SemVer values in JSON. The target version must match the
release tag. List each supported earlier source version once, with all three
boolean flags and nonempty notes. Each entry describes the entire transition,
including changes across any skipped versions.

The GUI looks for the saved commit among the repository's first 100 tags. A
commit without an unambiguous stable version tag, an unavailable asset, or a
missing or invalid transition yields unknown classification. The result refers
to the saved source pin. A project folder can contain local changes.

When a newer release commit is confirmed for a supported repository-root
template, select **Configure release as a new project**. The GUI inspects that
exact commit and opens the GitHub configuration wizard with fresh values.
Choose a new project destination and review the source, requirements and
execution prompts there. For subdirectory templates and the specialized PIM
workflows, use the GitHub release instructions.
