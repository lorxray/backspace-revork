# Backspace Native

Build the Windows x64 executable from this crate directory with Rust 1.97 or
newer, MSVC and the Windows SDK. Cargo reads the MSVC static-runtime settings
here and the LiveKit build downloads the corresponding libwebrtc archive.

```powershell
Set-Location rust/app
cargo build --locked --release
```

The executable is in `rust/app/target/release/backspace-native.exe`. Sign in
with an existing Backspace account. The client opens text channels and supports
message history and live messages. Enter sends and Shift+Enter inserts a line
break. The application remembers the last server address under
`%LOCALAPPDATA%\BackspaceNative`.

For voice channels, the client uses the system audio defaults and starts muted.
Enable the microphone or deactivate playback from the call panel.

Run the server integration test after installing the repository dependencies.
It starts a loopback Backspace instance with a temporary database and tests
login, pagination, message sending, receiving and logout.

```powershell
node rust/app/scripts/server-smoke.mjs
```

Pass `--livekit <path-to-livekit-server.exe>` to that script to test the
voice channel lifecycle and bidirectional synthetic tones as well. Use the
Windows LiveKit 1.9.11 executable to match Backspace's deployment.

The [migration map](../MAP.md) tracks work toward full desktop parity.
