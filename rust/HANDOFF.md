# Native client checkpoint

The Windows x64 client is at 1.12.1. The [migration map](MAP.md) tracks feature
coverage. The [app guide](app/README.md) has the Windows package command,
controls and fixture configuration.

The Windows candidate passed 64 Rust tests, 24 server integration scenarios
and two Windows capture tests using a synthetic window and process audio.
The Backspace 1.12.0 and LiveKit 1.9.11 fixtures exercised peer sign-in,
server-scoped messaging, federated friends and calls, role and permission
changes, and changes to a live screen share. Independent Chromium and native
peers exchanged generated audio in both directions. The desktop tests cover
Windows single-instance forwarding and rollback after replacing the executable.

An interactive Windows run still needs to cover physical devices, notification
activation and global shortcuts. The GitHub updater can be tried with a
published native portable asset and its matching checksum.

The current client adds title bar navigation and window controls, persistent
sidebar width and category collapse, the Backspace page and the desktop
language selector. The new direct message picker and friend discovery use
the existing social directory. Chat search supports the same filters as the
ordinary client. A Windows fixture generates 16 screenshots using local
sample data. The automated tests also render each scene in five languages
and exercise the title bar, sidebar and search dialogs with simulated input.

The client supports space discovery, request review, channel and category
editing, a synchronized space rail, account images and privacy controls.
Folder writes go to the primary session. An external directory entry opens
the connection form and does not send credentials to a listed server.
The Russian chat, account, privacy, space overview, discovery and members
views were compared on the same synthetic data at 1200×800. Space edits
include icon and banner changes, directory controls, ownership transfer and
deletion. Advanced administration, device errors and secondary dialogs
still need translation and visual comparison. Font rendering and native
popups can differ from their WebView equivalents.

The text workflow and voice room lifecycle have been tested against a loopback
Backspace server. LiveKit 1.9.11 delivered two distinct test tones between two
native participants. The Windows client lists inputs and outputs in its audio
settings and reports microphone permissions and device errors in the call dock.
WASAPI opened the default Windows microphone and supplied audio frames locally.
The microphone track sent generated samples to a second LiveKit participant.
Microphone-to-speaker playback with a real call still needs a manual run.
The [sticker validator](stickers-rs/README.md) matches its recorded
TypeScript behavior in 488 cases.

Screen sharing now uses Windows Graphics Capture and publishes video and
optional WASAPI audio through LiveKit. The local server test receives a
generated image and a tone on their separate LiveKit tracks. Windows capture
tests exercise a generated window and process-scoped audio. Selecting a real
monitor through the app and sending its system audio still needs a manual run.

Windows Media Foundation enumerates cameras without activating them. After
the user selects one, the native client publishes a camera track to LiveKit.
The two-client test checks the offer, decoded image, and removal of a
synthetic camera track. Confirm capture with a physical camera manually.

Local direct messages open from the sidebar. Tests cover user lookup,
first-message delivery, history pagination, draft isolation, and reconnect.
The phone button opens a call between accounts on the same server. The
integration test covers ringing, cancellation, decline, answering, a missing
input device during the call, and hangup on both clients.

The channel sidebar uses Backspace's initial voice snapshot and live updates.
An integration test sees a participant and their uploaded avatar before joining
voice, then sees their deafen and leave updates.

The native client shows a speaking ring around participants in its current
call. Settings also cover privacy, peer connections, shortcuts, desktop
integration and a server settings page for administrators. The zoom and
audio device choices are stored locally, and the session token is encrypted by
Windows DPAPI and validated against the stored server on restart.

The GIF picker uses the server's existing Klipy endpoints and accepts a link
when search is unavailable. GIFs and voice-channel artwork share the native
image cache. Voice-channel editing keeps the WebView topic format and restores
the original topic when the image is removed.
