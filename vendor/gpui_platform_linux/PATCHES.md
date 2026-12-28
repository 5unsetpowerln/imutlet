# gpui_platform_linux, kept in this repository

This is gpui_platform_linux 0.3.0 from crates.io (Apache-2.0, see LICENSE-APACHE),
used in place of the published crate through `[patch.crates-io]` in the workspace's
Cargo.toml, so that what the published crate lacks can be added here.

Changes from the published crate:

- Characters outside ASCII in `src/linux/platform.rs` (dead key strings) and
  `src/linux/wayland/client.rs` (test strings and a comment) are written as
  `\u{...}` escapes. The strings they make are the same.

To move to a newer gpui, copy the new release over `src/` and `Cargo.toml`, escape
its characters outside ASCII again, and apply the changes listed here.
