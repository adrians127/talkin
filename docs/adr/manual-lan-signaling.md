# Manual signaling for the media prototype

Historical prototype decision. See [Automatic LAN room](automatic-room.md) for the current design.

The prototype connects two peers on an explicitly selected IPv4 LAN. Ask on every
connection. The host listens on TCP 47321 at the selected address, accepts one peer
from the subnet and creates the offer. The joiner binds the selected local address
and dials a literal IPv4 address. Both addresses must be distinct usable hosts in the
same private or link-local prefix. There is no public IP lookup or external service.

Each TCP frame contains a four-byte big-endian length and 1 to 131072 bytes of
UTF-8 JSON. Both peers send `{"talkin":1}` and check the other peer's greeting
before they create a media session. The remaining frames are serialized `Signal`
values, such as `{"type":"sharing","value":true}`. An idle sender sends JSON
`null` every five seconds. A read that takes fifteen seconds closes the link.
Each direction queues at most 32 messages. Dropping the receiver cancels both
directions. The caller must stop media when the receive stream ends.

Both directions filter trickled ICE and embedded SDP candidates to UDP host
candidates matching the TCP sender address. This policy restricts the signaling
data. It cannot itself force the native ICE agent to bind only that interface.
Verify native socket selection and peer-reflexive candidate behavior on multi-homed
hardware before treating this as network isolation.

This is an open LAN prototype. TCP signaling is unauthenticated. A peer can join or
impersonate another machine on the LAN. Use an isolated trusted test network.
A one-second poll detects changes to the interface name, IP or prefix and drops
the connection. Moving between networks with identical addressing could go
undetected. Persistent network identity, gateway checks and discovery belong to
the LAN milestone after the cross-platform media trial.
