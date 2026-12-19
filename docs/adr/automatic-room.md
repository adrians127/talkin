# Automatic LAN room

The user confirmed acceptance of the Windows–Mac media prototype in the approved implementation plan. This opens discovery and desktop UI work. No private trial artifact or numerical result is part of that decision. This decision supersedes manual LAN signaling and the prototype's selectable packet duration.

Only a physical private IPv4 LAN is eligible. Prefer the default route. Persist a Windows Network List Manager network GUID or a macOS System Configuration network signature with router hardware identity. A missing reliable identity requires fresh consent. Recheck the selected adapter and identity at approval and during use. Identity is a convenience on trusted networks, not authentication. Anyone on the subnet may listen or present.

Use protocol 2 on port 47321. Discover via link-scoped multicast and subnet broadcast. The lower random session ID dials and offers. Keep one direct WebRTC connection per pair, one microphone and one display source per process. Opus requests 10 ms packets. Session owns membership, consent, presenter selection and teardown. The desktop owns OS events and native presentation. Keep media out of IPC, store preferences locally and export only bounded, allowlisted diagnostics.

Target two-way startup within three seconds excluding permission prompts, median voice latency ≤80 ms and P95 ≤120 ms. These are targets. Separate Apple Silicon and Windows 11 hardware validation is required for this implementation.
