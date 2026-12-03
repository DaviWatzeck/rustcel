use crate::book::{DocumentPage, Result};
use std::ops::Range;

#[cfg(windows)]
mod raster;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{PrintChoice, PrintReport, choose_printer, printer_for_test, submit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintMedia {
    pub paper_code: i16,
    pub landscape: bool,
}

impl PrintMedia {
    pub fn of(page: DocumentPage<'_>) -> Result<Self> {
        use crate::book::PagePaper;
        let paper_code = match page.preview.settings.paper {
            // The preview uses A4 when the worksheet leaves paper at its default.
            PagePaper::PrinterDefault => 9,
            PagePaper::Standard(code @ (1 | 3 | 5 | 8 | 9 | 11)) => code as i16,
            _ => return Err("Escolha um papel padrão antes de imprimir.".into()),
        };
        Ok(Self {
            paper_code,
            landscape: page.preview.paper_size[0] > page.preview.paper_size[1],
        })
    }
}

pub fn page_interval(total: usize, first: usize, last: usize) -> Result<Range<usize>> {
    if first == 0 || last < first || last > total {
        return Err("Escolha um intervalo válido de páginas.".into());
    }
    Ok(first - 1..last)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintPlacement {
    pub origin: [i32; 2],
    pub extent: [i32; 2],
    pub raster: [u32; 2],
}

pub fn place_page(
    paper_points: [f64; 2],
    device_pixels: [i32; 2],
    dpi: [i32; 2],
    hard_margin: [i32; 2],
) -> Result<PrintPlacement> {
    if paper_points
        .into_iter()
        .any(|points| points <= 0. || !points.is_finite())
        || device_pixels.into_iter().any(|count| count <= 0)
        || dpi.into_iter().any(|density| density <= 0)
    {
        return Err("A impressora não informou o tamanho da página.".into());
    }
    let printable_points =
        [0, 1].map(|axis| f64::from(device_pixels[axis]) * 72. / f64::from(dpi[axis]));
    let scale = (printable_points[0] / paper_points[0])
        .min(printable_points[1] / paper_points[1])
        .min(1.);
    let extent =
        [0, 1].map(|axis| (paper_points[axis] * scale * f64::from(dpi[axis]) / 72.).round() as i32);
    let origin = [0, 1].map(|axis| (device_pixels[axis] - extent[axis]) / 2 - hard_margin[axis]);
    let raster = [0, 1].map(|axis| {
        (paper_points[axis] * scale * f64::from(dpi[axis].min(300)) / 72.)
            .round()
            .max(1.) as u32
    });
    Ok(PrintPlacement {
        origin,
        extent,
        raster,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_for_hard_device_margins_and_caps_the_raster_resolution() {
        let output = place_page([612., 792.], [5100, 6600], [600, 600], [100, 125]).unwrap();
        assert_eq!(output.origin, [-100, -125]);
        assert_eq!(output.extent, [5100, 6600]);
        assert_eq!(output.raster, [2550, 3300]);
    }

    #[test]
    fn does_not_distort_a_page_when_driver_sizes_differ() {
        let output = place_page([792., 612.], [5100, 6600], [600, 600], [0, 0]).unwrap();
        assert_eq!(output.extent, [5100, 3941]);
        assert_eq!(output.origin, [0, 1329]);
        assert!(place_page([612., 792.], [5100, 0], [600, 600], [0, 0]).is_err());
    }
}
