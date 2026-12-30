# Releasing Swar

## First public source release

1. Push the reviewed source tree to `https://github.com/ragibcs/swar`.
2. In GitHub repository settings, select Apache-2.0 (already present as `LICENSE`), enable Issues, and keep Actions enabled.
3. Push a version tag such as `v0.2.0`. `.github/workflows/release.yml` runs format, Clippy, tests, and an optimized build, then attaches a source archive and SHA-256 file to a GitHub release.
4. Check the generated release page and download/check the archive before announcing it.

## Arch package

`packaging/arch/PKGBUILD` builds from the checked-out source tree. From the repository root:

```sh
cd packaging/arch
makepkg -s
sudo pacman -U ./swar-0.2.0-1-x86_64.pkg.tar.zst
```

For an AUR submission, maintain a separate `swar` packaging repository. Set `source` in its PKGBUILD to the tagged GitHub archive and replace `sha256sums` with the archive checksum from the GitHub release. Run `makepkg --verifysource`, `makepkg -s`, then `namcap` on the PKGBUILD and package. Do not put model weights in the package; install them after package install with `swar model install`.

Enable the optional user service with `systemctl --user enable --now swar.service`. Package removal does not remove user models or settings.

## ASR backend extension

Implement `swar_engine::backend::{AsrBackend, AsrSession}` for an offline engine. Convert recognizer output into `swar_core::AsrEvent`, publish model hashes and license notices, and add a registry/config selection only after model installation and daemon-worker protocol support are implemented. The current shipped app remains TinyASR-only; the trait is the stable integration seam, not yet a runtime plugin loader.
