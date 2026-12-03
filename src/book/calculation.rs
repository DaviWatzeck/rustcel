use super::{Book, Result};

pub use ironcalc::base::CalculationMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalculationOptions {
    pub mode: CalculationMode,
    pub on_save: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{blank, open, save};
    use std::{fs::File, io::Read};

    #[test]
    fn manual_mode_preserves_cached_and_uncomputed_values_across_xlsx() {
        let mut book = blank();
        book.add_sheet("Resumo").unwrap();
        book.paste_text(0, (1, 1), "2\t=A1*3").unwrap();
        book.paste_text(1, (1, 1), "3\t=A1*5\t=Planilha1!B1+B1")
            .unwrap();
        book.swap_calculation_options(&mut CalculationOptions {
            mode: CalculationMode::Manual,
            on_save: false,
        });
        book.paste_text(0, (1, 1), "9").unwrap();
        book.paste_text(1, (1, 1), "8").unwrap();
        book.paste_text(0, (1, 3), "=B1+1").unwrap();
        assert!(book.calculation_pending());
        let value =
            |book: &Book, sheet, column| book.get_formatted_cell_value(sheet, 1, column).unwrap();
        assert_eq!(value(&book, 0, 2), "6");
        assert_eq!(value(&book, 0, 3), "");
        book.calculate_now(Some(0)).unwrap();
        assert_eq!(value(&book, 0, 2), "27");
        assert_eq!(value(&book, 1, 2), "15");
        assert_eq!(value(&book, 1, 3), "21");
        book.paste_text(0, (1, 4), "=C1+1").unwrap();
        book.prepare_calculation_for_save().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("manual.xlsx");
        save(&book, &path).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut xml = String::new();
        zip.by_name("xl/workbook.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains(r#"<calcPr calcMode="manual" calcOnSave="0" calcCompleted="0"/>"#));
        let (mut restored, limits) = open(&path).unwrap();
        assert!(limits.is_empty(), "{limits:?}");
        assert_eq!(
            restored.calculation_options(),
            CalculationOptions {
                mode: CalculationMode::Manual,
                on_save: false
            }
        );
        assert_eq!(value(&restored, 0, 3), "28");
        assert_eq!(value(&restored, 0, 4), "");
        assert_eq!(value(&restored, 1, 2), "15");
        assert!(restored.calculation_pending());
        restored.swap_calculation_options(&mut CalculationOptions {
            mode: CalculationMode::Manual,
            on_save: true,
        });
        restored.prepare_calculation_for_save().unwrap();
        assert_eq!(value(&restored, 0, 4), "29");
        assert_eq!(value(&restored, 1, 3), "67");
        assert!(!restored.calculation_pending());
    }
}

impl Book {
    pub fn calculation_options(&self) -> CalculationOptions {
        CalculationOptions {
            mode: self.calculation_mode(),
            on_save: self.calculate_on_save,
        }
    }

    pub fn swap_calculation_options(&mut self, options: &mut CalculationOptions) {
        let previous = self.calculation_options();
        self.calculate_on_save = options.on_save;
        if previous.mode != options.mode {
            self.model
                .restore_calculation_state(options.mode, self.calculation_pending());
            if options.mode != CalculationMode::Manual {
                self.evaluate();
            }
        }
        *options = previous;
    }

    pub fn calculate_now(&mut self, sheet: Option<u32>) -> Result<()> {
        self.sync_worksheet_filters();
        if let Some(sheet) = sheet {
            self.model.calculate_sheet(sheet)?;
        } else {
            self.model.calculate_all();
        }
        self.formula_values_current = !self.calculation_pending();
        Ok(())
    }

    pub fn prepare_calculation_for_save(&mut self) -> Result<()> {
        if self.calculation_required_on_save() {
            self.calculate_now(None)?;
        }
        Ok(())
    }

    pub fn calculation_required_on_save(&self) -> bool {
        self.calculation_mode() == CalculationMode::Manual
            && self.calculate_on_save
            && self.calculation_pending()
    }
}
