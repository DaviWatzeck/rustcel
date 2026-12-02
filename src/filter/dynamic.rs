use super::FilterDate;
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, NaiveDateTime, TimeDelta, Timelike};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePeriod {
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DynamicFilter {
    #[default]
    AboveAverage,
    BelowAverage,
    Relative(DatePeriod, i8),
    YearToDate,
    Month(u32),
    Quarter(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DynamicBounds {
    Average(f64),
    Dates { start: f64, end: f64 },
}

impl DynamicFilter {
    pub const OPTIONS: &'static [(Self, &'static str, &'static str)] = &[
        (Self::AboveAverage, "aboveAverage", "Acima da média"),
        (Self::BelowAverage, "belowAverage", "Abaixo da média"),
        (Self::Relative(DatePeriod::Day, -1), "yesterday", "Ontem"),
        (Self::Relative(DatePeriod::Day, 0), "today", "Hoje"),
        (Self::Relative(DatePeriod::Day, 1), "tomorrow", "Amanhã"),
        (
            Self::Relative(DatePeriod::Week, -1),
            "lastWeek",
            "Semana passada",
        ),
        (
            Self::Relative(DatePeriod::Week, 0),
            "thisWeek",
            "Esta semana",
        ),
        (
            Self::Relative(DatePeriod::Week, 1),
            "nextWeek",
            "Próxima semana",
        ),
        (
            Self::Relative(DatePeriod::Month, -1),
            "lastMonth",
            "Mês passado",
        ),
        (
            Self::Relative(DatePeriod::Month, 0),
            "thisMonth",
            "Este mês",
        ),
        (
            Self::Relative(DatePeriod::Month, 1),
            "nextMonth",
            "Próximo mês",
        ),
        (
            Self::Relative(DatePeriod::Quarter, -1),
            "lastQuarter",
            "Trimestre passado",
        ),
        (
            Self::Relative(DatePeriod::Quarter, 0),
            "thisQuarter",
            "Este trimestre",
        ),
        (
            Self::Relative(DatePeriod::Quarter, 1),
            "nextQuarter",
            "Próximo trimestre",
        ),
        (
            Self::Relative(DatePeriod::Year, -1),
            "lastYear",
            "Ano passado",
        ),
        (Self::Relative(DatePeriod::Year, 0), "thisYear", "Este ano"),
        (
            Self::Relative(DatePeriod::Year, 1),
            "nextYear",
            "Próximo ano",
        ),
        (Self::YearToDate, "yearToDate", "Ano até hoje"),
        (Self::Quarter(1), "Q1", "1º trimestre de todos os anos"),
        (Self::Quarter(2), "Q2", "2º trimestre de todos os anos"),
        (Self::Quarter(3), "Q3", "3º trimestre de todos os anos"),
        (Self::Quarter(4), "Q4", "4º trimestre de todos os anos"),
        (Self::Month(1), "M1", "Janeiro de todos os anos"),
        (Self::Month(2), "M2", "Fevereiro de todos os anos"),
        (Self::Month(3), "M3", "Março de todos os anos"),
        (Self::Month(4), "M4", "Abril de todos os anos"),
        (Self::Month(5), "M5", "Maio de todos os anos"),
        (Self::Month(6), "M6", "Junho de todos os anos"),
        (Self::Month(7), "M7", "Julho de todos os anos"),
        (Self::Month(8), "M8", "Agosto de todos os anos"),
        (Self::Month(9), "M9", "Setembro de todos os anos"),
        (Self::Month(10), "M10", "Outubro de todos os anos"),
        (Self::Month(11), "M11", "Novembro de todos os anos"),
        (Self::Month(12), "M12", "Dezembro de todos os anos"),
    ];

    pub fn from_xml(kind: &str) -> Option<Self> {
        Self::OPTIONS
            .iter()
            .find(|(_, name, _)| *name == kind)
            .map(|&(preset, _, _)| preset)
    }

    pub fn xml_name(self) -> Option<&'static str> {
        Self::OPTIONS
            .iter()
            .find(|(preset, _, _)| *preset == self)
            .map(|&(_, name, _)| name)
    }

    pub fn label(self) -> &'static str {
        Self::OPTIONS
            .iter()
            .find(|(preset, _, _)| *preset == self)
            .map_or("", |&(_, _, label)| label)
    }

    pub(crate) fn is_average(self) -> bool {
        matches!(self, Self::AboveAverage | Self::BelowAverage)
    }

    pub(crate) fn has_date_bounds(self) -> bool {
        matches!(self, Self::Relative(..) | Self::YearToDate)
    }

    pub(crate) fn date_bounds(self, today: NaiveDate) -> Option<DynamicBounds> {
        let (start, end) = match self {
            Self::Relative(DatePeriod::Day, offset) => {
                let start = today.checked_add_signed(TimeDelta::days(i64::from(offset)))?;
                (start, start.succ_opt()?)
            }
            Self::Relative(DatePeriod::Week, offset) => {
                let sunday = today
                    .checked_sub_days(Days::new(today.weekday().num_days_from_sunday().into()))?;
                let start = sunday.checked_add_signed(TimeDelta::weeks(i64::from(offset)))?;
                (start, start.checked_add_days(Days::new(7))?)
            }
            Self::Relative(period, offset) => {
                let months = match period {
                    DatePeriod::Month => 1,
                    DatePeriod::Quarter => 3,
                    DatePeriod::Year => 12,
                    _ => return None,
                };
                let month = today.month0() / months * months + 1;
                let boundary = NaiveDate::from_ymd_opt(today.year(), month, 1)?;
                let start = if offset < 0 {
                    boundary.checked_sub_months(Months::new(
                        months * u32::from(offset.unsigned_abs()),
                    ))?
                } else {
                    boundary.checked_add_months(Months::new(months * offset as u32))?
                };
                (start, start.checked_add_months(Months::new(months))?)
            }
            Self::YearToDate => (
                NaiveDate::from_ymd_opt(today.year(), 1, 1)?,
                today.succ_opt()?,
            ),
            _ => return None,
        };
        Some(DynamicBounds::Dates {
            start: excel_serial(start),
            end: excel_serial(end),
        })
    }

    pub(crate) fn matches(self, value: f64, bounds: Option<DynamicBounds>) -> bool {
        if !value.is_finite() {
            return false;
        }
        match (self, bounds) {
            (Self::AboveAverage, Some(DynamicBounds::Average(mean))) => value > mean,
            (Self::BelowAverage, Some(DynamicBounds::Average(mean))) => value < mean,
            (Self::Relative(..) | Self::YearToDate, Some(DynamicBounds::Dates { start, end })) => {
                (start..end).contains(&value)
            }
            (Self::Month(month), _) => {
                FilterDate::from_serial(value).is_some_and(|date| date.month == month)
            }
            (Self::Quarter(quarter), _) => FilterDate::from_serial(value)
                .is_some_and(|date| (date.month - 1) / 3 + 1 == quarter),
            _ => false,
        }
    }
}

fn excel_serial(date: NaiveDate) -> f64 {
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 31).unwrap();
    let leap_day = NaiveDate::from_ymd_opt(1900, 3, 1).unwrap();
    let days = date.signed_duration_since(epoch).num_days();
    (days + i64::from(date >= leap_day)) as f64
}

pub(crate) fn iso_dynamic_serial(value: &str) -> Option<f64> {
    let local = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| DateTime::parse_from_rfc3339(value).map(|stamp| stamp.naive_local()))
        .ok()?;
    let seconds =
        f64::from(local.num_seconds_from_midnight()) + f64::from(local.nanosecond()) / 1e9;
    Some(excel_serial(local.date()) + seconds / 86_400.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_bounds_cover_leap_days_sunday_weeks_and_year_changes() {
        let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
        let verify = |name, as_of, from, to| {
            let filter = DynamicFilter::from_xml(name).unwrap();
            assert_eq!(
                filter.date_bounds(as_of),
                Some(DynamicBounds::Dates {
                    start: excel_serial(from),
                    end: excel_serial(to),
                }),
                "{name}"
            );
            assert!(filter.matches(excel_serial(from) + 0.75, filter.date_bounds(as_of)));
            assert!(!filter.matches(excel_serial(to), filter.date_bounds(as_of)));
        };
        verify(
            "thisMonth",
            date(2024, 2, 29),
            date(2024, 2, 1),
            date(2024, 3, 1),
        );
        verify(
            "thisWeek",
            date(2024, 2, 29),
            date(2024, 2, 25),
            date(2024, 3, 3),
        );
        verify(
            "yearToDate",
            date(2024, 2, 29),
            date(2024, 1, 1),
            date(2024, 3, 1),
        );
        verify(
            "nextQuarter",
            date(2024, 12, 31),
            date(2025, 1, 1),
            date(2025, 4, 1),
        );
        verify(
            "lastYear",
            date(2024, 1, 1),
            date(2023, 1, 1),
            date(2024, 1, 1),
        );

        let february = DynamicFilter::from_xml("M2").unwrap();
        assert!(february.matches(60., None)); // Excel's fictitious 29/02/1900.
        let quarter = DynamicFilter::from_xml("Q1").unwrap();
        assert!(quarter.matches(excel_serial(date(2025, 3, 31)), None));
        assert!(!quarter.matches(excel_serial(date(2025, 4, 1)), None));
        assert_eq!(
            iso_dynamic_serial("2024-02-29T12:00:00-03:00"),
            Some(45351.5)
        );
        for &(preset, name, label) in DynamicFilter::OPTIONS {
            assert_eq!(preset.xml_name(), Some(name));
            assert_eq!(DynamicFilter::from_xml(name), Some(preset));
            assert!(!label.is_empty());
        }
    }
}
