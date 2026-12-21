"""Lists the time zones whose first transition in the tz database keeps the offset of the zone's local mean time.

C++ ORC (the library of pyarrow and pyorc) reads a wall-clock timestamp from before a zone's first transition with the offset
the zone has right after that transition. A zone whose first transition only renames the local mean time (Moscow's `MMT`,
St. John's `NST`) keeps the mean time's offset there; any other zone has the offset of its first change. The reader in
`packages/frames/src/orc.gu` (`orc_flat_zones`) carries the first kind as a list; this prints it:

    python3 -I orc_zones.py
"""
import os
import zoneinfo
from zoneinfo import _common

def flat_zones():
    names = sorted(zoneinfo.available_timezones())
    flat = []
    for name in names:
        path = None
        for directory in zoneinfo.TZPATH:
            candidate = os.path.join(directory, name)
            if os.path.isfile(candidate):
                path = candidate
                break
        if path is None:
            continue
        with open(path, 'rb') as handle:
            index, times, offsets, dst, abbr, rule = _common.load_data(handle)
        if times and offsets[index[0]] == offsets[0]:
            flat.append(name)
    return flat


if __name__ == "__main__":
    flat = flat_zones()
    print(len(flat), 'zones')
    print(' '.join(flat))
