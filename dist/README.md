# Farma distribution

GitHub Release assets contain the per-user installer, executable archives and their SHA-256 companions. [Download Farma v0.25.0](https://github.com/mpakus/farma/releases/tag/v0.25.0)

To create an archive for the current platform in this directory, run from the checkout root.

```sh
python3 scripts/package.py --output dist
```

Once all four archives are present, run `python3 scripts/install_assets.py` to generate `dist/install.sh` and the Homebrew formula `dist/farma.rb`.

[Packaging and clean-install checks](../docs/install.md)
