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
Windows WASAPI supplies mono PCM to a LiveKit microphone track. LiveKit's
platform audio module handles playback. The client opens microphone capture
after the user enables it and stops it when the microphone is muted.
The native microphone chain applies WebRTC echo cancellation and automatic
gain, an optional activation threshold, and the RNNoise implementation from
nnnoiseless. WASAPI provides the Backspace playback reference. [nnnoiseless](https://docs.rs/nnnoiseless/0.5.2/nnnoiseless/)
The screen and system-audio milestone can use Windows Graphics Capture and WASAPI
and publish distinct video and audio tracks in LiveKit. [LiveKit SDK](https://github.com/livekit/rust-sdks) ·
[Windows Graphics Capture](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture) ·
[WASAPI loopback](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/)

## ADR-004 — Screen source and system audio

The Windows picker grants access to a single display or window. Backspace
also offers a list of monitors it can identify directly. System audio starts
only with an explicit opt-in and a monitor chosen from that list. WASAPI
application loopback excludes Backspace's process tree. It needs a supported
Windows build and has no default-endpoint fallback.

LiveKit receives distinct screen video and system audio tracks. The viewer
subscribes to the selected participant. Deafen also silences incoming screen
audio. Source swaps stage the new capture before sending its frames over the
existing video publication. Toggling audio changes the audio publication.
Ending a share, losing video publish permission, or disconnecting stops the
capture. Losing audio publish permission stops the loopback track.
The [Windows picker API](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturepicker)
and [application loopback API](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/)
define the capture boundaries.
