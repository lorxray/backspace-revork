# Backspace Native

Build the Windows x64 executable from the repository root with Rust 1.97 or
newer, MSVC and the Windows SDK.

```powershell
cargo build --locked --release --manifest-path rust/app/Cargo.toml
```

The executable is in `rust/app/target/release/backspace-native.exe`. Sign in
with an existing Backspace account. The client opens text channels and supports
message history and live messages. Enter sends and Shift+Enter inserts a line
break. The application remembers the last server address under
`%LOCALAPPDATA%\BackspaceNative`.

Run the server integration test after installing the repository dependencies.
It starts a loopback Backspace instance with a temporary database and tests
login, pagination, message sending, receiving and logout.

```powershell
node rust/app/scripts/server-smoke.mjs
```

The [migration map](../MAP.md) tracks work toward full desktop parity.
