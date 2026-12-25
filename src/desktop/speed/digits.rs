//! Liquid Crystal uses decimal magnitudes, with a blank glyph for bytes
//! and a blank field for zero (flags=b). The font has no B or /s glyph.
use std::fmt::{self, Write};

const UNITS: [char; 5] = [' ', 'K', 'M', 'G', 'T'];

// disp8/9: style=d, digits=5, decimals=1. Drop the fractional part when
// the integer portion needs three digits. Carry rounding across units.
pub(super) fn write_rate(bytes: u64, out: &mut String) -> fmt::Result {
    if bytes == 0 {
        return Ok(());
    }
    if bytes < 1000 {
        return write!(out, "{bytes} ");
    }
    let mut base = 1000_u64;
    for unit in &UNITS[1..] {
        let tenths = bytes.saturating_add(base / 20) / (base / 10);
        if tenths < 1000 {
            return write!(out, "{}.{}{unit}", tenths / 10, tenths % 10);
        }
        let whole = bytes.saturating_add(base / 2) / base;
        if whole < 1000 || *unit == 'T' {
            return write!(out, "{}{unit}", whole.min(9999));
        }
        base *= 1000;
    }
    unreachable!()
}

// A successful sub-millisecond echo can round down to zero. Only a
// missing reply should turn off the latency indicator.
pub(super) fn write_latency(ms: u64, out: &mut String) -> fmt::Result {
    if ms == 0 {
        out.push('0');
        Ok(())
    } else {
        write_compact(ms, out)
    }
}

// disp17/34: three glyphs in electronic notation. The unit replaces the
// decimal point, e.g. 4K7. A four-digit count must not stick at 999.
pub(super) fn write_compact(value: u64, out: &mut String) -> fmt::Result {
    match value {
        0 => return Ok(()),
        1..=999 => return write!(out, "{value}"),
        _ => {}
    }
    let mut base = 1000_u64;
    for unit in &UNITS[1..] {
        let tenths = value.saturating_add(base / 20) / (base / 10);
        if tenths < 100 {
            return write!(out, "{}{unit}{}", tenths / 10, tenths % 10);
        }
        let whole = value.saturating_add(base / 2) / base;
        if whole < 100 || *unit == 'T' {
            return write!(out, "{}{unit}", whole.min(99));
        }
        base *= 1000;
    }
    unreachable!()
}

#[cfg(test)]
pub(super) fn rate(bytes: u64) -> String {
    let mut out = String::new();
    write_rate(bytes, &mut out).unwrap();
    out
}

#[cfg(test)]
pub(super) fn compact(value: u64) -> String {
    let mut out = String::new();
    write_compact(value, &mut out).unwrap();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_rates_use_the_skin_precision_and_carry_rounding() {
        for (rate_in, label) in [
            (0, ""),
            (999, "999 "),
            (1000, "1.0K"),
            (1024, "1.0K"),
            (4874, "4.9K"),
            (36557, "36.6K"),
            (99_950, "100K"),
            (999_499, "999K"),
            (999_500, "1.0M"),
            (125_000_000, "125M"),
            (1_750_000_000, "1.8G"),
            (1_000_000_000_000, "1.0T"),
        ] {
            assert_eq!(rate(rate_in), label);
        }
    }

    #[test]
    fn compact_counts_do_not_saturate_at_999() {
        for (n, label) in [
            (0, ""),
            (1, "1"),
            (999, "999"),
            (1000, "1K0"),
            (4700, "4K7"),
            (9999, "10K"),
            (32_456, "32K"),
            (100_000, "0M1"),
        ] {
            assert_eq!(compact(n), label);
        }
    }
}
