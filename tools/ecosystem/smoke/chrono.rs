use chrono::{Datelike, Duration, NaiveDate, TimeZone, Utc};

fn main() {
    let d = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    println!("{} {} {}", d + Duration::days(60), d.ordinal(), d.weekday());
    let t = Utc.timestamp_opt(1_700_000_000, 123_000_000).unwrap();
    println!("{} | {}", t.to_rfc3339(), t.format("%A %e %B %Y %H:%M:%S%.3f"));
    println!("{:?}", "2027-01-02T03:04:05+02:00".parse::<chrono::DateTime<Utc>>());
}
