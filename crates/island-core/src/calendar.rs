//! Month arithmetic for the calendar drop-down (Gregorian, no clocks).

pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in `month` (1..=12).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 31,
    }
}

/// Day of the week, 0 = Monday .. 6 = Sunday.
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    // Sakamoto's method (which counts from Sunday).
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let sunday_based = (y + y.div_euclid(4) - y.div_euclid(100)
        + y.div_euclid(400)
        + T[(month as usize - 1) % 12]
        + day as i32)
        .rem_euclid(7);
    ((sunday_based + 6) % 7) as u32
}

/// The month `delta` months away.
pub fn shift(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let index = year * 12 + month as i32 - 1 + delta;
    (index.div_euclid(12), index.rem_euclid(12) as u32 + 1)
}

/// The 42 days of a six-week month view, as (year, month, day), for weeks
/// that start on `first_day` (0 = Monday .. 6 = Sunday).
pub fn grid(year: i32, month: u32, first_day: u32) -> [(i32, u32, u32); 42] {
    let lead = (weekday(year, month, 1) + 7 - first_day % 7) % 7;
    let (py, pm) = shift(year, month, -1);
    let (ny, nm) = shift(year, month, 1);
    let (before, here) = (days_in_month(py, pm), days_in_month(year, month));
    std::array::from_fn(|i| {
        let i = i as u32;
        if i < lead {
            (py, pm, before - lead + 1 + i)
        } else if i < lead + here {
            (year, month, i - lead + 1)
        } else {
            (ny, nm, i - lead - here + 1)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_weekdays() {
        assert_eq!(weekday(2026, 12, 24), 3, "a Thursday");
        assert_eq!(weekday(2024, 1, 1), 0, "a Monday");
        assert_eq!(weekday(2000, 2, 29), 1, "a Tuesday");
        assert_eq!(weekday(2023, 1, 1), 6, "a Sunday");
    }

    #[test]
    fn month_lengths_and_shifts() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(shift(2026, 12, 1), (2027, 1));
        assert_eq!(shift(2026, 1, -1), (2025, 12));
        assert_eq!(shift(2026, 6, -18), (2024, 12));
    }

    #[test]
    fn december_2026_grid() {
        // 1 December 2026 is a Tuesday.
        let monday = grid(2026, 12, 0);
        assert_eq!(monday[0], (2026, 11, 30));
        assert_eq!(monday[1], (2026, 12, 1));
        assert_eq!(monday[31], (2026, 12, 31));
        assert_eq!(monday[32], (2027, 1, 1));
        let sunday = grid(2026, 12, 6);
        assert_eq!(sunday[0], (2026, 11, 29));
        assert_eq!(sunday[2], (2026, 12, 1));
        // Every view holds the whole month, in order.
        for first in 0..7 {
            let g = grid(2024, 2, first);
            let days: Vec<u32> = g.iter().filter(|d| d.1 == 2).map(|d| d.2).collect();
            assert_eq!(days, (1..=29).collect::<Vec<_>>());
        }
    }
}
