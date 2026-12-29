# Publish desktop releases from reviewed main commits

The manual Release workflow supersedes the manual publication step in
[Windows packaging](windows-package.md). Keep the standalone Windows workflow
for build checks. Use GitHub's latest stable release tag as the version source.
Apply the chosen increment to the desktop manifests and lockfile in disposable
build checkouts. This keeps main protected and tags the exact reviewed commit.
Development manifests keep their baseline version.

Serialize releases, require the previous tag to be an ancestor and reject
duplicate versions. Only the publication job can write repository contents.
It checks the previous release again and publishes both verified ZIPs with
GitHub-generated notes. If publication fails during upload, inspect the draft
and any existing tag before retrying. Do not move a published tag.

## Retry unassigned macOS jobs

A hosted Mac can time out in the queue before any step runs. Handle the
completed Release event on Linux because the unassigned job cannot retry
itself. Use the default branch's script with Actions write and Checks read
access. Never execute artifacts or code from the triggering run.

Retry only the latest manual main release when planning and Windows
succeeded, publishing was skipped and GitHub explicitly reported that
the cancelled Mac job never acquired a runner. Check both the annotation
and the absence of a runner and steps. A queue warning alone is insufficient.

Request a rerun of that job by ID. GitHub also runs its dependent publish
job, preserving the original commit, version, Windows artifact and both
verification gates. Attempts 1 through 5 can each request one more attempt.
Attempt 6 is final for automation. Manual reruns share this budget.

The native media layer supports Apple Silicon and Windows x64. Packaging
does not establish hardware compatibility or provide Apple notarization.
