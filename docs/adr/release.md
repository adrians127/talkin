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

The native media layer supports Apple Silicon and Windows x64. Packaging
does not establish hardware compatibility or provide Apple notarization.
