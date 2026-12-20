# Local screen preview

The presenter needs to see the selected display even before a viewer joins.
Reuse the native viewport and give each capture a single replaceable frame slot.
After feeding the outgoing video sources, the worker transfers its owned buffer
to this slot. The room samples it at up to 30 FPS. No additional capture,
encoder, peer connection or webview media transfer is needed.

The preview shows the source before per-viewer scaling and compression.
Sharing the display containing talkin can show the window recursively.
Keep it visible so the preview reflects what viewers can see.
