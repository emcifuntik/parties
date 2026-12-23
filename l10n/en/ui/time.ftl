### Times, days and durations.

# The time of day.
# $hour (String) - two digits, from "00" to "23"
# $minute (String) - two digits
time-clock = { $hour }:{ $minute }

# The rule above the messages of a day.
day-today = Today

day-yesterday = Yesterday

# A day. Short: it stands in columns and in sentences.
# $day (Number) - from 1 to 31
# $month (Number) - from 1, January, to 12, December
# $year (Number) - 2026
date = { $day } { $month ->
    [1] Jan
    [2] Feb
    [3] Mar
    [4] Apr
    [5] May
    [6] Jun
    [7] Jul
    [8] Aug
    [9] Sep
    [10] Oct
    [11] Nov
   *[12] Dec
} { $year }

# $date (String) - a day: "14 Mar 2026"
# $time (String) - a time of day: "18:41"
date-time = { $date } { $time }

# How long ago something was. It stands alone, or ends a line: "Last seen
# 5 min ago".
ago-now = just now

# $count (Number) - minutes
ago-minutes = { $count } min ago

# $count (Number) - hours
ago-hours = { $count ->
    [one] 1 hour ago
   *[other] { $count } hours ago
}

ago-yesterday = yesterday

# $count (Number) - days, from two to a month
ago-days = { $count } days ago

# How long something is.
# $count (Number) - days, at least two
span-days = { $count } days

# $count (Number) - hours
span-hours = { $count ->
    [one] 1 hour
   *[other] { $count } hours
}

# $count (Number) - minutes
span-minutes = { $count } min

# $count (Number) - seconds
span-seconds = { $count } s

# When something comes. It stands alone, or ends a sentence: "Try again in
# 4 s."
in-no-time = now

# $count (Number) - days, at least two
in-days = in { $count } days

# $count (Number) - hours
in-hours = in { $count ->
    [one] 1 hour
   *[other] { $count } hours
}

# $count (Number) - minutes
in-minutes = in { $count } min

# $count (Number) - seconds
in-seconds = in { $count } s
