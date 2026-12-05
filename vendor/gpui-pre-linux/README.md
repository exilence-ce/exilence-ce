# Vendored `gpui-pre-linux`

[`gpui-pre-linux` 0.3.15](https://crates.io/crates/gpui-pre-linux/0.3.15) from crates.io, GPUI's Linux platform (a snapshot of Zed's `gpui_linux` at `zed@a36d485`), with one patch. The workspace `Cargo.toml` puts it in place of the published crate through `[patch.crates-io]`.

## The patch

`src/linux/wayland/window.rs`, in the `ext-background-effect` branch of the blur update: the blur region is built from the window area moved to origin `(0, 0)` instead of the area itself.

KWin 6.8 already offsets that region by the origin of the window's `xdg` window geometry, which is not at `(0, 0)` when the window draws its own shadow. Unpatched, the blur behind the glass themes sits shifted down and right by the shadow's width. Drop the patch once KWin or GPUI fixes the coordinate space.

The rest is the published crate unchanged, apart from the files `cargo package` adds (`Cargo.lock`, `Cargo.toml.orig`, `.cargo-ok`), which are left out.

## Guards

Cargo only warns when a patch matches nothing, so two checks stop the patch from dropping out of the build unnoticed:

- `app/Cargo.toml` pins `gpui-pre-linux = "=0.3.15"`. A GPUI update that needs another 0.3 version fails to resolve.
- `tools/check-vendored.sh`, run in CI, fails unless `Cargo.lock` holds this crate exactly once, as the path package. It catches a GPUI update that moves to another major version, which the pin would let in as a second, unpatched copy.

## On a GPUI upgrade

1. Find the `gpui-pre-linux` version the new GPUI needs: `gpui-pre-platform` pins it exactly.
2. Check whether that version still places the blur region as above. If it is fixed, delete this directory, the `[patch.crates-io]` entry and the pin, and stop here.
3. Otherwise replace this directory with the new version, keeping this README:
   ```sh
   curl -sSL https://crates.io/api/v1/crates/gpui-pre-linux/<version>/download | tar -xz
   ```
   Re-apply the patch, delete `Cargo.lock` and `Cargo.toml.orig`, and set the pin in `app/Cargo.toml` and the version in this README.
4. Build, check `cargo tree -i gpui-pre-linux` shows this path, and run `tools/check-vendored.sh`.
5. The release then runs the Linux desktop matrix in `docs/release-checklist.md`.
