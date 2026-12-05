//! Time-series chart point conversion helper for Net Worth and Per-Tab charts.

use chrono::{Local, TimeZone as _};
use gpui_kit::SharedString;
use ipc::currency;
use ipc::slices::{Currency, Prices, Series};

/// One plotted point with formatted local timestamp label and converted value.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartPoint {
    pub label: SharedString,
    pub value: f64,
}

/// Formats a chart value with at most 3 decimal places and the localized currency `unit`.
pub fn format_chart_value(value: f64, unit: &str) -> SharedString {
    let clean = if value.abs() < 0.0005 { 0.0 } else { value };
    let raw = format!("{clean:.3}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed} {unit}").into()
}

/// Converts a core `Series` into chart points in the active currency.
pub fn series_points(series: &Series, currency_kind: Currency, prices: &Prices) -> Vec<ChartPoint> {
    series
        .points
        .iter()
        .map(|pt| {
            let label = Local.timestamp_millis_opt(pt.at).earliest().map_or_else(
                || pt.at.to_string(),
                |dt| dt.format("%m-%d %H:%M").to_string(),
            );
            let value = currency::convert(pt.value, currency_kind, prices).unwrap_or(pt.value);
            ChartPoint {
                label: label.into(),
                value,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ipc::slices::Point;

    use super::*;

    #[test]
    fn series_points_converts_currency_and_formats_timestamp() {
        let series = Series {
            name: "Main".to_owned(),
            points: vec![Point {
                at: 1_700_000_000_000,
                value: 300.0,
            }],
        };
        let prices = Prices {
            divine_rate: Some(150.0),
            ..Prices::default()
        };
        let pts = series_points(&series, Currency::Divine, &prices);
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].value, 2.0);
        assert!(!pts[0].label.is_empty());
    }

    #[test]
    fn format_chart_value_caps_decimals_and_adds_unit() {
        let locale = ipc::Locale::english();
        let unit = |c| locale.key(currency::short(c));
        let div = unit(Currency::Divine);
        assert_eq!(
            format_chart_value(214.265_328_522_532_8, &div).as_ref(),
            format!("214.265 {div}")
        );
        assert_eq!(format_chart_value(2.0, &div).as_ref(), format!("2 {div}"));
        let chaos = unit(Currency::Chaos);
        assert_eq!(
            format_chart_value(12.5, &chaos).as_ref(),
            format!("12.5 {chaos}")
        );
        let ex = unit(Currency::Exalted);
        assert_eq!(format_chart_value(-0.0001, &ex).as_ref(), format!("0 {ex}"));
    }
}
