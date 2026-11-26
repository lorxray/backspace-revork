# Native client checkpoint

Use the [migration map](MAP.md) and [decisions](DECISIONS.md) for the next
milestone. The native Windows crate and its fixture commands are documented in
[app](app/README.md).

The text workflow and voice room lifecycle have been tested against a loopback
Backspace server. LiveKit 1.9.11 delivered two distinct test tones between two
native participants. Actual Windows microphone and speaker checks still need a
device test. The [sticker validator](stickers-rs/README.md) matches its recorded
TypeScript behavior in 488 cases.
