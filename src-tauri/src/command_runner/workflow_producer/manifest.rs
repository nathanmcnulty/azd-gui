//! Project the reviewed revocation package into a private provisioning view.
//! Callers verify the original package bytes before creating the view.

pub(crate) const POSTPROVISION: &str = concat!(
    "  postprovision:\n",
    "    shell: pwsh\n",
    "    run: ./scripts/Post-Provision.ps1\n",
    "    interactive: true\n",
    "    continueOnError: false\n",
);

pub(crate) fn defer_postprovision(original: &str) -> Option<String> {
    let (before, after) = original.split_once(POSTPROVISION)?;
    // The reviewed shape has one project hooks block. Refuse ambiguous
    // occurrences rather than altering a layer, alias, or second entry.
    if before.match_indices("\nhooks:\n").count() != 1
        || after.contains("\nhooks:\n")
        || after.contains(POSTPROVISION)
    {
        return None;
    }
    Some([before, after].concat())
}

/// A local-only project with independent validation hooks. In particular, its
/// layer postprovision must still dispatch after deferring the project hook.
#[cfg(test)]
pub(crate) fn validation_fixture() -> String {
    [
        "name: synthetic-workflow-capture\ninfra:\n  provider: test\n  layers:\n",
        "    - name: synthetic\n      path: ./infra\n      hooks:\n",
        "        postprovision: {shell: sh, run: ./scripts/layer-check.sh}\n",
        "hooks:\n  preprovision: {shell: sh, run: ./scripts/project-check.sh}\n",
        POSTPROVISION,
    ]
    .concat()
}
