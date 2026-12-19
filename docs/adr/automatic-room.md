# Automatic LAN room

The user confirmed acceptance of the Windows–Mac media prototype in the approved implementation plan. This opens discovery and desktop UI work. No private trial artifact or numerical result is part of that decision. This decision supersedes manual LAN signaling and the prototype's selectable packet duration.

Only a physical private IPv4 LAN is eligible. Prefer the default route. Persist a Windows Network List Manager network GUID or a macOS System Configuration network signature with router hardware identity. A missing reliable identity requires fresh consent. Recheck the selected adapter and identity at approval and during use. Identity is a convenience on trusted networks, not authentication. Anyone on the subnet may listen or present.

Use protocol 2 on port 47321. Discover via link-scoped multicast and subnet broadcast. The lower random session ID dials and offers. Keep one direct WebRTC connection per pair, one microphone and one display source per process. Opus requests 10 ms packets. Session owns membership, consent, presenter selection and teardown. The desktop owns OS events and native presentation. Keep media out of IPC, store preferences locally and export only bounded, allowlisted diagnostics.

Target two-way startup within three seconds excluding permission prompts, median voice latency ≤80 ms and P95 ≤120 ms. These are targets. Separate Apple Silicon and Windows 11 hardware validation is required for this implementation.

## Network scope and media

Use multicast group `239.255.47.21` with TTL 1 and an immediate beacon followed by jittered two-second intervals. Broadcast on the approved subnet for fallback and periodically for late arrivals. Bind transmit and TCP sockets to the selected address. Limit UDP reception using the macOS interface index or [Winsock IP_IFLIST](https://learn.microsoft.com/en-us/windows/win32/winsock/ipproto-ip-socket-options). Accept only usable peer addresses inside the selected prefix. Session IDs are random UUIDs. Bound concurrent handshakes and double per-address retry delays to a maximum of ten seconds. Handshake state is separate from the number of established peers.

Keep the TCP sender address checks on embedded and trickled ICE. Before enabling outgoing media and regularly thereafter, check the selected local WebRTC transport against the approved IPv4 address. A visible remote address must match the TCP peer. WebRTC sometimes withholds the address for peer-reflexive remote candidates. Each endpoint verifies its own local address independently. The binding does not restrict every socket opened while gathering. Inspect native traffic on multi-homed machines before claiming full confinement.

Share one factory and audio track across peer connections. Open the audio device with recording disabled. Explicitly initialize recording after permission and disable it when muted or alone. Sample audio levels every 250 ms with a 600 ms hold. Capture once, use separate video senders and favor the lowest session ID for concurrent start requests. Under sustained jitter, RTT or encode pressure, request 30 fps, then 15 fps, then half resolution. Restore one step after twelve stable samples. Keep one pending native frame. Reserve a separate strip for fullscreen controls so native layers cannot obscure them.

Allow explicit screen sharing in an empty approved room. Keep the media source alive during preparation and capture so new connections can subscribe immediately. Keep recording from the microphone disabled until a peer connects. Stop sharing when the last connected peer leaves to avoid exposing the screen to a later group.
