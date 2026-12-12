/*
 * Read-only views of libical's built-in zone tables, used only by `cargo xtask libical-golden`
 * to record what libical answers before Guion's own time-zone engine replaces it.
 */
#include <ical.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct {
    int utc_offset;
    int prev_utc_offset;
    int year;
    int month;
    int day;
    int hour;
    int minute;
    int second;
    int is_daylight;
} GuionGoldenChange;

static int64_t golden_days_from_civil(int64_t y, int64_t m, int64_t d) {
    y -= m <= 2;
    const int64_t era = (y >= 0 ? y : y - 399) / 400;
    const int64_t yoe = y - era * 400;
    const int64_t doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    const int64_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

size_t guion_golden_zone_count(void) {
    icalarray *zones = icaltimezone_get_builtin_timezones();
    return zones == NULL ? 0 : zones->num_elements;
}

const char *guion_golden_zone_location(size_t index) {
    icalarray *zones = icaltimezone_get_builtin_timezones();
    if (zones == NULL || index >= zones->num_elements) return NULL;
    return icaltimezone_get_location((icaltimezone *)icalarray_element_at(zones, index));
}

const char *guion_golden_zone_tzid(const char *location) {
    icaltimezone *zone = icaltimezone_get_builtin_timezone(location);
    return zone == NULL ? NULL : icaltimezone_get_tzid(zone);
}

static int compare_changes(const void *left, const void *right) {
    const int64_t a = *(const int64_t *)left;
    const int64_t b = *(const int64_t *)right;
    return a < b ? -1 : (a > b ? 1 : 0);
}

/*
 * Every offset change libical's expansion of the zone's VTIMEZONE reports through `end_year`, as
 * (UTC seconds, previous offset, new offset) triples, ascending by instant. Returns the count, or
 * -1 when the zone is unknown or `capacity` is too small.
 */
long guion_golden_zone_changes(const char *location, int end_year, int64_t *out, long capacity) {
    icaltimezone *zone = icaltimezone_get_builtin_timezone(location);
    if (zone == NULL) zone = icaltimezone_get_builtin_timezone_from_tzid(location);
    if (zone == NULL) return -1;
    if (zone == icaltimezone_get_utc_timezone()) return 0;
    icalcomponent *vtimezone = icaltimezone_get_component(zone);
    if (vtimezone == NULL) return -1;
    icalarray *changes = icalarray_new(sizeof(GuionGoldenChange), 64);
    if (changes == NULL) return -1;
    for (icalcomponent *component = icalcomponent_get_first_component(vtimezone, ICAL_ANY_COMPONENT);
         component != NULL;
         component = icalcomponent_get_next_component(vtimezone, ICAL_ANY_COMPONENT)) {
        icaltimezone_expand_vtimezone(component, end_year, changes);
    }
    long count = (long)changes->num_elements;
    if (count > capacity) {
        icalarray_free(changes);
        return -1;
    }
    for (long index = 0; index < count; index++) {
        const GuionGoldenChange *change =
            (const GuionGoldenChange *)icalarray_element_at(changes, (size_t)index);
        const int64_t days = golden_days_from_civil(change->year, change->month, change->day);
        out[index * 3] = days * 86400 + change->hour * 3600 + change->minute * 60 + change->second;
        out[index * 3 + 1] = change->prev_utc_offset;
        out[index * 3 + 2] = change->utc_offset;
    }
    icalarray_free(changes);
    qsort(out, (size_t)count, sizeof(int64_t) * 3, compare_changes);
    return count;
}
