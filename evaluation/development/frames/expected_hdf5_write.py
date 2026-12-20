"""Generates packages/frames/tests_hdf5_write.gu: each test reads a key of a pandas fixture with the Guion reader, writes it with the
Guion writer (fixed or table) to fixtures/binary/hdf5/_written, reads the written file back and compares it with the lines pandas
gives for the fixture. verify_hdf5_written.py then opens every written file with pandas and h5py. Run it after expected_hdf5_pandas.py
with the venv of this directory."""
import os
import sys
import warnings

import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import expected_hdf5_pandas as base  # noqa: E402

warnings.simplefilter("ignore")
cases = c.Cases("the pandas HDF5 fixtures (Guion's writer)", "expected_hdf5_write.py")
REL = "fixtures/binary/hdf5/pandas/"

TABLE_SKIP = ("c_", "fletcher")  # read-only filters are tested by the reader
ROTATION = [("zlib", 0), ("zlib", 5), ("bzip2", 9), ("lzo", 5), ("blosc", 4), ("zlib", 1), ("blosc:zstd", 3), ("bzip2", 1), ("blosc:lz4", 9),
            ("lzo", 1), ("zlib", 9), ("blosc:zlib", 2), ("bzip2", 5), ("blosc:blosclz", 6), ("blosc:lz4hc", 5), ("bzip2", 0)]
EXTRA = '''
fn round_trip(name: Text, src: Text, key: Text, format: Text, series: Bool, lib: Text, level: Int, want: List[Text]) -> Unit:
    let dest = "fixtures/binary/hdf5/_written/" + format + "_" + name + ".h5"
    match frame_read_hdf(src, key):
        Err(problem):
            write_text("fixtures/binary/_diff_w_" + name + ".txt", "read: " + problem.code + ": " + problem.message + "\\n")
            assert(false)
        Ok(frame):
            let opts = hdf_write_options()
            let used = HdfWriteOptions(format, "w", false, ["*"], level, lib, opts.min_itemsize, "", false, true, "UTF-8", "strict", series)
            match frame_write_hdf_with(frame, dest, key, used):
                Err(problem):
                    write_text("fixtures/binary/_diff_w_" + name + ".txt", "write: " + problem.code + ": " + problem.message + "\\n")
                    assert(false)
                Ok(size):
                    assert(size > 0)
                    expect("w_" + name, frame_read_hdf(dest, key), want)
'''


def main():
    os.makedirs(os.path.join(c.PKG, "fixtures", "binary", "hdf5", "_written"), exist_ok=True)
    n = 0
    for fmt in ("fixed", "table"):
        path = os.path.join(base.OUT, fmt + ".h5")
        with pd.HDFStore(path, mode="r") as s:
            for k in s.keys():
                name = k.strip("/")
                if "/meta/" in k or name.startswith(TABLE_SKIP) and fmt == "table":
                    continue
                if name in ("empty_rows", "empty_cols") and fmt == "table":
                    continue
                obj = s.get(k)
                series = "series" in name
                want = base.lines_of(obj)
                # every test writes with a compression: the named ones with the library they name, the others rotating through the
                # libraries and levels (level 0 writes none)
                if name == "bzip2":
                    lib, level = "bzip2", 5
                elif name == "zlib":
                    lib, level = "zlib", 9
                else:
                    lib, level = ROTATION[n % len(ROTATION)]
                n += 1
                cases.case_assert("write_%s_%s" % (fmt, name.replace("/", "_")), '    round_trip("%s", "%s", "%s", "%s", %s, "%s", %d, %s)' % (
                    name, REL + fmt + ".h5", name, fmt, "true" if series else "false", lib, level, c.lst(want)))
    cases.write(os.path.join(c.PKG, "tests_hdf5_write.gu"), imports=("src/lib.gu", "std:text", "std:fs"), extra=EXTRA)


if __name__ == "__main__":
    main()
