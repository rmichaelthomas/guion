# plots

Charts as SVG for Guion (version 0.1.1): line, scatter, bar, histogram and box charts, written entirely in Guion. A chart is built with ordinary function calls and `chart_svg` returns the SVG as text, so the same code runs in the command line, in a `web` response and in the browser VM. The package writes no files and declares no capabilities, so installing it needs no `--approve-capabilities`.

Use it from a project with `guion add plots --path PATH/TO/plots` (or `guion add plots` from the registry) and `import "pkg:plots/src/lib.gu"`. Check the library with `guion check tests.gu` and test it with `guion test tests.gu`.

```
import "pkg:frames/src/lib.gu"
import "pkg:plots/src/lib.gu"

fn draw() -> Result[Text, StdError]:
    let sales = frame_read_csv("sales.csv")?
    let totals = frame_group(sales, ["region"], ["amount:sum"])?
    let regions = frame_column(totals, "region")?
    let amounts = frame_column(totals, "amount_sum")?
    var c = chart_default()?
    set c = chart_title(c, "Sales by region")?
    set c = chart_y_label(c, "amount")?
    set c = chart_bars(c, column_dictionary(regions), column_floats(amounts))?
    return chart_svg(c)

fn main() -> Unit:
    match draw():
        Ok(svg):
            write_text("sales.svg", svg)
        Err(problem):
            print(problem.code + " " + problem.message)
```

`plots` does not depend on `frames`. It takes the arrays and lists `frames` returns: `Array[f64]` (`column_floats`), `Array[bool]` masks of present values (`column_valid`), `List[Text]` (`column_dictionary`) and `Array[i64]` timestamps in microseconds (`column_ints` of a `timestamp` column).

## Building a chart

Every builder takes a `Chart` and returns `Result[Chart, StdError]`, so they chain with `?`. Nothing is drawn until `chart_svg`.

- `chart(width, height)` is an empty chart, each side 120 to 4000 pixels (`E_PLOT_VALUE` otherwise); `chart_default()` is 640 by 400.
- `chart_title(chart, text)`, `chart_x_label(chart, text)` and `chart_y_label(chart, text)`.
- `chart_x_log(chart)` and `chart_y_log(chart)` give a log axis: every value must be above zero when drawn (`E_PLOT_VALUE` from `chart_svg` otherwise). `chart_x_time(chart)` gives a time x axis: x values are microseconds since 1970-01-01 UTC. A categorical x axis (bars or boxes) cannot be log or time (`E_PLOT_KIND`).
- `chart_palette(chart, colors)` sets the colors layers take in turn, each `#rgb` or `#rrggbb` (`E_PLOT_VALUE` otherwise). The default is Okabe-Ito, which people with the common kinds of color blindness can tell apart: `#0072B2`, `#E69F00`, `#009E73`, `#D55E00`, `#CC79A7`, `#56B4E9`, `#F0E442`, `#000000` (`default_palette()`).
- `chart_legend(chart, shown)` turns the legend on or off. Without it the legend shows when two or more layers have a name.

### Series

- `series(name, xs, ys)` and `series_valid(name, xs, ys, valid)` make a `Series`. The arrays must be the same length (`E_PLOT_SHAPE`) and every present value finite (`E_PLOT_VALUE`, naming the series and the index). `valid[i]` false leaves point `i` out; an empty mask means every point is present.
- `series_micros(name, xs, ys, valid)` takes `Array[i64]` timestamps for x; use it with `chart_x_time`.
- `series_color(series, color)` draws the series in a color of its own instead of the palette's (`E_PLOT_VALUE` for a bad color).

### Layers

- `chart_line(chart, series)` draws the points in the order given (no sorting), 1.5 px wide. A missing point breaks the line into separate paths; a run of one point is drawn as a small dot.
- `chart_scatter(chart, series)` draws a filled circle of radius 3 at each present point.
- `chart_bars(chart, labels, values)` draws one bar per label on a categorical x axis. Bars start at 0 (at the bottom edge of a log axis); negative values hang below. `chart_bars_named(chart, name, labels, values)` also names the layer for the legend. Calling either again with the same labels draws the bars side by side. A different number of labels and values is `E_PLOT_SHAPE`, and so are different labels from an earlier layer; a numeric-x layer already on the chart is `E_PLOT_KIND`.
- `chart_histogram(chart, name, values, valid, bins)` draws `bins` equal-width bins over the present values, side by side with no gap. `bins` below 1 or no present value is `E_PLOT_VALUE`. `histogram_counts(values, valid, bins)` returns the `Histogram` (`edges` and `counts`) alone: edges run from the smallest to the largest value, a value on an inner edge belongs to the bin on its right, and the largest value belongs to the last bin. When every value is equal there is one bin of width 1 centred on the value.
- `chart_box(chart, labels, groups)` draws one box per label from the matching `Array[f64]` in `groups`: the box runs from the first to the third quartile (linear interpolation, as `column_quantile` in `frames`) with the median marked, whiskers reach the furthest value within 1.5 times the interquartile range, and values beyond are circles. Counts that differ are `E_PLOT_SHAPE`; an empty group is `E_PLOT_VALUE`; a numeric-x layer already on the chart is `E_PLOT_KIND`. `box_stat(values)` returns the `BoxStat` (`whisker_low`, `q1`, `median`, `q3`, `whisker_high`, `outliers`) for one group.

### Drawing

`chart_svg(chart) -> Result[Text, StdError]` returns the SVG. A chart with no layer, no present value, a log axis with a value at or below zero, or too small to leave room for the plot after its labels and legend is `E_PLOT_VALUE`.

## Output

The same chart gives the same bytes on every platform, in the browser VM too. Coordinates are written to at most 2 decimals, with no trailing zeros and no `-0`; no timestamp, random identifier or locale reaches the text. The golden files in `fixtures/` are the output of `golden.gu`, one per kind of chart and several edge cases.

```
<svg xmlns="http://www.w3.org/2000/svg" width="640" height="400" viewBox="0 0 640 400" role="img" aria-labelledby="plot-title plot-desc" font-family="system-ui, sans-serif">
<title id="plot-title">...</title>
<desc id="plot-desc">Line chart of 2 series; x from 0 to 5, y from -1 to 7.5</desc>
<defs>...</defs>
<rect width="100%" height="100%" fill="#ffffff"/>
gridlines, axes, ticks, tick labels, axis labels, title
<g clip-path="url(#plot-area)"> the layers, in the order added </g>
legend
</svg>
```

- The chart has a white background, `#e5e5e5` gridlines, `#333333` axes and text, and the font family `system-ui, sans-serif`. The title is the chart title, or `Chart`; the description is generated from the layers and the data's own range on each axis (the smallest and largest value drawn, not the padded domain; histogram counts from 0; time axes as the first and last instants in the tick label format; categorical axes by their count; an axis whose values are all equal reads `x at 5`). Every piece of text is XML-escaped (control characters other than tab and newline are dropped), and the SVG holds no script.
- Margins: left 56 (more when y tick labels are long, at 7 px a character, and 18 more with a y label), bottom 44 (18 more with an x label), top 16 (24 more with a title), right 16 (the legend's width more when the legend shows; it sits to the right of the plot, outside the data). Tick labels are 12 px, axis labels 13 px, the title 15 px bold.
- The y domain is the union over all layers (bars and histograms include 0); the x domain likewise except on a categorical axis. Each numeric axis gets a margin of 5 percent of its span on each side (matplotlib's default), so no line vertex, scatter point, box whisker end or outlier sits on the plot frame. The domain is exactly the data plus that margin: it is not widened to the first and last tick, and only the ticks inside it are drawn, so the data fills about 91 percent of the plot. On an axis drawn from zero (bars, histogram counts) the side pinned at 0 gets no margin, so bars rise from the frame's zero line, and the far side does. A log axis takes the margin as 5 percent of its span in log10 space; with fewer than 2 powers of ten inside the domain it grows outward to the enclosing powers of ten, and equal ends widen by a decade each side. Categorical and box-plot category axes have no margin. Linear ticks are steps of 1, 2, 2.5 or 5 times a power of ten, the step giving a tick count closest to 5, computed as a whole number of steps so no float drift shows. Equal ends are widened (by 1 each way from 0, otherwise by a tenth of the value) before the margin rule applies; the step is chosen among those that leave at least 2 ticks inside the domain. Tick labels print as many decimals as the step needs, and use exponent form from 1e6 and below 1e-4 (`1e+06`, `2.5e-05`).
- A log axis has ticks at the powers of ten inside its domain (labels `1`, `10`, `100`, `1000`, then `1e+04`).
- A time axis has ticks on UTC calendar boundaries, about 5, from 1, 5, 15 and 30 seconds; 1, 5, 15 and 30 minutes; 1, 3, 6 and 12 hours; 1 and 7 days (Mondays); 1 and 3 months; 1, 5 and 10 years. Labels are `2024`, `2024-03`, `03-01`, `03-01 10:00` or `10:20:30` by unit. The domain is the data's range plus 5 percent each side, not widened to the ticks.
- Bars and histogram rectangles are filled with the palette color and have no stroke. A box has a light fill (25 percent), a stroke in the palette color and a darker median line.

The tick and scale functions are public for charts built outside `chart_svg`: `nice_ticks(low, high, target)`, `linear_axis`, `log_axis` (these two widen to the ticks), `domain_axis(low, high, target)` and `log_domain_axis(low, high)` (the domain is exactly the arguments, with the ticks inside it, which `chart_svg` uses), `time_axis` (each returns an `Axis` of `ticks`, `labels`, `low` and `high`), `scale_new(kind, domain_low, domain_high, range_low, range_high)` with `scale_map(scale, value)`, and `svg_number`, `tick_label(value, step)` and `xml_escape` for the text.

## Error codes

All three are `StdError` codes from `plot_error(code, message)`:

- `E_PLOT_SHAPE`: arrays, masks, labels or groups whose lengths do not agree, or bars and boxes whose labels differ from an earlier layer's.
- `E_PLOT_VALUE`: a value that is not finite, a bad color, a bad size, an empty group, no present value, fewer than 1 bin, a log axis with a value at or below zero, or an empty chart.
- `E_PLOT_KIND`: a numeric-x layer on a categorical axis (or the reverse), or a log or time x axis on a categorical one.

`plots_version()` returns the package version (`0.1.1`).

## Not provided

- Raster output (PNG).
- Interactivity: the SVG has no script, no tooltips and no hover.
- Pie charts, 3-D charts and maps.
- Several axes on one chart, and secondary y axes.
- Text measurement: label widths are estimated at 7 px a character, so very long labels can overlap.
