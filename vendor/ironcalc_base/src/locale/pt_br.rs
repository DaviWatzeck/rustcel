use super::{Currency, CurrencyFormats, DateFormats, Dates, DecimalFormats, Locale, NumbersProperties};

fn names<const N: usize>(items: [&str; N]) -> Vec<String> {
    items.into_iter().map(str::to_owned).collect()
}

pub(super) fn locale(base: &Locale) -> Locale {
    let months = names([
        "janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto",
        "setembro", "outubro", "novembro", "dezembro",
    ]);
    let months_letter = months
        .iter()
        .map(|month| month.chars().take(1).collect())
        .collect();
    let mut symbols = base.numbers.symbols.clone();
    symbols.decimal = ",".into();
    symbols.group = ".".into();
    symbols.list = ";".into();
    Locale {
        dates: Dates {
            day_names: names([
                "domingo", "segunda-feira", "terça-feira", "quarta-feira", "quinta-feira",
                "sexta-feira", "sábado",
            ]),
            day_names_short: names(["dom", "seg", "ter", "qua", "qui", "sex", "sáb"]),
            months,
            months_short: names([
                "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez",
            ]),
            months_letter,
            date_formats: DateFormats {
                full: "EEEE, d 'de' MMMM 'de' y".into(),
                long: "d 'de' MMMM 'de' y".into(),
                medium: "d 'de' MMM 'de' y".into(),
                short: "dd/MM/y".into(),
            },
            time_formats: DateFormats {
                full: "HH:mm:ss zzzz".into(),
                long: "HH:mm:ss z".into(),
                medium: "HH:mm:ss".into(),
                short: "HH:mm".into(),
            },
            date_time_formats: DateFormats {
                full: "{1} 'às' {0}".into(),
                long: "{1} 'às' {0}".into(),
                medium: "{1} {0}".into(),
                short: "{1} {0}".into(),
            },
        },
        numbers: NumbersProperties {
            symbols,
            decimal_formats: DecimalFormats { standard: "#,##0.###".into() },
            currency_formats: CurrencyFormats {
                standard: "¤ #,##0.00".into(),
                standard_alpha_next_to_number: None,
                standard_no_currency: "#,##0.00".into(),
                accounting: "¤ #,##0.00".into(),
                accounting_alpha_next_to_number: None,
                accounting_no_currency: "#,##0.00".into(),
            },
        },
        currency: Currency { iso: "BRL".into(), symbol: "R$".into() },
    }
}
