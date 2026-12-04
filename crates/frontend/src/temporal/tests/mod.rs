use sqlws_ir::{Date, Timestamp};

use super::{
    DateOrder, SessionSettings, SessionTimeZone, TemporalError, UtcOffset, parse_date,
    parse_timestamp, parse_timestamptz,
};

fn named_session() -> SessionSettings {
    SessionSettings {
        time_zone: SessionTimeZone::Named("America/Sao_Paulo".to_owned()),
        date_order: DateOrder::Mdy,
    }
}

#[test]
fn named_session_zone_is_needed_only_for_zoneless_timestamptz() {
    let session = named_session();
    assert_eq!(
        parse_timestamptz("2026-11-01 10:00", &session),
        Err(TemporalError::NamedTimeZone { zone: "America/Sao_Paulo".to_owned() })
    );
    assert_eq!(
        parse_timestamptz("2026-11-01 10:00-03", &session).map(Timestamp::micros),
        Ok(846_853_200_000_000)
    );
    assert_eq!(
        parse_timestamp("2026-11-01 10:00", &session).map(Timestamp::micros),
        Ok(846_842_400_000_000)
    );
    assert_eq!(parse_date("2026-11-01", &session).map(Date::days), Ok(9_801));
    assert_eq!(parse_timestamptz("infinity", &session), Ok(Timestamp::INFINITY));
}

#[test]
fn zone_errors_name_the_zone() {
    let session = SessionSettings::default();
    assert_eq!(
        parse_timestamptz("2026-11-01 10:00 MSK", &session),
        Err(TemporalError::NamedTimeZone { zone: "Europe/Moscow".to_owned() })
    );
    assert_eq!(
        parse_timestamp("2026-11-01 10:00 America/New_York", &session),
        Err(TemporalError::NamedTimeZone { zone: "america/new_york".to_owned() })
    );
    assert_eq!(
        parse_timestamptz("now", &session).map_err(|error| error.to_string()),
        Err("timestamp with time zone input \"now\" depends on the current time, which sqlws \
             does not model"
            .to_owned())
    );
}

#[test]
fn session_time_zone_settings() {
    let fixed = |seconds_east| SessionTimeZone::Fixed(UtcOffset::from_seconds_east(seconds_east));
    for utc in
        ["UTC", "utc", " GMT ", "Z", "Zulu", "Etc/UTC", "Etc/GMT", "Universal", "UCT", "Greenwich"]
    {
        assert_eq!(SessionTimeZone::from_setting(utc), fixed(0), "{utc}");
    }
    assert_eq!(SessionTimeZone::from_setting("+05:30"), fixed(19_800));
    assert_eq!(SessionTimeZone::from_setting("-08:00"), fixed(-28_800));
    assert_eq!(SessionTimeZone::from_setting("-0330"), fixed(-12_600));
    assert_eq!(SessionTimeZone::from_setting("+05:30:15"), fixed(19_815));
    assert_eq!(
        SessionTimeZone::from_setting("America/Sao_Paulo"),
        SessionTimeZone::Named("America/Sao_Paulo".to_owned())
    );
    assert_eq!(
        SessionTimeZone::from_setting("+25:00"),
        SessionTimeZone::Named("+25:00".to_owned())
    );
}

#[test]
fn date_order_settings() {
    assert_eq!(DateOrder::from_setting(" dmy "), Some(DateOrder::Dmy));
    assert_eq!(DateOrder::from_setting("YMD"), Some(DateOrder::Ymd));
    assert_eq!(DateOrder::from_setting("MDY"), Some(DateOrder::Mdy));
    assert_eq!(DateOrder::from_setting("ISO"), None);
}
