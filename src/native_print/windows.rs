use super::{
    PrintMedia, PrintPlacement, page_interval, place_page,
    raster::{Apartment, Bitmap, RasterDocument},
};
use crate::{
    book::{Book, PrintDocument, Result},
    pdf_export::{PageRenderer, finish_document},
};
use krilla::Document;
use std::{
    ffi::OsStr,
    mem::{offset_of, size_of},
    ops::Range,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HGLOBAL},
    Graphics::{
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, DEVMODEW, DIB_RGB_COLORS, DM_FORMNAME,
            DM_IN_BUFFER, DM_ORIENTATION, DM_OUT_BUFFER, DM_PAPERLENGTH, DM_PAPERSIZE,
            DM_PAPERWIDTH, DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DeleteDC, GetDeviceCaps,
            HALFTONE, HDC, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX,
            PHYSICALOFFSETY, PHYSICALWIDTH, ResetDCW, SRCCOPY, SetBrushOrgEx, SetStretchBltMode,
            StretchDIBits,
        },
        Printing::{ClosePrinter, DocumentPropertiesW, OpenPrinterW, PRINTER_HANDLE},
    },
    Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
    System::{
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{OleInitialize, OleUninitialize},
    },
    UI::{
        Controls::Dialogs::{
            PD_HIDEPRINTTOFILE, PD_NOCURRENTPAGE, PD_NOSELECTION, PD_PAGENUMS, PD_RESULT_PRINT,
            PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEXW, PRINTPAGERANGE, PrintDlgExW,
            START_PAGE_GENERAL,
        },
        Input::KeyboardAndMouse::GetActiveWindow,
        WindowsAndMessaging::IDOK,
    },
};

const PAGES_PER_BATCH: usize = 8;

pub struct PrintChoice {
    device: Vec<u16>,
    mode: DeviceMode,
    interval: Range<usize>,
}

pub struct PrintReport {
    pub pages: usize,
    pub printer: String,
    pub job_id: i32,
}

pub fn choose_printer(total: usize) -> Result<Option<PrintChoice>> {
    let last =
        u32::try_from(total).map_err(|_| "Divida o documento em áreas de impressão menores.")?;
    if last == 0 {
        return Err("Nenhuma página está disponível para impressão.".into());
    }
    let initialized = unsafe { OleInitialize(null()) };
    if initialized < 0 {
        return Err(format!(
            "Falha ao iniciar o diálogo de impressão. Código {initialized:#010x}."
        ));
    }
    let apartment = DialogApartment;
    let mut range = PRINTPAGERANGE {
        nFromPage: 1,
        nToPage: last,
    };
    let mut dialog = PrintDialog(PRINTDLGEXW {
        lStructSize: size_of::<PRINTDLGEXW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        Flags: PD_NOSELECTION
            | PD_NOCURRENTPAGE
            | PD_HIDEPRINTTOFILE
            | PD_USEDEVMODECOPIESANDCOLLATE,
        nMinPage: 1,
        nMaxPage: last,
        nCopies: 1,
        nMaxPageRanges: 1,
        lpPageRanges: &mut range,
        nStartPage: START_PAGE_GENERAL,
        ..Default::default()
    });
    if dialog.0.hwndOwner.is_null() {
        return Err("A janela do RUSTCEL precisa estar ativa para escolher a impressora.".into());
    }
    let status = unsafe { PrintDlgExW(&mut dialog.0) };
    if status < 0 {
        return Err(format!(
            "O Windows não abriu as opções de impressão. Código {status:#010x}."
        ));
    }
    if dialog.0.dwResultAction != PD_RESULT_PRINT {
        return Ok(None);
    }
    let interval = if dialog.0.Flags & PD_PAGENUMS != 0 && dialog.0.nPageRanges == 1 {
        page_interval(total, range.nFromPage as usize, range.nToPage as usize)?
    } else {
        page_interval(total, 1, total)?
    };
    let names = LockedMemory::new(dialog.0.hDevNames)?;
    let device = names.device_name()?;
    let selected = LockedMemory::new(dialog.0.hDevMode)?;
    let mode = DeviceMode::from_selection(&selected)?;
    drop(selected);
    drop(names);
    drop(dialog);
    drop(apartment);
    Ok(Some(PrintChoice {
        device,
        mode,
        interval,
    }))
}

struct DialogApartment;

impl Drop for DialogApartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

struct PrintDialog(PRINTDLGEXW);

impl Drop for PrintDialog {
    fn drop(&mut self) {
        // The result handles belong to the caller, including on cancellation.
        unsafe {
            if !self.0.hDevMode.is_null() {
                GlobalFree(self.0.hDevMode);
            }
            if !self.0.hDevNames.is_null() {
                GlobalFree(self.0.hDevNames);
            }
            if !self.0.hDC.is_null() {
                DeleteDC(self.0.hDC);
            }
        }
    }
}

struct LockedMemory {
    handle: HGLOBAL,
    pointer: *const u8,
    size: usize,
}

impl LockedMemory {
    fn new(handle: HGLOBAL) -> Result<Self> {
        if handle.is_null() {
            return Err("O Windows não retornou as opções da impressora.".into());
        }
        let size = unsafe { GlobalSize(handle) };
        let pointer = unsafe { GlobalLock(handle) }.cast::<u8>();
        if pointer.is_null() {
            return Err(windows_error(
                "Não foi possível ler as opções da impressora.",
            ));
        }
        Ok(Self {
            handle,
            pointer,
            size,
        })
    }

    fn device_name(&self) -> Result<Vec<u16>> {
        // DEVNAMES uses UTF-16 offsets counted from the start of this block.
        let words =
            unsafe { std::slice::from_raw_parts(self.pointer.cast::<u16>(), self.size / 2) };
        let device = words
            .get(1)
            .filter(|&&offset| offset >= 4)
            .and_then(|&offset| words.get(usize::from(offset)..))
            .ok_or("O Windows retornou um nome de impressora inválido.")?;
        let end = device
            .iter()
            .position(|&unit| unit == 0)
            .filter(|&position| position != 0)
            .ok_or("O Windows retornou um nome de impressora inválido.")?;
        Ok(device[..=end].to_vec())
    }
}

impl Drop for LockedMemory {
    fn drop(&mut self) {
        unsafe { GlobalUnlock(self.handle) };
    }
}

#[derive(Clone)]
struct DeviceMode(Vec<u32>);

impl DeviceMode {
    fn with_bytes(size: usize) -> Self {
        // The public DEVMODE is followed by driver-owned data; keep it aligned.
        Self(vec![
            0;
            size.max(size_of::<DEVMODEW>())
                .div_ceil(size_of::<u32>())
        ])
    }

    fn from_selection(selected: &LockedMemory) -> Result<Self> {
        if selected.size < offset_of!(DEVMODEW, dmFormName) {
            return Err("As opções da impressora estão incompletas.".into());
        }
        let mut mode = Self::with_bytes(selected.size);
        unsafe {
            std::ptr::copy_nonoverlapping(
                selected.pointer,
                mode.0.as_mut_ptr().cast::<u8>(),
                selected.size,
            );
        }
        mode.validate(selected.size)?;
        Ok(mode)
    }

    fn validate(&self, data_size: usize) -> Result<()> {
        let data = unsafe { &*self.as_ptr() };
        let header = usize::from(data.dmSize);
        if header < offset_of!(DEVMODEW, dmFormName)
            || header + usize::from(data.dmDriverExtra) > data_size
        {
            return Err("O driver retornou opções de impressão inválidas.".into());
        }
        Ok(())
    }

    fn as_ptr(&self) -> *const DEVMODEW {
        self.0.as_ptr().cast()
    }

    fn as_mut_ptr(&mut self) -> *mut DEVMODEW {
        self.0.as_mut_ptr().cast()
    }

    fn set_media(&mut self, media: PrintMedia) {
        let mode = unsafe { &mut *self.as_mut_ptr() };
        mode.dmFields = (mode.dmFields & !(DM_PAPERLENGTH | DM_PAPERWIDTH | DM_FORMNAME))
            | DM_ORIENTATION
            | DM_PAPERSIZE;
        mode.Anonymous1.Anonymous1.dmOrientation = if media.landscape {
            DMORIENT_LANDSCAPE
        } else {
            DMORIENT_PORTRAIT
        } as i16;
        mode.Anonymous1.Anonymous1.dmPaperSize = media.paper_code;
    }
}

struct Printer(PRINTER_HANDLE);

impl Printer {
    fn open(device: &[u16]) -> Result<Self> {
        let mut handle = PRINTER_HANDLE::default();
        if unsafe { OpenPrinterW(device.as_ptr(), &mut handle, null()) } == 0 {
            return Err(windows_error(
                "Não foi possível abrir a impressora selecionada.",
            ));
        }
        Ok(Self(handle))
    }

    fn mode(&self, device: &[u16], input: Option<&DeviceMode>) -> Result<DeviceMode> {
        let size = unsafe {
            DocumentPropertiesW(null_mut(), self.0, device.as_ptr(), null_mut(), null(), 0)
        };
        if size <= 0 {
            return Err(windows_error(
                "O driver não informou as opções de impressão.",
            ));
        }
        let mut mode = DeviceMode::with_bytes(size as usize);
        let (ptr, flags) = input.map_or((null(), DM_OUT_BUFFER), |mode| {
            (mode.as_ptr(), DM_IN_BUFFER | DM_OUT_BUFFER)
        });
        let result = unsafe {
            DocumentPropertiesW(
                null_mut(),
                self.0,
                device.as_ptr(),
                mode.as_mut_ptr(),
                ptr,
                flags,
            )
        };
        if result != IDOK {
            return Err(windows_error(
                "O driver não aceitou as opções de impressão.",
            ));
        }
        mode.validate(size as usize)?;
        Ok(mode)
    }
}

impl Drop for Printer {
    fn drop(&mut self) {
        unsafe { ClosePrinter(self.0) };
    }
}

/// Used by the reproducible Windows smoke case, with a local virtual printer.
#[doc(hidden)]
pub fn printer_for_test(total: usize, first: usize, last: usize) -> Result<PrintChoice> {
    let interval = page_interval(total, first, last)?;
    let device = wide(OsStr::new("Microsoft Print to PDF"));
    let printer = Printer::open(&device)?;
    let mode = printer.mode(&device, None)?;
    Ok(PrintChoice {
        device,
        mode,
        interval,
    })
}

pub fn submit(
    book: &Book,
    document: &PrintDocument,
    title: &str,
    source_path: Option<&Path>,
    choice: PrintChoice,
    output_path: Option<&Path>,
    mut progress: impl FnMut(u8),
) -> Result<PrintReport> {
    let _apartment = Apartment::start()?;
    let mut renderer = PageRenderer::new(book, title, source_path)?;
    let printer = Printer::open(&choice.device)?;
    let mut modes = Vec::new();
    let mut page_media = Vec::with_capacity(choice.interval.len());
    for index in choice.interval.clone() {
        let page = document
            .page(index)
            .ok_or("A página solicitada não está disponível.")?;
        let media = PrintMedia::of(page)?;
        let mode_index = if let Some(index) = modes.iter().position(|(kind, _)| *kind == media) {
            index
        } else {
            let mut requested = choice.mode.clone();
            requested.set_media(media);
            let validated = printer.mode(&choice.device, Some(&requested))?;
            modes.push((media, validated));
            modes.len() - 1
        };
        page_media.push(mode_index);
    }
    let mut current_mode = *page_media.first().ok_or("Nenhuma página selecionada.")?;
    let mut job = PrintJob::create(&choice.device, &modes[current_mode].1)?;
    let request_name = wide(OsStr::new(title));
    let output = output_path.map(|path| wide(path.as_os_str()));
    let count = choice.interval.len();
    let mut sent = 0;
    let mut job_id = 0;
    progress(0);

    for first in (choice.interval.start..choice.interval.end).step_by(PAGES_PER_BATCH) {
        let last = (first + PAGES_PER_BATCH).min(choice.interval.end);
        let mut pdf = Document::new();
        for index in first..last {
            renderer.add_page(
                &mut pdf,
                document.page(index).ok_or("Página de impressão ausente.")?,
            )?;
        }
        let raster = RasterDocument::open(&finish_document(pdf)?)?;
        for index in first..last {
            let next_mode = page_media[index - choice.interval.start];
            if next_mode != current_mode {
                job.set_mode(&modes[next_mode].1)?;
                current_mode = next_mode;
            }
            let page = document.page(index).ok_or("Página de impressão ausente.")?;
            let placement = job.placement(page.preview.paper_size)?;
            let bitmap = raster.page((index - first) as u32, placement.raster)?;
            if sent == 0 {
                job_id = job.start(&request_name, output.as_deref())?;
            }
            job.write_page(placement, &bitmap)?;
            sent += 1;
            progress((sent * 97 / count) as u8);
        }
    }
    job.end()?;
    progress(100);
    Ok(PrintReport {
        pages: sent,
        printer: String::from_utf16_lossy(&choice.device[..choice.device.len() - 1]),
        job_id,
    })
}

struct PrintJob {
    dc: HDC,
    started: bool,
}

impl PrintJob {
    fn create(device: &[u16], mode: &DeviceMode) -> Result<Self> {
        let driver = wide(OsStr::new("WINSPOOL"));
        let dc = unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), null(), mode.as_ptr()) };
        if dc.is_null() {
            return Err(windows_error("Não foi possível preparar a impressora."));
        }
        Ok(Self { dc, started: false })
    }

    fn start(&mut self, title: &[u16], output: Option<&[u16]>) -> Result<i32> {
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: title.as_ptr(),
            lpszOutput: output.map_or(null(), <[u16]>::as_ptr),
            ..Default::default()
        };
        let result = unsafe { StartDocW(self.dc, &info) };
        if result <= 0 {
            return Err(windows_error("O Windows não iniciou a impressão."));
        }
        self.started = true;
        Ok(result)
    }

    fn set_mode(&mut self, mode: &DeviceMode) -> Result<()> {
        // ResetDC must be called between completed pages, outside StartPage/EndPage.
        let reset = unsafe { ResetDCW(self.dc, mode.as_ptr()) };
        if reset.is_null() {
            return Err(windows_error(
                "O driver não conseguiu trocar o papel ou a orientação.",
            ));
        }
        self.dc = reset;
        Ok(())
    }

    fn placement(&self, paper: [f64; 2]) -> Result<PrintPlacement> {
        let cap = |key| unsafe { GetDeviceCaps(self.dc, key as i32) };
        place_page(
            paper,
            [cap(PHYSICALWIDTH), cap(PHYSICALHEIGHT)],
            [cap(LOGPIXELSX), cap(LOGPIXELSY)],
            [cap(PHYSICALOFFSETX), cap(PHYSICALOFFSETY)],
        )
    }

    fn write_page(&self, placement: PrintPlacement, bitmap: &Bitmap) -> Result<()> {
        if unsafe { StartPage(self.dc) } <= 0 {
            return Err(windows_error("O driver não abriu a página para impressão."));
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bitmap.width,
            biHeight: -bitmap.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        };
        let [x, y] = placement.origin;
        let [width, height] = placement.extent;
        let lines = unsafe {
            SetStretchBltMode(self.dc, HALFTONE as i32);
            SetBrushOrgEx(self.dc, 0, 0, null_mut());
            StretchDIBits(
                self.dc,
                x,
                y,
                width,
                height,
                0,
                0,
                bitmap.width,
                bitmap.height,
                bitmap.pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        if lines <= 0 || unsafe { EndPage(self.dc) } <= 0 {
            return Err(windows_error("O driver não recebeu a página completa."));
        }
        Ok(())
    }

    fn end(&mut self) -> Result<()> {
        if unsafe { EndDoc(self.dc) } <= 0 {
            return Err(windows_error(
                "O Windows não concluiu o envio para a impressora.",
            ));
        }
        self.started = false;
        Ok(())
    }
}

impl Drop for PrintJob {
    fn drop(&mut self) {
        unsafe {
            if self.started {
                AbortDoc(self.dc);
            }
            DeleteDC(self.dc);
        }
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn windows_error(message: &str) -> String {
    let native = std::io::Error::last_os_error();
    if native.raw_os_error().is_some_and(|number| number != 0) {
        format!("{message} {native}")
    } else {
        message.to_owned()
    }
}
