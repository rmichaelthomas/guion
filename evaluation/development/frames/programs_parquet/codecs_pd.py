import time
import pyarrow as pa

data = open("data/rows.csv", "rb").read()
print("raw", len(data))
for name in ("gzip", "zstd", "snappy", "lz4_raw"):
    codec = pa.Codec(name, compression_level=3) if name == "zstd" else pa.Codec(name)
    best_pack = best_unpack = 1e9
    packed = codec.compress(data, asbytes=True)
    for _ in range(3):
        start = time.perf_counter()
        packed = codec.compress(data, asbytes=True)
        middle = time.perf_counter()
        codec.decompress(packed, decompressed_size=len(data), asbytes=True)
        end = time.perf_counter()
        best_pack = min(best_pack, (middle - start) * 1000)
        best_unpack = min(best_unpack, (end - middle) * 1000)
    print(name, len(packed), round(best_pack), round(best_unpack))
