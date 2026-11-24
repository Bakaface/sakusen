---
paths:
  - "crates/**"
---

# Time

## Crate

- Use jiff as the only time crate, and only for zone lookup and civil ↔ instant conversion.
- Read zones from the system database, as jiff's default features do: zones from `TZDIR`, then `/usr/share/zoneinfo`; the local zone from `TZ` or `/etc/localtime`. Never embed tzdata, because it drifts from the system database the user's other tools read.

## Cron

- Accept a five-field cron expression (minute, hour, day of month, month, day of week), a descriptor such as `@daily`, or `@every <duration>`, with an optional `TZ=`/`CRON_TZ=` prefix.
- Evaluate cron in the daemon's local zone unless a zone is named, and store the next fire as UTC. Due checks compare UTC text, so they are DST-safe.
- Compute next fires with the parser's own DST arithmetic. Never let jiff's disambiguation choose a next-fire result.
- Report an unknown zone as `provided bad location <name>: <cause>`, inside `routine "<name>": invalid cadence "<cadence>": <err>`.
- A quota reset reads an optional `(<IANA zone>)`; an unknown zone means no reset.

## Durations and schedules

- Run durations on `tokio::time`, which is monotonic. On macOS `Instant` uses `CLOCK_UPTIME_RAW` and on Linux `CLOCK_MONOTONIC`; both exclude suspended time, so a wake does not time out steps by itself.
- Re-evaluate wall-clock schedules (`not_before`, routines) against `SystemTime` on each scheduler tick. Never convert a wall-clock deadline into one long monotonic sleep, because a monotonic sleep drifts from the wall clock across suspend.

## Step supervision and the sleep guard

- Supervise a step with a mutable deadline checked on each tick, never one fixed `sleep_until`, so the gap rule also applies to a `SIGSTOP` pause.
- Check the step timeout on each 500 ms exit poll.
- Detect a clock jump with both checks: wall time outrunning monotonic time by over 60 s, and one monotonic tick gap over 60 s. Never implement one check alone, because on a platform whose `Instant` counts suspend only the tick gap would fire.
- On a detected clock jump, restart the idle timer and write the log line `detected clock jump of <gap> (sleep?); resetting idle timer`.
- Move the deadline later by any single monotonic tick gap over 60 s.
- Apply the same guard to the tmux idle check.
- Repeat the suspend check for any new target platform: confirm whether its `Instant` excludes suspended time.
