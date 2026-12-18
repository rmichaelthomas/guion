"""Cross-checks day_name/month_name by locale against pandas 3.1.1."""
import pandas as pd

LOCALES = ["fr_FR.UTF-8", "de_DE.UTF-8", "es_ES.UTF-8", "it_IT.UTF-8", "pt_PT.UTF-8", "pt_BR.UTF-8", "nl_NL.UTF-8", "ja_JP.UTF-8", "zh_CN.UTF-8", "zh_TW.UTF-8", "ko_KR.UTF-8", "sv_SE.UTF-8", "da_DK.UTF-8", "ru_RU.UTF-8", "pl_PL.UTF-8", "tr_TR.UTF-8"]


def lit(values):
    return "[" + ", ".join('"%s"' % v for v in values) + "]"


def cases():
    out = []
    days = pd.Series(pd.date_range("2024-01-01", periods=7))
    months = pd.Series(pd.date_range("2024-01-01", periods=12, freq="MS"))
    for loc in LOCALES:
        short = loc.split("_")[0] + ("_" + loc.split("_")[1].split(".")[0].lower() if loc.startswith(("pt_", "zh_")) else "")
        dcol = 'column_timestamp("t", [%s])' % ", ".join('tt_ts("%sT00:00:00Z")' % d.date() for d in days)
        mcol = 'column_timestamp("t", [%s])' % ", ".join('tt_ts("%sT00:00:00Z")' % d.date() for d in months)
        out.append(("day_" + short, 'tt_is(unwrap(column_day_name_in(%s, "%s")), %s)' % (dcol, loc, lit(list(days.dt.day_name(locale=loc))))))
        out.append(("month_" + short, 'tt_is(unwrap(column_month_name_in(%s, "%s")), %s)' % (mcol, loc, lit(list(months.dt.month_name(locale=loc))))))
    out.append(("english", 'tt_is(unwrap(column_day_name_in(column_timestamp("t", [tt_ts("2024-01-01T00:00:00Z")]), "en_US.UTF-8")), ["Monday"])'))
    out.append(("short_code", 'tt_is(unwrap(column_month_name_in(column_timestamp("t", [tt_ts("2024-03-01T00:00:00Z")]), "fr")), ["Mars"])'))
    out.append(("unknown", 'tt_code(column_day_name_in(column_timestamp("t", [tt_ts("2024-01-01T00:00:00Z")]), "xx_XX")) == "E_FRAME_VALUE"'))
    return out
