use crate::{
    book::{
        Book, DocumentPage, FileRevision, PrintDocument, PrintPreview, Result,
        export_file::{create_export, publish_export},
    },
    grid_style,
    print_render::PageDrawing,
};
use eframe::egui::{self, Pos2, Rect, Vec2};
use krilla::{Document, page::PageSettings};
use std::{io::Write, ops::RangeInclusive, path::Path};

mod vector;

/// The first and last pages use their visible positions in the print preview,
/// starting at one. The printed page labels keep the worksheet's numbering.
pub struct PdfOptions<'a> {
    pub pages: RangeInclusive<usize>,
    pub workbook_name: &'a str,
    pub workbook_path: Option<&'a Path>,
}

pub fn export(
    book: &Book,
    preview: &PrintPreview,
    options: PdfOptions<'_>,
    path: &Path,
    expected: Option<FileRevision>,
    progress: impl FnMut(u8),
) -> Result<usize> {
    export_pages(
        book,
        preview.page_count(),
        |index| DocumentPage::single_sheet(preview, index),
        options,
        path,
        expected,
        progress,
    )
}

pub fn export_document(
    book: &Book,
    document: &PrintDocument,
    options: PdfOptions<'_>,
    path: &Path,
    expected: Option<FileRevision>,
    progress: impl FnMut(u8),
) -> Result<usize> {
    export_pages(
        book,
        document.page_count(),
        |index| document.page(index),
        options,
        path,
        expected,
        progress,
    )
}

fn export_pages<'a>(
    book: &Book,
    page_count: usize,
    page_at: impl Fn(usize) -> Option<DocumentPage<'a>>,
    options: PdfOptions<'_>,
    path: &Path,
    expected: Option<FileRevision>,
    mut progress: impl FnMut(u8),
) -> Result<usize> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    {
        return Err("Escolha um destino com a extensão .pdf.".into());
    }
    if let Some(source) = options.workbook_path
        && let (Ok(source), Ok(destination)) = (source.canonicalize(), path.canonicalize())
        && source == destination
    {
        return Err("Escolha um arquivo diferente da pasta de trabalho aberta.".into());
    }
    let (first, last) = options.pages.into_inner();
    if first == 0 || last < first || last > page_count {
        return Err("Escolha um intervalo válido de páginas.".into());
    }
    let mut temporary = create_export(path, expected)?;
    let mut renderer = PageRenderer::new(book, options.workbook_name, options.workbook_path)?;
    let mut document = Document::new();
    let count = last - first + 1;
    progress(0);
    for (done, number) in (first..=last).enumerate() {
        let page = page_at(number - 1).ok_or("A página solicitada não está disponível.")?;
        renderer.add_page(&mut document, page)?;
        progress(((done + 1) * 94 / count) as u8);
    }
    let bytes = finish_document(document)?;
    temporary
        .as_file_mut()
        .write_all(&bytes)
        .map_err(|error| error.to_string())?;
    progress(98);
    publish_export(temporary, path, expected)?;
    progress(100);
    Ok(count)
}

pub(crate) struct PageRenderer<'a> {
    book: &'a Book,
    name: &'a str,
    path: Option<&'a Path>,
    context: egui::Context,
    fonts: vector::FontSet,
    timestamp: chrono::DateTime<chrono::Local>,
}

impl<'a> PageRenderer<'a> {
    pub(crate) fn new(book: &'a Book, name: &'a str, path: Option<&'a Path>) -> Result<Self> {
        let definitions = grid_style::font_definitions();
        let fonts = vector::FontSet::new(&definitions)?;
        let context = egui::Context::default();
        context.set_fonts(definitions);
        Ok(Self {
            book,
            name,
            path,
            context,
            fonts,
            timestamp: chrono::Local::now(),
        })
    }

    pub(crate) fn add_page(
        &mut self,
        document: &mut Document,
        page: DocumentPage<'_>,
    ) -> Result<()> {
        self.book.workbook.worksheet(page.preview.sheet())?;
        let [width, height] = page.preview.paper_size.map(|points| points as f32);
        let paper = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height));
        let drawing = PageDrawing {
            book: self.book,
            page,
            title: self.name,
            path: self.path,
            timestamp: &self.timestamp,
        };
        let output = self.context.run(
            egui::RawInput {
                screen_rect: Some(paper),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| drawing.paint(ui, paper, 1.));
            },
        );
        let settings = PageSettings::from_wh(width, height).ok_or("Tamanho de papel inválido.")?;
        let mut page = document.start_page_with(settings);
        let mut surface = page.surface();
        vector::draw(&mut surface, &mut self.fonts, paper, output.shapes);
        surface.finish();
        page.finish();
        Ok(())
    }
}

pub(crate) fn finish_document(document: Document) -> Result<Vec<u8>> {
    document
        .finish()
        .map_err(|error| format!("Falha ao renderizar as páginas. {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{GridRange, PageBreakAction, blank};
    use std::fs;

    fn sample() -> Book {
        let mut book = blank();
        book.paste_text(0, (1, 1), "Relatório\tValor\nCafé\t=2+2\nAçúcar\t5")
            .unwrap();
        book.edit_page_breaks(
            0,
            GridRange::between((3, 1), (3, 1)),
            PageBreakAction::Insert,
        )
        .unwrap();
        book
    }

    fn from_second_page() -> PdfOptions<'static> {
        PdfOptions {
            pages: 2..=2,
            workbook_name: "Movimentos.xlsx",
            workbook_path: None,
        }
    }

    #[test]
    fn exports_only_the_selected_page_with_embedded_searchable_text() {
        let book = sample();
        let preview = book.print_preview(0).unwrap();
        assert_eq!(preview.page_count(), 2);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Única.pdf");
        let mut updates = Vec::new();
        let count = export(&book, &preview, from_second_page(), &file, None, |value| {
            updates.push(value)
        })
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(updates, [0, 94, 98, 100]);
        let bytes = fs::read(&file).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let pdf = String::from_utf8_lossy(&bytes);
        assert!(pdf.contains("/ToUnicode"));
        assert_eq!(book.get_formatted_cell_value(0, 2, 2).unwrap(), "4");
    }

    #[test]
    fn leaves_new_or_changed_destinations_intact() {
        let book = sample();
        let preview = book.print_preview(0).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Concorrente.pdf");
        let create_during_export = |progress| {
            if progress == 94 {
                fs::write(&file, b"Outro programa").unwrap();
            }
        };
        assert!(
            export(
                &book,
                &preview,
                from_second_page(),
                &file,
                None,
                create_during_export
            )
            .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), b"Outro programa");
        let revision = FileRevision::read(&file).unwrap();
        let change_during_export = |progress| {
            if progress == 94 {
                fs::write(&file, b"Nova revisao de outro programa").unwrap();
            }
        };
        assert!(
            export(
                &book,
                &preview,
                from_second_page(),
                &file,
                Some(revision),
                change_during_export
            )
            .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), b"Nova revisao de outro programa");
        let revision = FileRevision::read(&file).unwrap();
        export(
            &book,
            &preview,
            from_second_page(),
            &file,
            Some(revision),
            |_| {},
        )
        .unwrap();
        assert!(fs::read(&file).unwrap().starts_with(b"%PDF-"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn refuses_empty_ranges_and_paths_that_could_replace_the_workbook() {
        let book = sample();
        let preview = book.print_preview(0).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("Movimentos.xlsx");
        fs::write(&source, b"xlsx original").unwrap();
        let revision = FileRevision::read(&source).unwrap();
        assert!(
            export(
                &book,
                &preview,
                from_second_page(),
                &source,
                Some(revision),
                |_| {}
            )
            .is_err()
        );
        assert_eq!(fs::read(&source).unwrap(), b"xlsx original");
        let invalid = PdfOptions {
            pages: 1..=3,
            ..from_second_page()
        };
        let destination = dir.path().join("Inválido.pdf");
        assert!(export(&book, &preview, invalid, &destination, None, |_| {}).is_err());
        assert!(!destination.exists());
    }
}
