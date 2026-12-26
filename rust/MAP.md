# Native Backspace migration

The Windows x64 client lives in [app](app/README.md). The target is an independent
Rust application with feature parity against the existing Backspace server and
desktop client. [Decisions](DECISIONS.md) · [Glossary](GLOSSARY.md)

| Wave | Scope | Status |
| --- | --- | --- |
| 1 | Sign in to a configured server, browse spaces and text channels, read history, send and receive messages | Implemented |
| 1 | Parse and identify sticker tokens | Ported. 488 recorded cases match |
| 2 | Join and leave voice rooms, mute, deafen and signaling reconnection | Implemented. Loopback media and voice state tested |
| 2 | Windows audio device selection and microphone diagnostics | Implemented. Read PCM frames from the default Windows microphone locally. LiveKit transport verified with generated PCM |
| 2 | Voice channel occupants and status indicators | Implemented. Snapshot and live status and leave tested from outside the channel |
| 3 | Screen sharing, watching a share and optional system audio | Implemented on Windows. Video and audio transport, capture of a synthetic window, and process-scoped WASAPI tested |
| 3 | Microphone processing and live stream source and audio changes | WebRTC AEC/AGC, RNNoise and activation threshold implemented. Source replacement and audio toggles preserve the video publication in the LiveKit fixture |
| 3 | Camera selection and viewing | Implemented. Synthetic camera track tested through the native receiver. Physical camera needs a manual run |
| 4 | Local direct messages with user lookup, history and real-time updates | Implemented |
| 4 | Direct calls between accounts on the same server | Implemented. Ringing, cancellation, decline, answer and hangup tested with two clients |
| 4 | Replies, editing, deletions, reactions, attachments, search and typing indicators | Implemented through the existing Backspace endpoints |
| 4 | Emoji, sticker gallery, mentions, Markdown and link previews | Implemented. Sticker upload, rename, delete and sticker reactions exercised against Backspace 1.12 |
| 4 | Registration, profile text, group DMs, spaces, channels and invitations | Implemented for the connected server |
| 4 | Space member moderation and permission editors | Role assignment, kick and ban, role reordering and versioned channel or category overrides implemented. Fixture covers stale overrides |
| 4 | Multiple servers and federation | Per-origin sessions, peer spaces, friends, DMs and calls implemented. Two-server fixture covers peer reauthentication, message relay and LiveKit call lifecycle |
| 5 | WebView desktop layout, typography, login, channel chat and call dock | Implemented in egui. Compared with WebView reference screens |
| 5 | Uploaded user avatars in chat, profiles, direct messages and voice | Implemented. Server filename resolution and image retrieval tested |
| 5 | Session restoration, settings, responsive layout and speaking rings | Implemented for Windows. Session validated against Backspace after restart |
| 5 | Chat GIF picker, animated GIF playback, and voice-channel GIFs | Implemented. Voice GIF topic format matches WebView. Search uses the server's Klipy configuration |
| 5 | Voice call page and original Backspace sounds | Implemented. Voice artwork is visible only after joining its channel. Original cues decode and message playback was verified through Windows |
| 5 | Stream preview and viewer controls | Live preview, mini-player, adjacent voice chat, fullscreen, stream mute, quality selection, zoom and pan implemented |
| 5 | Account and privacy | Profile images, banner and avatar colors, local password rotation, discovery and activity controls tested against a loopback server |
| 5 | Space discovery and management | Browse, public join, admission by request, owner title, visibility, channels, categories and leaving tested. External listings open the connection form |
| 5 | Space settings | Space icon, color, 16:9 banner, member actions, owner transfer and deletion. The external listing switch follows the selected server’s discovery settings |
| 5 | Navigation and folders | Windows caption buttons, title bar history arrows, Alt+Left/Right, mouse history, sidebar resize and category collapse. Role colors, unread badges and primary-server folder sync implemented |
| 5 | Friends and direct messages | Cross-server discovery, mutual friends and spaces, request actions, removal confirmation, conversation picker and activity panel |
| 5 | Message search | Author, date range and file, image or link filters on both existing search routes. Results open the surrounding messages |
| 5 | Project information | Server version badge scoped to the primary account, release notes, support, feedback and source links |
| 5 | Appearance | Shared translation catalogs for five languages and local zoom controls. Some administration, media and error strings still use Russian |
| 5 | Server settings | Administrators can edit registration, discovery, federation, support card and upload settings |
| 5 | Visual comparison | A repeatable Windows fixture renders 16 scenes. Headless checks exercise five languages, click and drag input, and dialog bounds. Native font rasterization, icons and popup rendering still differ |
| 5 | Windows autostart, unread badges, notification sound rules | Implemented |
| 5 | Global shortcuts, tray, native notifications, deep links, updates and packaging | Implemented for Windows. Tests exercise deep-link forwarding, native asset selection and updater rollback |

`rust-anything` classified 249 web UI files as UI. Desktop behavior needs native
window and server integration tests alongside the separately recorded pure
functions. The migration keeps the existing client available for comparison.
