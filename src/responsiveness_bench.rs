use super::*;
use ironcalc::base::types::Cell;
use serde_json::{Value, json};
use std::time::Duration;

const RECORDS: i32 = 490_338;

fn synthetic_book(excluded: i32) -> Book {
    let mut book = book::blank();
    book.paste_text(
        0,
        (1, 1),
        "ID\tValor\tCompetência\tFrente de recuperação\tCódigo\tTotal\tAjuste\tBase\tSaldo\tAnterior\tPróximo\tReferência\n1\t2\t3\tNÃO\n2\t3\t4\tSIM",
    )
    .unwrap();
    let sheet = book.workbook.worksheet_mut(0).unwrap();
    let remove = sheet.cell(2, 4).unwrap().into_owned();
    let keep = sheet.cell(3, 4).unwrap().into_owned();
    let removed_through = |row: i32| i64::from(row) * i64::from(excluded) / i64::from(RECORDS);
    for row in 1..=RECORDS {
        let status = if removed_through(row) > removed_through(row - 1) {
            &remove
        } else {
            &keep
        };
        sheet.sheet_data.set_row(
            row + 1,
            (1..=12).map(|column| {
                let cell = if column == 4 {
                    status.clone()
                } else {
                    let value = if column == 1 {
                        row
                    } else {
                        row % (341 * column)
                    };
                    Cell::NumberCell {
                        v: f64::from(value),
                        s: 0,
                    }
                };
                (column, cell)
            }),
        );
    }
    book
}

fn render_frame(app: &mut App, ctx: &egui::Context) -> egui::FullOutput {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1440., 900.),
            )),
            ..Default::default()
        },
        |ctx| app.update_view(ctx),
    )
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}

fn measure(app: &mut App, ctx: &egui::Context, action: impl FnOnce(&mut App)) -> Value {
    let (wake, repaint) = mpsc::sync_channel(1);
    ctx.set_request_repaint_callback(move |request| {
        if request.delay.is_zero() {
            let _ = wake.try_send(());
        }
    });
    let start = Instant::now();
    action(app);
    assert!(app.task.is_some());
    let mut last_paint = start;
    let mut worst_gap: f64 = 0.;
    let mut worst_frame: f64 = 0.;
    let mut pending_frames = 0;
    while app.task.is_some() {
        let _ = repaint.recv_timeout(Duration::from_millis(16));
        let frame = Instant::now();
        drop(render_frame(app, ctx));
        worst_frame = worst_frame.max(elapsed_ms(frame));
        worst_gap = worst_gap.max(elapsed_ms(last_paint));
        last_paint = Instant::now();
        if app.task.is_some() {
            pending_frames += 1;
        }
        assert!(
            start.elapsed() < Duration::from_secs(50),
            "operation timed out"
        );
    }
    let total = elapsed_ms(start);
    assert!(app.model.is_some(), "{}", app.status);
    let memory = rustcel::process_metrics::resource_use().unwrap();
    json!({"total_ms": total, "max_frame_ms": worst_frame, "max_gap_ms": worst_gap,
           "pending_frames": pending_frames, "peak_mib": memory.peak_working_set as f64 / 1_048_576.})
}

#[test]
#[ignore = "execução pareada no runner Windows com compilação otimizada"]
fn paired_case() {
    let excluded: i32 = std::env::var("RUSTCEL_BENCH_VISIBLE_ROWS")
        .unwrap()
        .parse()
        .unwrap();
    assert!(matches!(excluded, 200_000 | 385_889));
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, None, None);
    app.load(synthetic_book(excluded), "Benchmark sintético".into());
    app.select_cell((1, 4), false);
    app.load_active();
    for _ in 0..2 {
        drop(render_frame(&mut app, &ctx));
    }
    let font = measure(&mut app, &ctx, |app| {
        app.format_selection(
            &ctx,
            GridRange::between((2, 2), (RECORDS + 1, 2)),
            book::FormatPatch {
                font_size: Some(14),
                ..Default::default()
            },
        )
    });
    let m = app.model.as_ref().unwrap();
    for row in [2, RECORDS + 1] {
        let style = m.get_cell_style_index(0, row, 2).unwrap() as usize;
        let styles = &m.workbook.styles;
        assert_eq!(styles.fonts[styles.cell_xfs[style].font_id as usize].sz, 14);
    }
    app.filter_text = "NÃO".into();
    let filter = measure(&mut app, &ctx, |app| app.apply_exact_filter(&ctx));
    assert_eq!(app.filter.as_ref().unwrap().1.len(), excluded as usize);
    let delete = measure(&mut app, &ctx, |app| {
        app.delete(&ctx, Scope::Sheet, None, false)
    });
    let m = app.model.as_ref().unwrap();
    let sheet = m.workbook.worksheet(0).unwrap();
    let retained = RECORDS - excluded;
    assert_eq!(
        sheet.sheet_data.row_indices().count(),
        (retained + 1) as usize
    );
    // Compare every surviving ID in order, including gaps near both ends.
    let removed_through = |row: i32| i64::from(row) * i64::from(excluded) / i64::from(RECORDS);
    let expected = (1..=RECORDS).filter(|&row| removed_through(row) == removed_through(row - 1));
    for (index, id) in expected.enumerate() {
        let actual = sheet.cell(index as i32 + 2, 1).unwrap();
        assert!(matches!(&*actual, Cell::NumberCell { v, .. } if *v == f64::from(id)));
    }
    println!(
        "RUSTCEL_RESPONSIVENESS {}",
        json!({"rows": RECORDS, "excluded": excluded,
        "font": font, "filter": filter, "delete": delete})
    );
}
