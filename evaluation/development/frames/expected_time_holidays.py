"""Cross-checks holiday calendars against pandas 3.1.1. Used by build_tests_time.py."""
import pandas as pd
from pandas.tseries import holiday as H
from dateutil.relativedelta import MO, TU, TH, FR, SA, SU

EPOCH = pd.Timestamp("1970-01-01")


def lit(values):
    return "[" + ", ".join('"%s"' % v for v in values) + "]"


def us(ts):
    return str(int((ts - EPOCH) / pd.Timedelta(1, "us")))


def days(ts):
    return (ts - EPOCH).days


def cases():
    out = []
    cal = H.USFederalHolidayCalendar()
    for start, end in (("2000-01-01", "2030-12-31"), ("2021-06-01", "2022-06-30"), ("2010-01-01", "2010-12-31"), ("2024-11-01", "2025-02-01")):
        exp = cal.holidays(start, end)
        out.append(("us_federal_%s_%s" % (start[:4], end[:4]), 'tt_epoch_us_ok(calendar_holidays(calendar_us_federal(), tt_ts("%sT00:00:00Z"), tt_ts("%sT00:00:00Z"))) == %s' % (start, end, lit([us(t) for t in exp]))))
    names = cal.holidays("2024-01-01", "2024-12-31", return_name=True)
    out.append(("us_federal_names", 'tt_names(unwrap(calendar_holiday_names(calendar_us_federal(), tt_ts("2024-01-01T00:00:00Z"), tt_ts("2024-12-31T00:00:00Z")))) == %s' % lit(list(names.values))))
    # each rule alone
    singles = [("good_friday", H.GoodFriday, "holiday_good_friday()"), ("easter_monday", H.EasterMonday, "holiday_easter_monday()"), ("mlk", H.USMartinLutherKingJr, "holiday_us_martin_luther_king()"),
               ("memorial", H.USMemorialDay, "holiday_us_memorial_day()"), ("thanksgiving", H.USThanksgivingDay, "holiday_us_thanksgiving()"), ("columbus", H.USColumbusDay, "holiday_us_columbus_day()"), ("labor", H.USLaborDay, "holiday_us_labor_day()"), ("presidents", H.USPresidentsDay, "holiday_us_presidents_day()")]
    for tag, rule, expr in singles:
        exp = rule.dates("2015-01-01", "2030-12-31")
        out.append(("rule_" + tag, 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [%s]), tt_ts("2015-01-01T00:00:00Z"), tt_ts("2030-12-31T00:00:00Z"))) == %s' % (expr, lit([us(t) for t in exp]))))
    # observances on a fixed date across years (Jan 1 .. Dec 25 on all weekdays)
    for obs in ("nearest_workday", "sunday_to_monday", "next_monday", "next_monday_or_tuesday", "previous_friday", "next_workday", "previous_workday", "before_nearest_workday", "after_nearest_workday", "weekend_to_monday"):
        rule = H.Holiday("x", month=3, day=17, observance=getattr(H, obs))
        exp = rule.dates("2015-01-01", "2030-12-31")
        out.append(("observance_" + obs, 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [holiday_with_observance(holiday_rule("x", 3, 17), "%s")]), tt_ts("2015-01-01T00:00:00Z"), tt_ts("2030-12-31T00:00:00Z"))) == %s' % (obs, lit([us(t) for t in exp]))))
    # a custom rule set: start/end, days_of_week, exclude, year
    r = H.Holiday("Custom", month=7, day=4, start_date="2018-01-01", end_date="2024-12-31", observance=H.nearest_workday, days_of_week=(0, 1, 2, 3, 4))
    out.append(("custom_bounds", 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [holiday_with_days_of_week(holiday_with_end(holiday_with_start(holiday_with_observance(holiday_rule("Custom", 7, 4), "nearest_workday"), %d), %d), [0, 1, 2, 3, 4])]), tt_ts("2015-01-01T00:00:00Z"), tt_ts("2030-12-31T00:00:00Z"))) == %s' % (days(pd.Timestamp("2018-01-01")), days(pd.Timestamp("2024-12-31")), lit([us(t) for t in r.dates("2015-01-01", "2030-12-31")]))))
    r = H.Holiday("Once", year=2024, month=2, day=29)
    out.append(("once", 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [holiday_once("Once", 2024, 2, 29)]), tt_ts("2015-01-01T00:00:00Z"), tt_ts("2030-12-31T00:00:00Z"))) == %s' % lit([us(t) for t in r.dates("2015-01-01", "2030-12-31")])))
    r = H.Holiday("Ex", month=12, day=25, exclude_dates=pd.DatetimeIndex(["2022-12-25"]))
    out.append(("excluded", 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [holiday_with_excluded(holiday_rule("Ex", 12, 25), [%d])]), tt_ts("2020-01-01T00:00:00Z"), tt_ts("2025-12-31T00:00:00Z"))) == %s' % (days(pd.Timestamp("2022-12-25")), lit([us(t) for t in r.dates("2020-01-01", "2025-12-31")]))))
    r = H.Holiday("Offs", month=11, day=1, offset=[pd.DateOffset(weekday=TH(4)), pd.DateOffset(days=1)])
    out.append(("offset_list", 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [holiday_with_days(holiday_with_weekday(holiday_rule("Offs", 11, 1), 3, 4), 1)]), tt_ts("2015-01-01T00:00:00Z"), tt_ts("2030-12-31T00:00:00Z"))) == %s' % lit([us(t) for t in r.dates("2015-01-01", "2030-12-31")])))
    # duplicate dates collapse; calendars merge ordered
    merged = H.AbstractHolidayCalendar(rules=[H.USMartinLutherKingJr, H.Holiday("Same", month=1, day=1, offset=pd.DateOffset(weekday=MO(3)))]).holidays("2020-01-01", "2022-12-31")
    out.append(("duplicates_kept", 'tt_epoch_us_ok(calendar_holidays(holiday_calendar("c", [holiday_us_martin_luther_king(), holiday_with_weekday(holiday_rule("Same", 1, 1), 0, 3)]), tt_ts("2020-01-01T00:00:00Z"), tt_ts("2022-12-31T00:00:00Z"))) == %s' % lit([us(t) for t in merged])))
    # business-day helpers over the calendar
    exp = pd.bdate_range("2024-11-20", "2025-01-10", freq="C", holidays=cal.holidays("2024-01-01", "2025-12-31"))
    out.append(("custom_business_offset", 'tt_epoch_us(bdate_range_over(calendar_us_federal(), "2024-11-20T00:00:00Z", "2025-01-10T00:00:00Z")) == %s' % lit([us(t) for t in exp])))
    out.append(("bad_observance", 'tt_code_of_days(holiday_with_observance(holiday_rule("x", 1, 1), "nope")) == "E_FRAME_VALUE"'))
    return out
