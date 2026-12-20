"""Writes packages/frames/fixtures/binary/hdf5/raw/szip.h5 and tests_hdf5_szip.gu: datasets compressed with the szip filter (id 4).
netCDF4 (built on an HDF5 that has the szip coding) writes them, so this script runs in an environment that has netCDF4 and numpy, not
in the h5py environment of the other generators (that h5py has no szip, which is also why the expected values come from the arrays written
here rather than from a read).
    python3 make_hdf5_szip.py     (with netCDF4 installed)
"""
import os
import sys

import netCDF4
import numpy as np

PKG = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames")


HOSTILE = """# Damaged and impossible chunks are an Err, never a fault.
fn stream(first: Int, rest: Int, more: Int) -> Bytes:
    var parts: List[Int] = [first % 256, first // 256, 0, 0]
    var at = 0
    while at < more:
        set parts = list_push(parts, (rest * (at + 7) + at * at) % 256)
        set at = at + 1
    return bytes_from_ints(parts)

fn is_err(params: List[Int], data: Bytes, expected: Int) -> Bool:
    match h5_szip(params, data, expected):
        Ok(out):
            return false
        Err(problem):
            return true

fn survives(params: List[Int], data: Bytes, expected: Int) -> Bool:
    match h5_szip(params, data, expected):
        Ok(out):
            return len(out) == expected
        Err(problem):
            return true

fn test_szip_few_parameters() -> Unit:
    assert(is_err([169, 16, 32], stream(64, 1, 20), 64))

fn test_szip_size_that_is_not_the_chunk() -> Unit:
    assert(is_err([169, 16, 16, 64], stream(60, 1, 20), 64))

fn test_szip_cut_short() -> Unit:
    assert(is_err([169, 16, 16, 64], stream(128, 3, 2), 128))
    assert(is_err([169, 16, 16, 64], bytes_from_ints([1, 2]), 128))

fn test_szip_bits_other_than_8_16_32_64() -> Unit:
    assert(is_err([169, 16, 24, 64], stream(96, 1, 40), 96))
    assert(is_err([169, 16, 12, 64], stream(96, 1, 40), 96))

fn test_szip_options_without_a_coder() -> Unit:
    assert(is_err([128, 16, 16, 64], stream(128, 1, 40), 128))
    assert(is_err([164, 16, 16, 64], stream(128, 1, 40), 128))

fn test_szip_pixels_per_block_that_cannot_be() -> Unit:
    assert(is_err([169, 0, 16, 64], stream(128, 1, 40), 128))
    assert(is_err([169, 15, 16, 64], stream(128, 1, 40), 128))
    assert(is_err([169, 128, 16, 64], stream(128, 1, 40), 128))
    assert(is_err([169, 16, 16, 0], stream(128, 1, 40), 128))

fn test_szip_a_size_that_is_not_whole_values() -> Unit:
    assert(is_err([169, 16, 32, 64], stream(30, 1, 40), 30))

fn test_szip_garbage_never_faults() -> Unit:
    var seed = 1
    while seed < 60:
        assert(survives([169, 16, 16, 50], stream(200, seed, 150), 200))
        assert(survives([141, 8, 16, 50], stream(200, seed * 7, 150), 200))
        assert(survives([169, 32, 8, 100], stream(100, seed * 3, 90), 100))
        assert(survives([169, 8, 32, 25], stream(400, seed * 5, 300), 400))
        assert(survives([177, 16, 64, 40], stream(320, seed * 11, 300), 320))
        set seed = seed + 1

fn test_szip_a_stream_of_zero_blocks_does_not_run_past_its_scanline() -> Unit:
    var parts: List[Int] = [128, 0, 0, 0]
    var at = 0
    while at < 64:
        set parts = list_push(parts, 0)
        set at = at + 1
    assert(survives([169, 16, 16, 64], bytes_from_ints(parts), 128))
    assert(survives([141, 16, 8, 64], bytes_from_ints([64, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255]), 64))

# A run of zero blocks that reaches far past the chunk's own output (64 values) costs nothing: the run is a count, not 500,000 blocks of 64
# values to make. The scanline is 2^30 values, so the run fits it; the old decoder made every block (ten seconds of work for this chunk).
fn zero_run(ppb: Int, bytes_of_zeros: Int) -> Bytes:
    var parts: List[Int] = [64, 0, 0, 0]
    var at = 0
    while at < bytes_of_zeros:
        set parts = list_push(parts, 0)
        set at = at + 1
    set parts = list_push(parts, 1)
    return bytes_from_ints(parts)

fn test_szip_a_run_of_zero_blocks_past_the_output_stops_at_once() -> Unit:
    assert(survives([40, 64, 8, 1073741824], zero_run(64, 62500), 64))
    assert(survives([40, 2, 8, 1073741824], zero_run(2, 62500), 64))
    assert(survives([36, 64, 8, 1073741824], zero_run(64, 250000), 64))
    match h5_szip([40, 64, 8, 1073741824], zero_run(64, 62500), 64):
        Ok(out):
            assert(len(out) == 64)
        Err(_problem):
            assert(false)

fn test_szip_a_run_of_zero_blocks_fills_the_scanline_with_the_sample_before() -> Unit:
    # id 000, low-entropy bit 0, the 8-bit reference sample 77, then the run: a count of 3 zero bits and a one = 4 blocks of 8 values
    # (0001: three zeros then the one is a run of 4 blocks)
    match h5_szip([40, 8, 8, 32], bytes_from_ints([32, 0, 0, 0, 4, 209]), 32):
        Ok(out):
            assert(len(out) == 32)
            assert(bytes_to_ints(out)[0] == 77)
            assert(bytes_to_ints(out)[31] == 77)
        Err(_problem):
            assert(false)
""".split("\n")


def smooth(rng, n, dt, step=300, base=1000):
    return (np.cumsum(rng.integers(-step, step, n)) + base).astype(dt)


def build(rng):
    cases = []  # (name, array, coding, ppb, chunks, big_endian, shuffle)
    for dt in ("u1", "i1"):
        for coding in ("nn", "ec"):
            cases.append(("%s_%s_16" % (dt, coding), (np.cumsum(rng.integers(-3, 4, 700)) + 20).astype(dt), coding, 16, (256,), False, False))
    cases.append(("u1_random", rng.integers(0, 256, 512).astype("u1"), "ec", 16, (256,), False, False))
    for dt in ("i2", "u2"):
        for coding in ("nn", "ec"):
            for ppb in (8, 16, 32):
                cases.append(("%s_%s_%d" % (dt, coding, ppb), smooth(rng, 1100, dt), coding, ppb, (500,), False, False))
    cases.append(("i2_big", smooth(rng, 1000, "i2"), "nn", 16, (500,), True, False))
    cases.append(("u2_big_ec", smooth(rng, 1000, "u2"), "ec", 8, (500,), True, False))
    cases.append(("i2_random", rng.integers(-32768, 32768, 600).astype("i2"), "nn", 16, (300,), False, False))
    cases.append(("i2_constant", np.full(600, 1234, dtype="i2"), "nn", 16, (300,), False, False))
    cases.append(("i2_zeros", np.zeros(600, dtype="i2"), "ec", 32, (300,), False, False))
    for dt in ("i4", "u4"):
        for coding in ("nn", "ec"):
            for ppb in (8, 16, 32):
                cases.append(("%s_%s_%d" % (dt, coding, ppb), smooth(rng, 900, dt, 2000, 100000), coding, ppb, (300,), False, False))
    cases.append(("i4_big", smooth(rng, 900, "i4", 2000, 100000), "nn", 16, (300,), True, False))
    cases.append(("i4_big_ec", smooth(rng, 900, "i4", 2000, 100000), "ec", 16, (450,), True, False))
    cases.append(("i4_random", rng.integers(-2 ** 31, 2 ** 31, 400).astype("i4"), "nn", 16, (200,), False, False))
    cases.append(("i4_negative", -smooth(rng, 400, "i4", 5000, 50000), "nn", 8, (200,), False, False))
    cases.append(("i4_shuffled", smooth(rng, 900, "i4", 2000, 100000), "nn", 16, (300,), False, True))
    cases.append(("f4_nn", (smooth(rng, 800, "i4", 50, 1000) * 0.25).astype("f4"), "nn", 16, (400,), False, False))
    cases.append(("f4_big", (smooth(rng, 800, "i4", 50, 1000) * 0.25).astype("f4"), "ec", 16, (400,), True, False))
    cases.append(("f8_nn", smooth(rng, 800, "i8", 50, 1000) * 0.25, "nn", 16, (400,), False, False))
    cases.append(("f8_big", smooth(rng, 800, "i8", 50, 1000) * 0.25, "nn", 32, (400,), True, False))
    cases.append(("i8_nn", smooth(rng, 800, "i8", 100000, 10 ** 12), "nn", 16, (400,), False, False))
    cases.append(("i8_ec", smooth(rng, 800, "i8", 100000, 10 ** 12), "ec", 8, (400,), False, False))
    cases.append(("i8_big", smooth(rng, 800, "i8", 100000, 10 ** 12), "nn", 16, (400,), True, False))
    cases.append(("i8_shuffled", smooth(rng, 800, "i8", 100000, 10 ** 12), "nn", 16, (400,), False, True))
    cases.append(("i4_2d", smooth(rng, 40 * 30, "i4", 700, 5000).reshape(40, 30), "nn", 16, (20, 15), False, False))
    cases.append(("i2_2d", smooth(rng, 24 * 50, "i2", 90, 300).reshape(24, 50), "ec", 8, (8, 25), False, False))
    return cases


def main():
    path = os.path.join(PKG, "fixtures", "binary", "hdf5", "raw", "szip.h5")
    if os.path.exists(path):
        os.remove(path)
    rng = np.random.default_rng(14)
    cases = build(rng)
    ds = netCDF4.Dataset(path, "w", format="NETCDF4")
    for name, arr, coding, ppb, chunks, big, shuffle in cases:
        dims = []
        for k, size in enumerate(arr.shape):
            dn = "%s_d%d" % (name, k)
            ds.createDimension(dn, size)
            dims.append(dn)
        v = ds.createVariable(name, arr.dtype, tuple(dims), compression="szip", szip_coding=coding,
                              szip_pixels_per_block=ppb, chunksizes=chunks, shuffle=shuffle, endian="big" if big else "little")
        v[:] = arr
    ds.close()
    lines = ["# Generated by evaluation/development/frames/make_hdf5_szip.py: the szip filter (id 4) as netCDF4 writes it (`fixtures/binary/hdf5/raw/szip.h5`);",
             "# each dataset reads as the array the script wrote.", "", 'import "src/lib.gu"', 'import "src/hdf5_filters.gu"', 'import "std:text"', "", "fn main() -> Int:", "    return 0", "",
             "fn joined(name: Text) -> Text:", '    match hdf_dataset("fixtures/binary/hdf5/raw/szip.h5", name):', "        Ok(frame):", "            var cells: List[Text] = []",
             "            for c in frame_columns(frame):", "                var at = 0", "                while at < column_len(c):",
             "                    set cells = list_push(cells, column_cell_text(c, at))", "                    set at = at + 1", '            return text_join(cells, ",")',
             "        Err(problem):", "            return problem.code + problem.message", ""]
    for name, arr, *_ in cases:
        # a two-dimensional dataset reads as one column per last-axis position... the test joins its columns one after the other
        if arr.ndim == 2:
            vals = [x for col in range(arr.shape[1]) for x in arr[:, col]]
        else:
            vals = list(arr)
        text = ",".join(repr(float(x)) if arr.dtype.kind == "f" else str(int(x)) for x in vals)
        lines += ["fn test_szip_%s() -> Unit:" % name, '    assert(joined("%s") == "%s")' % (name, text), ""]
    lines += HOSTILE
    open(os.path.join(PKG, "tests_hdf5_szip.gu"), "w").write("\n".join(lines))
    print(len(cases), "cases")


if __name__ == "__main__":
    main()
