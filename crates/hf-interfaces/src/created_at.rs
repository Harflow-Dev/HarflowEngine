//! Epoch-millisecond projection from HarflowMCP backends/normalize.py.
use hf_domain::timestamp::civil_from_days;
use serde_json::Value;

/// `Ok(None)`: no usable timestamp. `Err`: a date past year 9999, where Python raises and the entry is omitted.
pub(crate) fn iso_from_epoch_ms(value: &Value) -> Result<Option<String>, ()> {
    let Some(number) = value.as_number() else {
        return Ok(None);
    };
    let seconds = number.as_f64().ok_or(())? / 1000.0;
    if !seconds.is_finite() || seconds < 0.0 {
        return Ok(None);
    }
    if seconds >= 253_402_300_800.0 {
        return Err(());
    }

    let mut whole = seconds.trunc() as i64;
    let mut micros = (seconds.fract() * 1_000_000.0).round_ties_even() as u32;
    if micros == 1_000_000 {
        whole += 1;
        micros = 0;
    }
    let (year, month, day) = civil_from_days(whole / 86400);
    if year > 9999 {
        return Err(());
    }
    let hour = whole / 3600 % 24;
    let minute = whole / 60 % 60;
    let second = whole % 60;
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    };
    Ok(Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}+00:00"
    )))
}
