# Linux startup adapter

The iced_winit directory contains the MIT-licensed iced_winit 0.13.0
crate from crates.io. The original crate checksum is
f44cd4e1c594b6334f409282937bf972ba14d31fedf03c23aa595d982a2fda28.
The matching iced license is included. Only src/program.rs is changed
from the crate source. Cargo.toml at the repository root selects it.

On Linux, Metapad uses only iced's tiny-skia renderer. Its softbuffer
context needs a display handle at startup and receives a real window
when it creates the surface. The adapter owns the display handle,
forwards the display query and reports an unavailable window handle
during startup. No raw handles are manufactured. The real editor keeps
the ordinary winit settings, minimum size and decorations. The two
channel reads use try_recv from the locked futures-channel release.

Before enabling a different renderer, revisit its initialization contract.
When upgrading iced, check whether it already initializes without the
hidden toplevel. Remove the patch if upstream supports that path.
Use scripts/check-wayland.sh and the instructions in DEVELOPMENT.md.

## Committing the first Wayland configuration

The winit directory contains winit 0.30.13 under its included Apache 2.0
license. The crates.io checksum before modification is
a6755fa58a9f8350bd1e472d4c3fcc25f824ec358933bba33306d0b63df5978d.
Only src/platform_impl/linux/wayland/state.rs differs in the Rust source.
This distribution omits four keyboard illustrations from docs/res.
The API documentation links to the upstream images. Their attribution
file remains in docs/res.
The patch is in WindowHandler::configure. Smithay Client Toolkit 0.19
has already queued ack_configure before this callback. For the first
configure, commit the acknowledgment and flush before initializing
client-side decorations, calculating geometry or drawing. A slow first
render can otherwise leave the compositor with a pending acknowledgment
through its suspend timeout. Do not send an extra ack or commit here for
subsequent configure events. Those must stay synchronized with drawing.
Recheck the call order when updating winit or Smithay Client Toolkit.
