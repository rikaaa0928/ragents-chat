use super::*;

#[test]
fn test_daily_and_cron_schedule_next_run() {
    // 2026-11-10 08:30:00 UTC -> 16:30:00 UTC+8 (Tuesday, weekday=2)
    let base_utc = DateTime::parse_from_rfc3339("2026-11-10T08:30:00Z")
        .unwrap()
        .timestamp_millis();

    // 1. Daily at 17:00 UTC+8 should trigger same day at 09:00:00Z
    let spec_same_day = AgentScheduleSpec::Daily {
        daily_time: "17:00".to_string(),
        weekdays: vec![],
        timezone_offset_minutes: 480,
    };
    let next_ms = compute_next_run_at_ms(&spec_same_day, base_utc, 0, None)
        .unwrap()
        .unwrap();
    let next_dt = DateTime::from_timestamp_millis(next_ms).unwrap();
    assert_eq!(next_dt.to_rfc3339(), "2026-11-10T09:00:00+00:00");

    // 2. Daily at 09:00 UTC+8 (already passed today at 16:30 UTC+8) should trigger tomorrow at 01:00:00Z
    let spec_tomorrow = AgentScheduleSpec::Daily {
        daily_time: "09:00".to_string(),
        weekdays: vec![],
        timezone_offset_minutes: 480,
    };
    let next_ms2 = compute_next_run_at_ms(&spec_tomorrow, base_utc, 0, None)
        .unwrap()
        .unwrap();
    let next_dt2 = DateTime::from_timestamp_millis(next_ms2).unwrap();
    assert_eq!(next_dt2.to_rfc3339(), "2026-11-11T01:00:00+00:00");

    // 3. Cron "0 9 * * 1-5" at UTC+8 should also match 2026-11-11T01:00:00Z
    let spec_cron = AgentScheduleSpec::Cron {
        cron_expr: "0 9 * * 1-5".to_string(),
        timezone_offset_minutes: 480,
    };
    let next_ms3 = compute_next_run_at_ms(&spec_cron, base_utc, 0, None)
        .unwrap()
        .unwrap();
    assert_eq!(next_ms3, next_ms2);
}
