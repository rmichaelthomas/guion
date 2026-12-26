Small pictures written by Pillow 13.0.0 (libjpeg-turbo, libwebp) from seeded noise, with the CRC-32 of
the pixels Pillow reads back in expected.txt.

`arithmetic*.jpg` and `twelve*.jpg` were written by `cjpeg` of libjpeg-turbo 3.2.1; the CRC-32 is of
the pixels `djpeg` gives, a 12-bit sample `v` taken as `v << 4 | v >> 8` in two bytes, high first.

`fax-*.tif` are one bilevel picture written by Pillow and `tiffcp` in TIFF's compressions 2, 3 (two
dimensions, fill bits, low bit first) and 4; the three CRC-32s are the same.

`partitions*.webp` are lossy pictures of 2 and 8 token partitions, written through libwebp's
`WebPConfig.partitions` (method 2); the CRC-32 is of the pixels libwebp reads.
