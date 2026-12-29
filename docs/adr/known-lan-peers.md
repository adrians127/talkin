# Reconnecting to known LAN peers

Some Wi-Fi networks intermittently lose multicast and broadcast while direct connections still work. Keep ordinary discovery for newcomers and changed addresses. Retry missing peers individually even when other participants are already in the room. Never enumerate the subnet.

The session manager learns a peer IPv4 address only after WebRTC transport verification. Store up to 16 addresses per approved OS network identity in local preferences. Refresh a stored timestamp at most once per day. Ignore entries older than 30 days when opening a room. A LAN without a stable identity can reuse addresses only during the approved room. Forgetting the LAN removes its entries. Keep these addresses out of IPC and trial reports.

Validate the network identity, adapter and subnet before retrying. Give normal discovery a head start of two seconds or more. Send a protocol 3 first beacon directly to a missing peer on UDP 47321. On later attempts also try TCP 47321, waiting for a valid protocol 3 greeting before writing to the stream. Double the interval up to one minute. Check at most four addresses per tick with up to four speculative TCP connections within the existing limit of 16 pending handshakes.

The lower session ID still initiates signaling and offers. If the higher session alone knows the address, the lower one closes that probe and calls back on the source address at the fixed Talkin port, checking the expected session ID. Crossed probes retain only the lower dialer. Both peers need this behavior for reliable recovery in either direction when discovery UDP is blocked. WebRTC still needs a working media path.

An address can be reassigned and a session ID changes on restart. The existing LAN trust model applies to all participants. Cached addresses confer no identity or permission.
