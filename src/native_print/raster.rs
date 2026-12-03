use crate::book::Result;
use ::windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Array,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, GetDpiForSystem, SetThreadDpiAwarenessContext,
};

pub(super) struct Apartment;

impl Apartment {
    pub(super) fn start() -> Result<Self> {
        // A print worker owns the apartment for the lifetime of all WinRT objects.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|error| format!("Falha ao iniciar a renderização do Windows. {error}"))?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub(super) struct RasterDocument {
    document: PdfDocument,
    _source: InMemoryRandomAccessStream,
}

pub(super) struct Bitmap {
    pub width: i32,
    pub height: i32,
    pub pixels: Array<u8>,
}

impl RasterDocument {
    pub(super) fn open(bytes: &[u8]) -> Result<Self> {
        Self::load(bytes)
            .map_err(|error| format!("Falha ao preparar as páginas no Windows. {error}"))
    }

    fn load(bytes: &[u8]) -> ::windows::core::Result<Self> {
        let source = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&source)?;
        writer.WriteBytes(bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        source.Seek(0)?;
        let document = PdfDocument::LoadFromStreamAsync(&source)?.join()?;
        Ok(Self {
            document,
            _source: source,
        })
    }

    pub(super) fn page(&self, index: u32, size: [u32; 2]) -> Result<Bitmap> {
        let bitmap = self
            .rasterize(index, size)
            .map_err(|error| format!("Falha ao rasterizar uma página no Windows. {error}"))?;
        let expected = u64::from(size[0]) * u64::from(size[1]) * 4;
        if bitmap.pixels.len() as u64 != expected {
            return Err("O Windows retornou uma imagem de impressão incompleta.".into());
        }
        Ok(bitmap)
    }

    fn rasterize(&self, index: u32, size: [u32; 2]) -> ::windows::core::Result<Bitmap> {
        let stream = InMemoryRandomAccessStream::new()?;
        let options = PdfPageRenderOptions::new()?;
        // WinRT takes display DIPs. WIC then normalizes the result to the
        // printer's target pixels, including on systems with custom scaling.
        let dpi = f64::from(system_display_dpi());
        let dips = |pixels| (f64::from(pixels) * 96. / dpi).round().max(1.) as u32;
        options.SetDestinationWidth(dips(size[0]))?;
        options.SetDestinationHeight(dips(size[1]))?;
        options.SetIsIgnoringHighContrast(true)?;
        options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
        let page = self.document.GetPage(index)?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?
            .join()?;
        stream.Seek(0)?;
        let image = BitmapDecoder::CreateAsync(&stream)?.join()?;
        let transform = BitmapTransform::new()?;
        if image.PixelWidth()? != size[0] || image.PixelHeight()? != size[1] {
            transform.SetScaledWidth(size[0])?;
            transform.SetScaledHeight(size[1])?;
            transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
        }
        let pixels = image
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Ignore,
                &transform,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?
            .join()?
            .DetachPixelData()?;
        Ok(Bitmap {
            width: size[0] as i32,
            height: size[1] as i32,
            pixels,
        })
    }
}

fn system_display_dpi() -> u32 {
    // Confine the awareness context change to this worker thread and query.
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let dpi = GetDpiForSystem();
        if !previous.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
        dpi.max(96)
    }
}
