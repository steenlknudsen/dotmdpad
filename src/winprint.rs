//! Direct printing on Windows, without opening a browser window.
//!
//! 1. [`print_dialog`] shows the standard Windows print dialog (printer, copies, pages…).
//! 2. The caller lays the document out exactly like PDF export (an invisible Chromium-based
//!    browser renders the print HTML to a PDF), sized for the chosen paper ([`Printer::paper_mm`]).
//! 3. [`Printer::print_pdf`] draws each PDF page with the PDF renderer built into Windows
//!    (`Windows.Data.Pdf`) and sends it to the printer through GDI.

use std::path::Path;

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::Win32::Foundation::{GlobalFree, HGLOBAL, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Printing::GetDefaultPrinterW;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDCW, DEVMODEW, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HALFTONE, HDC,
    LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, SRCCOPY, SetBrushOrgEx,
    SetStretchBltMode, StretchDIBits,
};
use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Controls::Dialogs::{
    DEVNAMES, PD_NOCURRENTPAGE, PD_NOSELECTION, PD_PAGENUMS, PD_RESULT_PRINT, PD_USEDEVMODECOPIESANDCOLLATE,
    PRINTDLGEXW, PRINTPAGERANGE, PrintDlgExW, START_PAGE_GENERAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Pages are sent as images at no more than this resolution: sharp text, sensible spool size.
const MAX_DPI: i32 = 300;
/// Win32 `ERROR_CANCELLED` (e.g. "Save Print Output As" cancelled for a print-to-file printer).
const ERROR_CANCELLED: i32 = 1223;

/// The printer and options chosen in the print dialog.
pub struct PrintJob {
    /// Printer name, NUL-terminated UTF-16.
    device: Vec<u16>,
    /// The printer settings (`DEVMODEW` plus driver data), 8-byte aligned. Empty = defaults.
    devmode: Vec<u64>,
    /// 1-based, inclusive page ranges; `None` prints all pages.
    ranges: Option<Vec<(u32, u32)>>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Frees the dialog's global memory handles when dropped.
struct Globals([HGLOBAL; 2]);

impl Drop for Globals {
    fn drop(&mut self) {
        for h in self.0 {
            if !h.0.is_null() {
                // SAFETY: the handles were allocated by PrintDlgExW and are freed exactly once.
                let _ = unsafe { GlobalFree(Some(h)) };
            }
        }
    }
}

struct GlobalLockGuard {
    handle: HGLOBAL,
    ptr: *const u8,
}

impl GlobalLockGuard {
    /// # Safety
    /// `handle` must be a valid global memory handle.
    unsafe fn lock(handle: HGLOBAL) -> Option<Self> {
        // SAFETY: caller guarantees `handle` is valid.
        let ptr = unsafe { GlobalLock(handle) }.cast::<u8>();
        (!ptr.is_null()).then_some(Self { handle, ptr })
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was locked by `GlobalLockGuard::lock`.
        let _ = unsafe { GlobalUnlock(self.handle) };
    }
}

struct WinRtGuard(bool);

impl WinRtGuard {
    fn init() -> Result<Self, String> {
        // SAFETY: plain WinRT apartment initialisation of the current thread.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self(true)),
            Err(e) if e.code() == RPC_E_CHANGED_MODE => {
                Err("Cannot initialise Windows PDF rendering on an STA thread.".to_owned())
            }
            Err(e) => Err(format!("Could not initialise Windows PDF rendering: {}", e.message())),
        }
    }
}

impl Drop for WinRtGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with a successful `RoInitialize` on this thread.
            unsafe { RoUninitialize() };
        }
    }
}

/// Copy a global memory block into an 8-byte aligned buffer.
///
/// # Safety
/// `h` must be a valid global memory handle.
unsafe fn global_copy(h: HGLOBAL) -> Result<Vec<u64>, String> {
    unsafe {
        let size = GlobalSize(h);
        let Some(guard) = GlobalLockGuard::lock(h) else {
            return Err("Could not read the printer settings.".to_owned());
        };
        if size == 0 {
            return Err("Could not read the printer settings.".to_owned());
        }
        let mut buf = vec![0u64; size.div_ceil(8)];
        std::ptr::copy_nonoverlapping(guard.ptr, buf.as_mut_ptr().cast::<u8>(), size);
        Ok(buf)
    }
}

/// Read the printer name out of a `DEVNAMES` block.
///
/// # Safety
/// `h` must be a valid global memory handle holding a `DEVNAMES` structure.
unsafe fn device_name(h: HGLOBAL) -> Result<Vec<u16>, String> {
    unsafe {
        let byte_size = GlobalSize(h);
        let Some(guard) = GlobalLockGuard::lock(h) else {
            return Err("Could not read the printer name.".to_owned());
        };
        if byte_size < size_of::<DEVNAMES>() {
            return Err("Could not read the printer name.".to_owned());
        }
        let names = &*guard.ptr.cast::<DEVNAMES>();
        let offset_bytes = usize::from(names.wDeviceOffset) * 2;
        if offset_bytes < size_of::<DEVNAMES>() || offset_bytes >= byte_size {
            return Err("Could not read the printer name.".to_owned());
        }
        let max_units = (byte_size - offset_bytes) / 2;
        let slice = std::slice::from_raw_parts(guard.ptr.add(offset_bytes).cast::<u16>(), max_units);
        let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let mut name = slice[..len].to_vec();
        name.push(0);
        Ok(name)
    }
}

/// Show the standard Windows print dialog. Returns `Ok(None)` if the user cancelled.
pub fn print_dialog() -> Result<Option<PrintJob>, String> {
    let mut ranges = [PRINTPAGERANGE::default(); 16];
    // SAFETY: called on the UI thread, which owns the active window.
    let owner = unsafe { GetActiveWindow() };
    if owner.is_invalid() {
        return Err("No window to attach the print dialog to.".to_owned());
    }
    let mut pd = PRINTDLGEXW {
        lStructSize: size_of::<PRINTDLGEXW>() as u32,
        hwndOwner: owner,
        // The driver handles copies and collation (it knows what the printer can do).
        Flags: PD_NOSELECTION | PD_NOCURRENTPAGE | PD_USEDEVMODECOPIESANDCOLLATE,
        nMaxPageRanges: ranges.len() as u32,
        lpPageRanges: ranges.as_mut_ptr(),
        nMinPage: 1,
        // The page count isn't known until the document has been laid out for the chosen paper.
        nMaxPage: 9999,
        nCopies: 1,
        nStartPage: START_PAGE_GENERAL,
        ..Default::default()
    };
    // SAFETY: `pd` is fully initialised and `ranges` outlives the call.
    unsafe { PrintDlgExW(&mut pd) }.map_err(|e| format!("Could not open the print dialog: {}", e.message()))?;
    let _free = Globals([pd.hDevMode, pd.hDevNames]);
    if pd.dwResultAction != PD_RESULT_PRINT || pd.hDevNames.0.is_null() {
        return Ok(None);
    }
    // SAFETY: both handles come from a successful PrintDlgExW call.
    let device = unsafe { device_name(pd.hDevNames) }?;
    let devmode = if pd.hDevMode.0.is_null() { Vec::new() } else { unsafe { global_copy(pd.hDevMode) }? };
    let ranges = pd.Flags.contains(PD_PAGENUMS).then(|| {
        ranges[..(pd.nPageRanges as usize).min(ranges.len())].iter().map(|r| (r.nFromPage, r.nToPage)).collect()
    });
    Ok(Some(PrintJob { device, devmode, ranges }))
}

/// The default printer with its default settings, if one is set up. Shows no UI.
pub fn default_printer() -> Option<PrintJob> {
    let mut len = 0u32;
    // SAFETY: the first call only asks for the buffer size.
    let _ = unsafe { GetDefaultPrinterW(None, &mut len) };
    if len == 0 {
        return None;
    }
    let mut name = vec![0u16; len as usize];
    // SAFETY: `name` has room for `len` characters, including the terminating NUL.
    if !unsafe { GetDefaultPrinterW(Some(PWSTR(name.as_mut_ptr())), &mut len) }.as_bool() {
        return None;
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    name.truncate(end);
    name.push(0);
    Some(PrintJob { device: name, devmode: Vec::new(), ranges: None })
}

/// A readable paper name for a sheet size, e.g. "A4", "US Letter landscape" or "200 × 300 mm".
pub fn paper_label((w, h): (f32, f32)) -> String {
    const SIZES: &[(&str, f32, f32)] = &[
        ("A3", 297.0, 420.0),
        ("A4", 210.0, 297.0),
        ("A5", 148.0, 210.0),
        ("B5", 176.0, 250.0),
        ("US Letter", 215.9, 279.4),
        ("US Legal", 215.9, 355.6),
    ];
    let close = |a: f32, b: f32| (a - b).abs() < 1.5;
    for &(name, pw, ph) in SIZES {
        if close(w, pw) && close(h, ph) {
            return name.to_owned();
        }
        if close(w, ph) && close(h, pw) {
            return format!("{name} landscape");
        }
    }
    format!("{:.0} × {:.0} mm", w, h)
}

/// Render every page of a PDF as an image at `scale` pixels per DIP (1/96 inch), in order.
/// `page(index, count, image)` receives each page; return `false` to stop early.
/// Blocks: run it on a background thread.
pub fn render_pdf_pages(
    pdf: &Path,
    scale: f32,
    mut page: impl FnMut(u32, u32, image::RgbaImage) -> bool,
) -> Result<(), String> {
    let _winrt = WinRtGuard::init()?;
    let doc = load_pdf(pdf).map_err(|e| format!("Could not read the preview: {}", e.message()))?;
    let count = doc.PageCount().map_err(|e| e.message())?;
    for index in 0..count {
        let size = doc.GetPage(index).and_then(|p| p.Size()).map_err(|e| e.message())?;
        let width = (size.Width * scale).round().max(1.0) as u32;
        let height = (size.Height * scale).round().max(1.0) as u32;
        let png = render_png(&doc, index, width, height).map_err(|e| e.message())?;
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?
            .to_rgba8();
        if !page(index, count, img) {
            break;
        }
    }
    Ok(())
}

impl PrintJob {
    /// Print to the named printer with its default settings (used by tests).
    #[cfg(test)]
    pub fn for_printer(name: &str) -> Self {
        Self { device: wide(name), devmode: Vec::new(), ranges: None }
    }

    pub fn printer_name(&self) -> String {
        String::from_utf16_lossy(&self.device[..self.device.len().saturating_sub(1)])
    }

    /// Connect to the printer. Use the result on one thread only.
    pub fn open(&self) -> Result<Printer, String> {
        let devmode = if self.devmode.is_empty() {
            None
        } else {
            let byte_size = self.devmode.len() * size_of::<u64>();
            if byte_size < size_of::<DEVMODEW>() {
                return Err("Invalid printer settings.".to_owned());
            }
            // SAFETY: `self.devmode` is 8-byte aligned and at least `size_of::<DEVMODEW>()` bytes.
            let dm = unsafe { &*self.devmode.as_ptr().cast::<DEVMODEW>() };
            let needed = usize::from(dm.dmSize) + usize::from(dm.dmDriverExtra);
            if usize::from(dm.dmSize) < size_of::<DEVMODEW>() || needed > byte_size {
                return Err("Invalid printer settings.".to_owned());
            }
            Some(self.devmode.as_ptr().cast::<DEVMODEW>())
        };
        // SAFETY: `device` is NUL-terminated and `devmode` is bounds-checked above.
        let dc = unsafe { CreateDCW(PCWSTR::null(), PCWSTR(self.device.as_ptr()), PCWSTR::null(), devmode) };
        if dc.is_invalid() {
            return Err(format!("Could not connect to the printer “{}”.", self.printer_name()));
        }
        // SAFETY: `dc` is a valid device context.
        let cap = |index| unsafe { GetDeviceCaps(Some(dc), index) };
        let printer = Printer {
            dc,
            name: self.printer_name(),
            dpi: (cap(LOGPIXELSX).max(1), cap(LOGPIXELSY).max(1)),
            paper: (cap(PHYSICALWIDTH), cap(PHYSICALHEIGHT)),
            offset: (cap(PHYSICALOFFSETX), cap(PHYSICALOFFSETY)),
        };
        if printer.paper.0 <= 0 || printer.paper.1 <= 0 {
            return Err(format!("The printer “{}” did not report its paper size.", printer.name));
        }
        Ok(printer)
    }

    /// Pages to print out of `count`, in order (1-based).
    pub fn pages(&self, count: u32) -> Vec<u32> {
        pages_to_print(self.ranges.as_deref(), count)
    }
}

/// Expand page ranges into page numbers, dropping pages the document doesn't have.
fn pages_to_print(ranges: Option<&[(u32, u32)]>, count: u32) -> Vec<u32> {
    match ranges {
        None => (1..=count).collect(),
        Some(ranges) => ranges
            .iter()
            .flat_map(|&(a, b)| a.min(b)..=a.max(b).min(count))
            .filter(|p| (1..=count).contains(p))
            .collect(),
    }
}

/// A connected printer (a GDI printer device context).
pub struct Printer {
    dc: HDC,
    name: String,
    /// Device pixels per inch (x, y).
    dpi: (i32, i32),
    /// Whole sheet in device pixels, in the chosen orientation.
    paper: (i32, i32),
    /// Top-left corner of the printable area on the sheet.
    offset: (i32, i32),
}

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: the DC was created by CreateDCW and is deleted once.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

/// Where a page lands on the sheet, in device pixels relative to the printable area, and the
/// size to render it at.
#[derive(Debug, PartialEq)]
struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    render_width: u32,
    render_height: u32,
}

/// Fit a page of `page_in` inches onto the sheet (centred, keeping its proportions).
fn place(page_in: (f64, f64), dpi: (i32, i32), paper: (i32, i32), offset: (i32, i32)) -> Placement {
    let (dpi_x, dpi_y) = (f64::from(dpi.0), f64::from(dpi.1));
    let natural = (page_in.0 * dpi_x, page_in.1 * dpi_y);
    // Normally 1.0: the PDF was laid out for this paper. Shrink to fit otherwise.
    let scale = (f64::from(paper.0) / natural.0).min(f64::from(paper.1) / natural.1);
    let (w, h) = (natural.0 * scale, natural.1 * scale);
    let render_dpi = f64::from(MAX_DPI.min(dpi.0).min(dpi.1));
    Placement {
        x: ((f64::from(paper.0) - w) / 2.0).round() as i32 - offset.0,
        y: ((f64::from(paper.1) - h) / 2.0).round() as i32 - offset.1,
        width: w.round() as i32,
        height: h.round() as i32,
        render_width: (w / dpi_x * render_dpi).round().max(1.0) as u32,
        render_height: (h / dpi_y * render_dpi).round().max(1.0) as u32,
    }
}

/// Convert an RGB image to a bottom-up 24-bit DIB (BGR, rows padded to 4 bytes).
/// Bottom-up is the layout every printer driver supports.
fn to_dib(img: &image::RgbImage) -> (Vec<u8>, BITMAPINFO) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let stride = (w * 3).div_ceil(4) * 4;
    let mut bits = vec![0u8; stride * h];
    for (y, row) in img.rows().enumerate() {
        let line = &mut bits[(h - 1 - y) * stride..][..w * 3];
        for (dst, px) in line.chunks_exact_mut(3).zip(row) {
            dst.copy_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: h as i32, // positive = bottom-up
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    (bits, info)
}

fn load_pdf(path: &Path) -> windows::core::Result<PdfDocument> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    PdfDocument::LoadFromFileAsync(&file)?.join()
}

/// Render one PDF page to a PNG of the given size.
fn render_png(doc: &PdfDocument, index: u32, width: u32, height: u32) -> windows::core::Result<Vec<u8>> {
    let page = doc.GetPage(index)?;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    options.SetDestinationHeight(height)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
    let len = u32::try_from(stream.Size()?).unwrap_or(u32::MAX);
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(len)?.join()?;
    let mut png = vec![0u8; len as usize];
    reader.ReadBytes(&mut png)?;
    Ok(png)
}

fn last_error() -> std::io::Error {
    std::io::Error::last_os_error()
}

impl Printer {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The sheet size in millimetres, in the chosen orientation.
    pub fn paper_mm(&self) -> (f32, f32) {
        let mm = |px: i32, dpi: i32| px as f32 / dpi as f32 * 25.4;
        (mm(self.paper.0, self.dpi.0), mm(self.paper.1, self.dpi.1))
    }

    /// Print the pages of `job` from the PDF at `pdf`. `output` prints to a file instead
    /// (only for print-to-file printers such as "Microsoft Print to PDF").
    /// Returns the number of pages sent. Blocks: run it on a background thread.
    pub fn print_pdf(&self, job: &PrintJob, pdf: &Path, title: &str, output: Option<&Path>) -> Result<usize, String> {
        let _winrt = WinRtGuard::init()?;
        let doc = load_pdf(pdf).map_err(|e| format!("Could not read the document to print: {}", e.message()))?;
        let count = doc.PageCount().map_err(|e| e.message())?;
        let pages = job.pages(count);
        if pages.is_empty() {
            return Err(format!(
                "Nothing to print: the document has {count} page{}.",
                if count == 1 { "" } else { "s" }
            ));
        }

        let name = wide(title);
        let out = output.map(|p| wide(&p.to_string_lossy()));
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: PCWSTR(name.as_ptr()),
            lpszOutput: out.as_ref().map_or(PCWSTR::null(), |o| PCWSTR(o.as_ptr())),
            ..Default::default()
        };
        // SAFETY: `info` and the strings it points to outlive the call.
        if unsafe { StartDocW(self.dc, &info) } <= 0 {
            let err = last_error();
            return Err(if err.raw_os_error() == Some(ERROR_CANCELLED) {
                "Printing was cancelled.".to_owned()
            } else {
                format!("The printer “{}” did not accept the job: {err}", self.name)
            });
        }
        for &page in &pages {
            if let Err(e) = self.print_page(&doc, page - 1) {
                // SAFETY: a document was started above.
                unsafe { AbortDoc(self.dc) };
                return Err(e);
            }
        }
        // SAFETY: a document was started above.
        if unsafe { EndDoc(self.dc) } <= 0 {
            return Err(format!("Printing failed: {}", last_error()));
        }
        Ok(pages.len())
    }

    fn print_page(&self, doc: &PdfDocument, index: u32) -> Result<(), String> {
        let failed = |what: &str, detail: String| format!("Could not print page {}: {what} ({detail})", index + 1);
        let size = doc.GetPage(index).and_then(|p| p.Size()).map_err(|e| failed("reading it", e.message()))?;
        // PDF page sizes are in DIPs (1/96 inch).
        let at = place((f64::from(size.Width) / 96.0, f64::from(size.Height) / 96.0), self.dpi, self.paper, self.offset);
        let png = render_png(doc, index, at.render_width, at.render_height).map_err(|e| failed("rendering", e.message()))?;
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map_err(|e| failed("decoding", e.to_string()))?
            .to_rgb8();
        let (bits, info) = to_dib(&img);

        // SAFETY: valid DC; `bits` matches `info` (size, format) and outlives the call.
        unsafe {
            if StartPage(self.dc) <= 0 {
                return Err(failed("starting the page", last_error().to_string()));
            }
            SetStretchBltMode(self.dc, HALFTONE);
            let _ = SetBrushOrgEx(self.dc, 0, 0, None);
            let lines = StretchDIBits(
                self.dc,
                at.x,
                at.y,
                at.width,
                at.height,
                0,
                0,
                img.width() as i32,
                img.height() as i32,
                Some(bits.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            if lines <= 0 {
                return Err(failed("sending it to the printer", last_error().to_string()));
            }
            if EndPage(self.dc) <= 0 {
                return Err(failed("finishing the page", last_error().to_string()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges() {
        assert_eq!(pages_to_print(None, 3), vec![1, 2, 3]);
        assert_eq!(pages_to_print(None, 0), Vec::<u32>::new());
        assert_eq!(pages_to_print(Some(&[(2, 3)]), 5), vec![2, 3]);
        assert_eq!(pages_to_print(Some(&[(1, 1), (3, 4)]), 5), vec![1, 3, 4]);
        assert_eq!(pages_to_print(Some(&[(4, 2)]), 5), vec![2, 3, 4], "reversed range");
        assert_eq!(pages_to_print(Some(&[(2, 9999)]), 3), vec![2, 3], "clamped to the document");
        assert_eq!(pages_to_print(Some(&[(7, 9)]), 3), Vec::<u32>::new());
        assert_eq!(pages_to_print(Some(&[(0, 1)]), 3), vec![1], "page 0 doesn't exist");
    }

    #[test]
    fn placement_fills_matching_paper() {
        // A4 PDF on A4 paper at 600 dpi, 0.25" unprintable margin.
        let a4 = (210.0 / 25.4, 297.0 / 25.4);
        let at = place(a4, (600, 600), (4961, 7016), (150, 150));
        assert_eq!((at.width, at.height), (4961, 7016));
        assert_eq!((at.x, at.y), (-150, -150), "drawn from the sheet's corner");
        assert_eq!((at.render_width, at.render_height), (2480, 3508), "rendered at 300 dpi");
    }

    #[test]
    fn placement_shrinks_and_centres_on_smaller_paper() {
        // A4 PDF on US Letter at 300 dpi: height is the same-ish, width must shrink.
        let a4 = (210.0 / 25.4, 297.0 / 25.4);
        let at = place(a4, (300, 300), (2550, 3300), (0, 0));
        assert!(at.width <= 2550 && at.height <= 3300, "{at:?}");
        assert_eq!(at.height, 3300, "limited by height");
        assert!(at.x > 0 && at.y == 0, "centred horizontally: {at:?}");
        assert!((f64::from(at.width) / f64::from(at.height) - 210.0 / 297.0).abs() < 0.001);
    }

    #[test]
    fn low_resolution_printers_render_at_their_own_resolution() {
        let at = place((8.0, 10.0), (150, 150), (1200, 1500), (0, 0));
        assert_eq!((at.render_width, at.render_height), (1200, 1500));
    }

    #[test]
    fn paper_labels() {
        assert_eq!(paper_label((210.0, 297.0)), "A4");
        assert_eq!(paper_label((209.9, 296.9)), "A4", "rounding from device pixels");
        assert_eq!(paper_label((297.0, 210.0)), "A4 landscape");
        assert_eq!(paper_label((215.9, 279.4)), "US Letter");
        assert_eq!(paper_label((200.0, 300.0)), "200 × 300 mm");
    }

    #[test]
    fn dib_is_bottom_up_bgr_with_padded_rows() {
        let img = image::RgbImage::from_fn(2, 2, |x, y| image::Rgb([x as u8 * 10 + y as u8, 100, 200]));
        let (bits, info) = to_dib(&img);
        // 2 px * 3 bytes = 6, padded to 8 per row.
        assert_eq!(bits.len(), 16);
        assert_eq!(info.bmiHeader.biHeight, 2, "positive height = bottom-up");
        assert_eq!(info.bmiHeader.biBitCount, 24);
        // First stored row is the image's bottom row (y = 1): pixels (0,1) and (1,1).
        assert_eq!(&bits[0..8], &[200, 100, 1, 200, 100, 11, 0, 0]);
        assert_eq!(&bits[8..16], &[200, 100, 0, 200, 100, 10, 0, 0]);
    }

    #[test]
    fn open_rejects_truncated_devmode() {
        let job = PrintJob { device: wide("Printer"), devmode: vec![0u64; 2], ranges: None };
        assert!(job.open().is_err());

        let mut dm_words = vec![0u64; size_of::<DEVMODEW>().div_ceil(8)];
        // SAFETY: `dm_words` is zeroed, aligned, and holds a full `DEVMODEW`.
        unsafe {
            let dm = &mut *dm_words.as_mut_ptr().cast::<DEVMODEW>();
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            dm.dmDriverExtra = 1024;
        }
        let job = PrintJob { device: wide("Printer"), devmode: dm_words, ranges: None };
        assert!(job.open().is_err());
    }

    /// Lays out a document for the default printer and renders preview images of its pages.
    #[test]
    #[ignore = "needs Edge/Chrome and a default printer"]
    fn renders_preview_pages() {
        let browser = crate::pdf::find_browser().expect("no Chromium-based browser");
        let printer = default_printer().expect("a default printer").open().unwrap();
        let (w, h) = printer.paper_mm();
        let html = crate::export::standalone_html(
            &format!("# Preview\n\n{}", "Words. ".repeat(900)),
            &crate::export::PageOptions {
                title: "Preview",
                base_url: None,
                auto_print_nonce: None,
                page_size: Some(&format!("{w:.1}mm {h:.1}mm")),
            },
        );
        let pdf = std::env::temp_dir().join(format!("dotmdpad-preview-test-{}.pdf", std::process::id()));
        crate::pdf::html_to_pdf(&browser, &html, &pdf).unwrap();
        let mut pages = Vec::new();
        render_pdf_pages(&pdf, 1.0, |index, count, img| {
            pages.push((index, count, img.dimensions()));
            true
        })
        .unwrap();
        let _ = std::fs::remove_file(&pdf);
        eprintln!("{} on {}: {pages:?}", paper_label((w, h)), printer.name());
        assert!(pages.len() >= 2, "{pages:?}");
        // At 1 px per DIP a page is its size in inches × 96.
        let (pw, ph) = pages[0].2;
        assert!((f64::from(pw) - f64::from(w) / 25.4 * 96.0).abs() < 3.0, "width {pw}");
        assert!((f64::from(ph) - f64::from(h) / 25.4 * 96.0).abs() < 3.0, "height {ph}");
    }

    /// Prints a real document to "Microsoft Print to PDF" (writing to a file, no dialog).
    /// Run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs Edge/Chrome and the Microsoft Print to PDF printer"]
    fn prints_to_microsoft_print_to_pdf() {
        let browser = crate::pdf::find_browser().expect("no Chromium-based browser");
        let job = PrintJob::for_printer("Microsoft Print to PDF");
        let printer = job.open().expect("Microsoft Print to PDF is installed");
        let (w, h) = printer.paper_mm();
        assert!(w > 100.0 && h > 100.0, "{w} x {h}");
        let text = format!("# Print test\n\n{}\n\n| a | b |\n|---|---|\n| 1 | 2 |\n", "Some text. ".repeat(600));
        let html = crate::export::standalone_html(
            &text,
            &crate::export::PageOptions {
                title: "Print test",
                base_url: None,
                auto_print_nonce: None,
                page_size: Some(&format!("{w:.1}mm {h:.1}mm")),
            },
        );
        let dir = std::env::temp_dir().join(format!("dotmdpad-print-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pdf, out) = (dir.join("in.pdf"), dir.join("printed.pdf"));
        crate::pdf::html_to_pdf(&browser, &html, &pdf).unwrap();
        let pages = printer.print_pdf(&job, &pdf, "Print test", Some(&out)).unwrap();
        assert!(pages >= 2, "the long text spans several pages, got {pages}");
        // The spooler writes the file asynchronously.
        let start = std::time::Instant::now();
        while std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) == 0 && start.elapsed().as_secs() < 30 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        let bytes = std::fs::read(&out).expect("printed file");
        assert!(bytes.starts_with(b"%PDF"), "not a PDF");
        eprintln!("printed {pages} pages to {} ({} bytes)", out.display(), bytes.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
