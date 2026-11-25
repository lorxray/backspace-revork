# Backspace for Windows on Tauri

Build from the repository root with Rust 1.97 or newer, the x64 MSVC tools
and Windows SDK, WebView2, and the repository's pnpm version.

```powershell
corepack pnpm --filter @backspace/desktop build:tauri
```

The standalone executable is `packages/desktop/src-tauri/target/release/backspace-tauri.exe`.
It packages the React client and opens it at the origin of the Backspace server
selected in the picker. The Windows profile lives under
`%LOCALAPPDATA%\com.backspace.desktop.rust`. Sign in once in the new profile.

The current port includes server selection, tray and window lifecycle, messaging,
and the web client's LiveKit path. Electron-specific updates, global hotkeys,
deep links and capture-source behavior need separate migration work.
