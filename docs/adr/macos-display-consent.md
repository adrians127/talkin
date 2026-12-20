# macOS display selection after a rebuild

A local ad hoc signature changes with the executable. macOS can retain a checked Screen Recording entry whose code requirement no longer matches the running app.

On macOS 14 and later, preflight the current process when listing displays. Keep direct display selection for recognized grants. Otherwise expose a single system picker choice (reserved display ID zero) and request a full display through ScreenCaptureKit after the session approves sharing. Also handle denial during enumeration or direct startup. Use only the filter returned for this request. Cancellation leaves the voice session intact. Never reset privacy settings or persist picker selections.

For a regression trial, grant an ad hoc build access, quit it, then rebuild with a changed executable. With the earlier entry still enabled, cancel the picker and verify that sharing stays off. Retry, choose a display and verify the image on an approved peer. Repeat after stopping and after leaving while the picker is open. Check direct selection separately with a recognized grant.
