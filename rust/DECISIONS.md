# Native client decisions

## ADR-001 — Native Windows application

Build a separate x64 executable using egui and eframe with native windowing.
Render the application interface in Rust. The existing desktop client is the
behavior reference while the native client gains features. [eframe documentation](https://docs.rs/eframe/0.33.3/eframe/)

## ADR-002 — Existing server protocol

Use the current REST routes, WebSocket authentication and event payloads, and
LiveKit token endpoint. Tests may launch an isolated server with throwaway state.
Accept HTTP and HTTPS server addresses and prefer HTTPS when the address has no
scheme. Resolve instance discovery before submitting any credentials and pin the
origin for authenticated traffic.

## ADR-003 — Native media boundary

The voice milestone uses the official LiveKit Rust SDK with approval to link
libwebrtc. The client uses the Windows audio defaults and starts voice rooms
muted. The isolated test verifies signaling and decoded audio against the
LiveKit 1.9.11 version Backspace ships.
The screen and system-audio milestone can use Windows Graphics Capture and WASAPI
and publish distinct video and audio tracks in LiveKit. [LiveKit SDK](https://github.com/livekit/rust-sdks) ·
[Windows Graphics Capture](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture) ·
[WASAPI loopback](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/)
