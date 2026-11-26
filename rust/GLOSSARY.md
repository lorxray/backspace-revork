# Native client terms

| Backspace term | Rust representation |
| --- | --- |
| Instance | Canonical server origin in `Session` |
| Space | `api::Space`, the container for channels and members |
| Channel | `api::Channel`, a text or voice room |
| Message | `api::ChatMessage`, a chat item with a string ID and Unix-millisecond timestamp |
| Session | `api::Session`, the signed-in user, bearer token, and server origin |
