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

/// Converts a core `Series` into chart points in the active currency.
pub fn series_points(series: &Series, currency_kind: Currency, prices: &Prices) -> Vec<ChartPoint> {
    series
        .points
        .iter()
        .map(|pt| {
            let label = Local
                .timestamp_millis_opt(pt.at)
                .earliest()
                .map_or_else(|| pt.at.to_string(), |dt| dt.format("%m-%d %H:%M").to_string());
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
}
