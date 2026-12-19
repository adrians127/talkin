# Build portable Windows packages on a native runner

Use a Windows x64 GitHub Actions runner to run the same pnpm package command
as a local Windows build. The initial workflow branch builds main. After merge,
dispatch the workflow with the release commit and compare the checkout log
with the tag before publication. Verify the archived executable against the
build before upload. The workflow has read-only repository access. Publishing
the selected ZIP to a GitHub release remains a separate maintainer action.
A successful build does not verify media behavior on Windows 11 hardware.
