"""Prints the instants (Unix microseconds) and the UTC calendar parts that std:time's utc_datetime and
utc_weekday are checked against, computed with Python's datetime (standard library only):

    python3 -I expected_utc_parts.py

The output is two lines: the instants, comma-separated, then the expected text, one
`year-month-day hour:minute:second.microsecond isoweekday` per instant, joined by commas. The set
covers the first and last microsecond Python's datetime supports, the epoch and the instants
around it, leap days (including 1900, 2000 and 2100), day and year turns, and a fixed pseudo-random
spread across years 1 to 9999 (so far before 1970 and far after).
"""

import random
from datetime import datetime, timedelta, timezone

EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)


def micros(moment):
    return (moment - EPOCH) // timedelta(microseconds=1)


def parts(value):
    moment = EPOCH + timedelta(microseconds=value)
    return (
        f"{moment.year}-{moment.month}-{moment.day} {moment.hour}:{moment.minute}:{moment.second}"
        f".{moment.microsecond} {moment.isoweekday()}"
    )


def instants():
    values = [
        micros(datetime(1, 1, 1, tzinfo=timezone.utc)),
        micros(datetime(9999, 12, 31, 23, 59, 59, 999999, tzinfo=timezone.utc)),
        0, 1, -1, 86399999999, 86400000000, -86400000000, -86400000001,
    ]
    for year in (1, 4, 100, 400, 1582, 1600, 1700, 1900, 1969, 1970, 2000, 2023, 2024, 2100, 2400, 9996):
        for month, day in ((1, 1), (2, 28), (3, 1), (12, 31)):
            values.append(micros(datetime(year, month, day, 12, 34, 56, 789012, tzinfo=timezone.utc)))
        if year % 4 == 0 and (year % 100 != 0 or year % 400 == 0):
            values.append(micros(datetime(year, 2, 29, 0, 0, 0, tzinfo=timezone.utc)))
            values.append(micros(datetime(year, 2, 29, 23, 59, 59, 999999, tzinfo=timezone.utc)))
        if year > 1:
            values.append(micros(datetime(year, 1, 1, tzinfo=timezone.utc)) - 1)
    rng = random.Random(20261201)
    low = micros(datetime(1, 1, 1, tzinfo=timezone.utc))
    high = micros(datetime(9999, 12, 31, 23, 59, 59, 999999, tzinfo=timezone.utc))
    for _ in range(160):
        values.append(rng.randint(low, high))
    for _ in range(80):
        values.append(rng.randint(-5 * 365 * 86400 * 10**6, 60 * 365 * 86400 * 10**6))
    return values


if __name__ == "__main__":
    values = instants()
    print(",".join(str(value) for value in values))
    print(",".join(parts(value) for value in values))
