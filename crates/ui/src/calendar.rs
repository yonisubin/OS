//! Calendar arithmetic for clocks and calendars (proleptic Gregorian).

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Monday first.
pub const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

pub fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Day of the week, 0 = Monday.
pub fn weekday(y: i32, m: u32, d: u32) -> u32 {
    // Sakamoto's method (0 = Sunday), shifted to Monday first.
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let s = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7);
    ((s + 6) % 7) as u32
}

/// The month as six weeks of seven days (Monday first); 0 = not in the month.
pub fn month_grid(y: i32, m: u32) -> [[u32; 7]; 6] {
    let mut g = [[0; 7]; 6];
    let first = weekday(y, m, 1) as usize;
    for d in 1..=days_in_month(y, m) {
        let i = first + d as usize - 1;
        g[i / 7][i % 7] = d;
    }
    g
}

/// The month before or after (`delta` = -1 or 1, or more).
pub fn add_months(y: i32, m: u32, delta: i32) -> (i32, u32) {
    let n = y * 12 + m as i32 - 1 + delta;
    (n.div_euclid(12), (n.rem_euclid(12) + 1) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar() {
        assert!(is_leap(2024) && !is_leap(2100) && is_leap(2000));
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2028, 2), 29);
        // 6 December 2026 is a Sunday; 1 January 2026 a Thursday.
        assert_eq!(weekday(2026, 12, 6), 6);
        assert_eq!(weekday(2026, 1, 1), 3);
        assert_eq!(weekday(2000, 3, 1), 2);
        let g = month_grid(2026, 12);
        // December 2026 starts on a Tuesday.
        assert_eq!(g[0], [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(g[4][3], 31);
        assert_eq!(add_months(2026, 12, 1), (2027, 1));
        assert_eq!(add_months(2026, 1, -1), (2025, 12));
        assert_eq!(add_months(2026, 6, -18), (2024, 12));
    }
}
