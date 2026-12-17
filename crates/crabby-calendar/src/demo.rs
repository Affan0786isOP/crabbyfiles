//! Clearly-labelled demo data, anchored to a focus date so the
//! month/week/day/agenda views are populated whenever the app (or a
//! screenshot render) is opened without a real calendar loaded.
//! Nothing here pretends to be the user's data: the GUI shows a
//! "Demo data" badge whenever this store is in use.

use crate::datetime::{Date, DateTime, TimeZone, Weekday};
use crate::model::{
    Calendar, CalendarStore, Event, Frequency, RecurrenceRule, Reminder, WeekdayRule,
};

pub const DEMO_BADGE: &str = "Demo data";

fn at(date: Date, h: u32, m: u32) -> DateTime {
    DateTime::at(date, h, m)
}

fn ev(
    id: &str,
    cal: &str,
    title: &str,
    start: DateTime,
    end: DateTime,
    location: &str,
    reminder_minutes: Option<i64>,
) -> Event {
    let mut e = Event::new(id, cal, title, start, end);
    e.location = location.into();
    e.timezone = TimeZone::fixed(-300); // UTC-05:00 fixed, labelled as such
    if let Some(m) = reminder_minutes {
        e.reminders = vec![Reminder::display(m)];
    }
    e
}

/// Demo store centred on `focus` (events spread across its month).
pub fn demo_store(focus: Date) -> CalendarStore {
    let mut store = CalendarStore::new();
    store.add_calendar(Calendar::new("work", "Work", "#2563EB"));
    store.add_calendar(Calendar::new("personal", "Personal", "#F06423"));
    store.add_calendar(Calendar::new("family", "Family", "#0E9594"));
    let mut birthdays = Calendar::new("birthdays", "Birthdays", "#8B5CF6");
    birthdays.default_reminder_minutes = Some(1440);
    store.add_calendar(birthdays);

    let first = focus.first_of_month();
    let monday = focus.start_of_week(Weekday::Mon);
    // Helper: the n-th weekday of the focus month (1-based), falling
    // back to the 1st when it does not exist.
    let nth_weekday = |n: u32, wd: Weekday| -> Date {
        let mut seen = 0;
        let mut d = first;
        loop {
            if d.weekday() == wd {
                seen += 1;
                if seen == n {
                    return d;
                }
            }
            d = d.add_days(1);
            if d.month != focus.month {
                return first;
            }
        }
    };

    // Weekly Mon/Wed/Fri standup for the focus month.
    let standup_start = monday.add_days(-7);
    let mut standup = ev(
        "demo-standup",
        "work",
        "Team standup",
        at(standup_start, 9, 30),
        at(standup_start, 9, 45),
        "Room 4",
        Some(10),
    );
    let mut r = RecurrenceRule::new(Frequency::Weekly);
    r.by_weekday = vec![
        WeekdayRule::every(Weekday::Mon),
        WeekdayRule::every(Weekday::Wed),
        WeekdayRule::every(Weekday::Fri),
    ];
    r.until = Some(at(first.add_months_clamped(1).add_days(-1), 23, 59));
    standup.recurrence = Some(r);
    standup.description = "Daily sync: yesterday, today, blockers.".into();
    standup.organizer = "lead@example.com".into();
    standup.categories = vec!["Work".into(), "Team".into()];
    standup.attendees = vec!["sam@example.com".into(), "lee@example.com".into()];
    // One moved occurrence as a RECURRENCE-ID override, the way
    // Google/Outlook exceptions arrive.
    let override_start = standup_start.add_days(9); // Wednesday next week
    standup.exdates = vec![at(override_start, 9, 30)];
    let mut moved = standup.clone();
    moved.id = "demo-standup-override".into();
    moved.uid = "demo-standup".into();
    moved.recurrence = None;
    moved.exdates.clear();
    moved.recurrence_id = Some(at(override_start, 9, 30));
    moved.recurrence_id_timezone = moved.timezone.clone();
    moved.title = "Team standup (moved)".into();
    moved.start = at(override_start, 11, 0);
    moved.end = at(override_start, 11, 15);
    store.add_event(standup);
    store.add_event(moved);

    // Focus-day events so day/week views and reminders have content.
    let mut design = ev(
        "demo-design-review",
        "work",
        "Design review",
        at(focus, 10, 0),
        at(focus, 11, 0),
        "Studio B",
        Some(15),
    );
    design.description = "Review the new calendar editor and year view.".into();
    design.attendees = vec!["sam@example.com".into()];
    design.categories = vec!["Design".into()];
    design.url = "https://example.com/design-review".into();
    store.add_event(design);
    let mut focus_block = ev(
        "demo-focus",
        "work",
        "Focus block: quarterly report",
        at(focus, 11, 0),
        at(focus, 12, 30),
        "",
        None,
    );
    focus_block.description = "No meetings. Draft the BI summary.".into();
    store.add_event(focus_block);
    store.add_event(ev(
        "demo-lunch",
        "personal",
        "Lunch with Sam",
        at(focus, 12, 30),
        at(focus, 13, 30),
        "Noodle House",
        Some(30),
    ));
    store.add_event(ev(
        "demo-dentist",
        "personal",
        "Dentist",
        at(focus.add_days(2), 8, 0),
        at(focus.add_days(2), 9, 0),
        "Bright Dental",
        Some(60),
    ));
    store.add_event(ev(
        "demo-flight",
        "personal",
        "Flight to Chicago",
        at(focus.add_days(3), 14, 5),
        at(focus.add_days(3), 16, 40),
        "ABE -> ORD",
        Some(180),
    ));

    // Monthly second-Tuesday board meeting (ordinal BYDAY).
    let board_day = nth_weekday(2, Weekday::Tue);
    let mut board = ev(
        "demo-board",
        "work",
        "Board meeting",
        at(board_day, 18, 0),
        at(board_day, 19, 30),
        "Boardroom",
        Some(60),
    );
    let mut r = RecurrenceRule::new(Frequency::Monthly);
    r.by_weekday = vec![WeekdayRule::nth(2, Weekday::Tue)];
    r.count = Some(6);
    board.recurrence = Some(r);
    store.add_event(board);

    // Gym three mornings a week (weekly BYDAY, early).
    let gym_start = monday;
    let mut gym = ev(
        "demo-gym",
        "personal",
        "Gym",
        at(gym_start, 6, 30),
        at(gym_start, 7, 30),
        "Riverside Fitness",
        None,
    );
    let mut r = RecurrenceRule::new(Frequency::Weekly);
    r.by_weekday = vec![
        WeekdayRule::every(Weekday::Mon),
        WeekdayRule::every(Weekday::Wed),
        WeekdayRule::every(Weekday::Fri),
    ];
    r.count = Some(24);
    gym.recurrence = Some(r);
    store.add_event(gym);

    // Family dinner this Saturday, movie night next week.
    let saturday = monday.add_days(5);
    store.add_event(ev(
        "demo-family-dinner",
        "family",
        "Family dinner",
        at(saturday, 18, 30),
        at(saturday, 20, 30),
        "Home",
        Some(60),
    ));
    store.add_event(ev(
        "demo-movie",
        "family",
        "Movie night",
        at(monday.add_days(12), 19, 0),
        at(monday.add_days(12), 21, 30),
        "Home",
        None,
    ));

    // All-day: holiday in the focus month + a yearly birthday.
    let holiday = nth_weekday(4, Weekday::Thu);
    let mut holiday_ev = Event::all_day("demo-holiday", "family", "Company holiday", holiday, 1);
    holiday_ev.reminders = vec![Reminder::display(1440)];
    store.add_event(holiday_ev);

    let birthday = first.add_days(19); // 20th of the month
    let mut bday = Event::all_day("demo-birthday", "birthdays", "Alex's birthday", birthday, 1);
    bday.recurrence = Some(RecurrenceRule::new(Frequency::Yearly));
    bday.reminders = vec![Reminder::display(1440)];
    store.add_event(bday);

    // A multi-day trip later in the month.
    let trip_start = first.add_days(21);
    let mut trip = ev(
        "demo-trip",
        "personal",
        "Trip to the Poconos",
        at(trip_start, 9, 0),
        at(trip_start.add_days(2), 17, 0),
        "Poconos",
        Some(1440),
    );
    trip.description = "Cabin booked. Check in after 3 PM.".into();
    store.add_event(trip);

    // One event early in the month so the grid is not empty up top.
    store.add_event(ev(
        "demo-planning",
        "work",
        "Sprint planning",
        at(nth_weekday(1, Weekday::Mon), 13, 0),
        at(nth_weekday(1, Weekday::Mon), 14, 30),
        "Room 2",
        Some(15),
    ));
    store.add_event(ev(
        "demo-book-club",
        "personal",
        "Book club",
        at(nth_weekday(2, Weekday::Thu), 19, 0),
        at(nth_weekday(2, Weekday::Thu), 20, 30),
        "Library",
        Some(30),
    ));

    store
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{agenda_view, month_view};

    #[test]
    fn demo_store_populates_focus_month() {
        let focus = Date::new(2026, 12, 15).unwrap();
        let store = demo_store(focus);
        assert_eq!(store.calendars.len(), 4);
        let mv = month_view(&store, 2026, 12, Weekday::Mon, focus, focus);
        let total: usize = mv.weeks.iter().flatten().map(|c| c.occurrences.len()).sum();
        assert!(total >= 20, "expected a populated month, got {total}");
        let cell15 = mv.weeks.iter().flatten().find(|c| c.date == focus).unwrap();
        let titles: Vec<&str> = cell15
            .occurrences
            .iter()
            .map(|o| o.title.as_str())
            .collect();
        assert!(titles.contains(&"Design review"), "{titles:?}");
        assert!(titles.contains(&"Lunch with Sam"), "{titles:?}");
        let agenda = agenda_view(&store, focus, 7, focus);
        assert!(!agenda.is_empty());
        // Reminders exist for the focus day.
        let due = store.reminders_between(
            DateTime::midnight(focus),
            DateTime::midnight(focus.add_days(1)),
        );
        assert!(!due.is_empty());
    }
}
