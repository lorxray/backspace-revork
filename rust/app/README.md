# Backspace Native

Build the Windows x64 executable from this crate directory with Rust 1.97 or
newer, MSVC and the Windows SDK. Cargo reads the MSVC static-runtime settings
here and the LiveKit build downloads the corresponding libwebrtc archive.

The build uses LiveKit 0.12.1 from `rust/vendor/livekit`. Backspace stops the screen-share transceiver on
unpublish so WebRTC releases its encoder while the voice room stays connected.
[Upstream source](https://github.com/livekit/rust-sdks/tree/d3946c222a6fa9e87912f3fd6264fd9d8c2f19da/livekit) · [LiveKit issue #1277](https://github.com/livekit/rust-sdks/issues/1277)

```powershell
Set-Location rust/app
cargo build --locked --release
```

The executable is in `rust/app/target/release/backspace-native.exe`. Sign in
with an existing Backspace account. The client opens text channels and supports
message history and live messages. Enter sends and Shift+Enter inserts a line
break. The application remembers the last server and local settings under
`%LOCALAPPDATA%\BackspaceNative`. Windows DPAPI protects the saved session.
Use **Настройки → Моя учётная запись** to turn off saved sign-in or sign out.
Sign-in also offers registration on the selected server. Edit your display
name, bio, and status under the account settings.

The **Настройки → Приложение** page controls Windows autostart, closing to the
tray, notification balloons, shortcuts, and registration for `backspace://`
links. Clicking a message balloon opens its chat. Set a shortcut such as
`Ctrl+Alt+M` for a call action and apply it. Releasing the push-to-talk key
combination mutes the microphone. Windows can associate
links with Backspace Native through Default apps.

Create a portable EXE, full ZIP and SHA-256 manifest from the repository root.

```powershell
./rust/app/scripts/package-portable.ps1 -Publish never
```

In-app updates use Windows x64 native release assets with matching SHA-256
metadata. Download and installation are confirmed separately in
**Настройки → Приложение**. A packaged ZIP contains the exact portable EXE
and its accompanying documentation.

The desktop layout follows Backspace's WebView client. Use the left rail to
switch spaces or open direct messages. The channel sidebar shows categories
and the header button toggles the member roster. Click a member for their
profile or to start a direct chat. The native app bundles the same Inter
typeface used by the Russian web UI.
Under **Внешний вид**, select a zoom level from 75% to 150%, compact spacing,
member visibility, or GIF playback. Ctrl+Plus, Ctrl+Minus, and Ctrl+0 adjust
zoom. The channel list uses a green ring around the avatar when a participant
in the active voice room speaks.

Voice channels and direct calls start muted. Enable the microphone or
deactivate playback from the call panel. The voice channel opens a call view
with participant tiles and media controls. The voice dock reopens that view
when a text channel is selected. The arrows next to the microphone and
headphones open device controls. Adjust microphone volume and see its input
level while it is active. **Настройки → Голос** also has Backspace sound
effects volume and a test cue. The
call panel shows microphone permission and device errors. The channel sidebar
shows participants and their uploaded avatars even before you join a voice
channel. The chat icon in the voice channel row opens its text chat.
The space rail can create a space or join by invite, and the menu next to a
space title exposes creation of channels and categories and copying invite
links when the server grants those permissions. There are also editors for
roles and channel or category permissions.

The **Голос** page controls echo cancellation, automatic gain, RNNoise and
the microphone activation threshold. Echo cancellation uses a local playback
reference for Backspace's process. The microphone can continue operating if
Windows cannot provide that reference.

In a voice channel, select **Демонстрация экрана**. Choose a monitor or window,
preview it, and use **Настройки трансляции** to select resolution, frame rate,
codec and bitrate before starting. System audio is available with monitor capture.
It uses Windows application loopback capture and excludes Backspace's own playback.
During a share, open the screen button's menu to replace the source or toggle
system audio. Changing the source keeps the active LiveKit video publication.
Use **Смотреть стрим** on the participant's tile or in the call dock. Stopping
the share or leaving the voice channel stops capture.
The selected source has a live local preview. The viewer keeps the stream
open in a movable mini-player while browsing other chats, and can open the
voice room chat alongside the stream.

Choose a camera from the call panel to broadcast through LiveKit. In
**Видео участников**, select a camera or screen to view it.

Open **Личные сообщения** to see friends, manage requests, find an account on the
connected servers, or return to a recent conversation. Direct chat uses the same message
composer and history navigation as text channels. Use the phone button in
the chat header to call another account.
Use **+ → Подключённые серверы** in the space rail to connect a peer using a
federated identity or its own account. Peer spaces are available from the
same rail. The home server relays federated direct messages and calls.
The **+** button in the direct-message list creates a group from friends.
Right-click a conversation or message to see its available actions.
The composer supports files and clipboard images, with upload progress and
retry. Use **Поиск** or Ctrl+F to search server history and view surrounding
messages. The channel list displays server unread counts and the right-click
menu offers notification sound settings for spaces and channels.
Type `@` to look up mentions and use the stickers tab to upload or manage the
personal collection. Messages support Markdown and link preview cards.
Sticker renaming is available with a Backspace 1.12 server.
Use **GIF** in the composer to search through a server that has Klipy enabled
or send an HTTPS GIF URL. A voice channel's GIF is visible while connected to
that channel. Users who can manage it can choose a Klipy category, reuse a
recent GIF, or paste an HTTPS link in **Задать вайб**. Use the pencil or trash
button on the card to change or remove it. The image uses the same channel
topic format as the WebView client.

Run the server integration test after installing the repository dependencies.
It starts a loopback Backspace instance with a temporary database and tests
login, channel chat, local direct messages, history pagination and reconnect.

```powershell
node rust/app/scripts/server-smoke.mjs
```

Pass `--livekit <path-to-livekit-server.exe>` to that script to test the
voice channel lifecycle, direct calls, bidirectional synthetic voice,
screen video and audio, and camera tracks. Use LiveKit 1.9.11 for the
current Backspace deployment. Add `--federation` to launch a second Backspace
server for testing. Set `BACKSPACE_NATIVE_TEST_SERVER_DIR` to the server
package directory to test a different checkout with its installed dependencies.
On hosts with virtual network adapters, `BACKSPACE_NATIVE_TEST_MEDIA_IP`
can select a local IPv4 address for LiveKit media. The fixture signaling
servers listen on loopback.
On Windows, `BACKSPACE_NATIVE_TEST_SYSTEM_LOOPBACK=1` adds live system audio
switches to the screen fixture. Set `BACKSPACE_NATIVE_TEST_BROWSER` to a
Chromium executable to include a peer running the web client's LiveKit SDK.
The browser fixture loads the SDK from the server checkout's web package
dependencies and uses generated audio.

From the crate directory, run the Windows capture checks on an interactive desktop.

```powershell
cargo test --locked captures_synthetic_window_and_ends_after_close -- --ignored
cargo test --locked wasapi_process_only_captures_two_fixture_tones -- --ignored
```

The video test creates and closes a generated window. The audio test renders
short test tones and captures only the process playing them.

The [migration map](../MAP.md) tracks work toward full desktop parity.
