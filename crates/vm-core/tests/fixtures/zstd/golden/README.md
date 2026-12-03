# Golden decompression files

These four `.zst` files come from the zstd repository (`tests/golden-decompression/`), tag `v1.5.7`, commit `f8745da6ff1ad1e7bab384bd1f9d742439278e99`, <https://github.com/facebook/zstd>. They are used under the BSD license in `LICENSE`. Each `.src` is the file libzstd 1.5.7 decodes it to.

`../golden-errors/` holds the three files of `tests/golden-decompression-errors/` of the same commit: frames libzstd refuses.
