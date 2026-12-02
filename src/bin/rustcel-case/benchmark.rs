use ironcalc::base::cell::CellValue;
use rustcel::book::{self, Scope};
use rustcel::process_metrics::resource_use;
use serde_json::json;
use std::{path::Path, time::Instant};

pub fn delete_rows(path: &Path, count: i32, pattern: &str) -> book::Result<()> {
    if !(1..=524_287).contains(&count) {
        return Err("Contagem fora do limite.".into());
    }
    let alternating = match pattern {
        "grouped" => false,
        "alternating" => true,
        _ => return Err("Use o padrão grouped ou alternating.".into()),
    };
    let before = resource_use()?;
    let start = Instant::now();
    let (mut book, limitations) = book::open(path)?;
    let open_ms = start.elapsed().as_secs_f64() * 1000.;
    let opened = resource_use()?;
    if !limitations.is_empty() {
        return Err(limitations.join(", "));
    }

    let start = Instant::now();
    let target = book.filter_target(0, 2, 4)?;
    let (filter, rows) = book
        .apply_filter_values(target, vec!["Excluir".into()])?
        .ok_or("Filtro não foi aplicado.")?;
    let filter_ms = start.elapsed().as_secs_f64() * 1000.;
    let filtered = resource_use()?;
    if rows.len() as i32 != count {
        return Err("Filtro não selecionou o número esperado de linhas.".into());
    }

    let start = Instant::now();
    let mut history = book::deletion(&book, &filter, &rows, Scope::Sheet)?;
    history.swap(&mut book)?;
    let delete_ms = start.elapsed().as_secs_f64() * 1000.;
    let deleted = resource_use()?;

    for index in 1..=count {
        let actual = book.get_cell_value_by_index(0, index + 1, 1)?;
        let expected = if alternating {
            2 * index
        } else {
            count + index
        };
        if actual != CellValue::Number(f64::from(expected)) {
            return Err(format!("ID sobrevivente incorreto na posição {index}."));
        }
    }
    if book.get_cell_value_by_index(0, count + 2, 1)? != CellValue::None {
        return Err("Há registros excedentes depois da exclusão.".into());
    }
    println!(
        "{}",
        json!({
            "app":"RUSTCEL", "pattern":pattern, "excluded":count, "status":"ok",
            "open_ms":open_ms, "filter_ms":filter_ms, "delete_ms":delete_ms,
            "open_cpu_ms":opened.cpu_ms-before.cpu_ms,
            "filter_cpu_ms":filtered.cpu_ms-opened.cpu_ms,
            "delete_cpu_ms":deleted.cpu_ms-filtered.cpu_ms,
            "open_peak_mib":opened.peak_working_set as f64 / 1_048_576.,
            "filter_peak_mib":filtered.peak_working_set as f64 / 1_048_576.,
            "peak_working_set_mib":deleted.peak_working_set as f64 / 1_048_576.,
            "post_delete_working_set_mib":deleted.working_set as f64 / 1_048_576.
        })
    );
    Ok(())
}
