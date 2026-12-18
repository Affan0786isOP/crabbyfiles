# Crabby Calendar

Month/week/day/agenda/year views, recurrence with exceptions,
reminders, ICS import/export (events, tasks, journal,
free/busy), CalDAV protocol and sync planning, scheduling
assistant, availability and conflict planning, sharing/RSVP,
and a semantic agent facade. Pure Rust; the binary renders
with the Crabby UI engine.

## Presence (`src/presence.rs`)

- **Working location**: weekly pattern (home/office/custom/off)
  with per-date overrides, plan windows, and hybrid counts.
- **Out of office**: blocks with decline-new / decline-all /
  notify-only policy, invitation planning, existing-meeting
  conflict listing, and an auto-reply draft. Nothing declines
  an invitation or sends a reply automatically; the user
  confirms.
- **Focus time**: weekly focus windows expanded to concrete
  blocks and audited against real occurrences (planned vs
  intruded minutes, merged overlaps, protected percent, next
  focus block). All-day and cancelled events never intrude.
- **Day brief / next up**: location, away state, merged busy
  minutes, longest gap, planned focus, and a human countdown
  to the next occurrence.
- Profile serialization is a versioned, bounded, strict local
  text format (`crabby-presence 1`); unknown lines are an
  error, never silently dropped.
- Agent facade: `presence_day_brief`, `presence_focus_audit`,
  `presence_ooo_conflicts`, `presence_next_up` (read-only,
  audited). GUI surfaces for presence settings and the day
  brief, plus store persistence of the profile, are owed.
