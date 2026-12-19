# Build portable Windows packages on a native runner

Use a Windows x64 GitHub Actions runner to run the same pnpm package command
as a local Windows build. Branch pushes build the pushed commit. After merge,
dispatch the workflow with the release commit and compare the checkout log
with the tag before publication. Verify the archived executable against the
build before upload. The workflow has read-only repository access. Publishing
the selected ZIP to a GitHub release remains a separate maintainer action.
The Windows build also guards against SDK header conflicts such as the
ambiguous IUnknown declaration caused by importing WinRT before netlistmgr.h.
A successful build does not verify media behavior on Windows 11 hardware.
