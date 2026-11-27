# Native Backspace migration

The Windows x64 client lives in [app](app/README.md). The target is an independent
Rust application with feature parity against the existing Backspace server and
desktop client. [Decisions](DECISIONS.md) · [Glossary](GLOSSARY.md)

| Wave | Scope | Status |
| --- | --- | --- |
| 1 | Sign in to a configured server, browse spaces and text channels, read history, send and receive messages | Implemented |
| 1 | Parse and identify sticker tokens | Ported. 488 recorded cases match |
| 2 | Join and leave voice rooms, mute, deafen and signaling reconnection | Implemented. Loopback media and voice state tested |
| 2 | Windows audio device selection and microphone diagnostics | Implemented. Device enumeration and unavailable input tested. Physical capture and playback need a manual run |
| 3 | Screen sharing, watching a share and optional system audio | Implemented on Windows. Video and audio transport, capture of a synthetic window, and process-scoped WASAPI tested |
| 3 | Camera selection and viewing | Implemented. Synthetic camera track tested through the native receiver. Physical camera needs a manual run |
| 4 | Local direct messages with user lookup, history and real-time updates | Implemented |
| 4 | Direct calls between accounts on the same server | Implemented. Ringing, cancellation, decline, answer and hangup tested with two clients |
| 4 | Federation, replies, emoji, reactions, attachments, search, invites and accounts | Planned |
| 5 | WebView desktop layout, typography, login, channel chat and call dock | Implemented in egui. Compared with WebView reference screens |
| 5 | Settings, global shortcuts, tray, notifications, deep links, updates and packaging parity | Planned |

`rust-anything` classified 249 web UI files as UI. Desktop behavior needs native
window and server integration tests alongside the separately recorded pure
functions. The migration keeps the existing client available for comparison.
