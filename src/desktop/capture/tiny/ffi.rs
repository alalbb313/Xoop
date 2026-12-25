//! Fixed-width C ABI from vendor/lw-ppocr/include/lw_infer.h (1.3.0).
use anyhow::{Context, Result, ensure};
use std::ffi::{CString, c_char, c_void};
use std::ptr::NonNull;

#[derive(Default)]
#[repr(C)]
struct Options {
    size: u32,
    classify: u32,
    threshold: f32,
    workers: u32,
    max_crop: u64,
    detector: Detector,
    classifier: [u64; 5],
    recognizer: Recognizer,
}
#[repr(C)]
#[derive(Default)]
struct Detector {
    size: u32,
    limit: u32,
    candidates: u32,
    dilate: u32,
    bitmap_threshold: f32,
    box_threshold: f32,
    unclip: f32,
    reserved: u32,
    limits: [u64; 4],
}
#[repr(C)]
#[derive(Default)]
struct Recognizer {
    size: u32,
    width: u32,
    reserved: u64,
    limits: [u64; 4],
}
#[repr(C)]
#[derive(Default)]
struct Info {
    size: u32,
    classify: u32,
    lines: u32,
    workers: u32,
    bytes: u64,
    per_line: u64,
    max_crop: u64,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Line {
    points: [[f32; 2]; 4],
    detection: f32,
    reserved: u32,
    score: f32,
    classification: f32,
    label: u32,
    rotation: u32,
    count: u32,
    reserved2: u32,
    offset: u64,
    length: u64,
}
#[repr(C)]
#[derive(Default)]
struct Output {
    size: u32,
    count: u32,
    required: u32,
    detected: u32,
    width: u32,
    height: u32,
    reserved: [u32; 2],
    bytes: u64,
}
const _: () = {
    assert!(size_of::<Options>() == 176);
    assert!(size_of::<Line>() == 80);
    assert!(size_of::<Info>() == 40);
    assert!(size_of::<Output>() == 40);
};
unsafe extern "C" {
    fn lw_ocr_options_init(options: *mut Options);
    fn lw_ocr_create(
        det: *const c_char,
        cls: *const c_char,
        rec: *const c_char,
        keys: *const c_char,
        options: *const Options,
        out: *mut *mut c_void,
        error: *mut c_void,
    ) -> i32;
    fn lw_ocr_free(handle: *mut c_void);
    fn lw_ocr_info_init(info: *mut Info);
    fn lw_ocr_get_info(handle: *const c_void, info: *mut Info) -> i32;
    fn lw_ocr_result_init(out: *mut Output);
    fn lw_ocr_run_bgr_u8(
        handle: *mut c_void,
        source: *const u8,
        bytes: u64,
        w: u32,
        h: u32,
        stride: u32,
        lines: *mut Line,
        capacity: u32,
        text: *mut u8,
        text_capacity: u64,
        result: *mut Output,
        error: *mut c_void,
    ) -> i32;
}

struct Handle(NonNull<c_void>);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { lw_ocr_free(self.0.as_ptr()) }
    }
}
pub(super) struct Engine {
    handle: Handle,
    lines: Vec<Line>,
    text: Vec<u8>,
}
impl Engine {
    pub fn new(models: &super::models::Verified) -> Result<Self> {
        // The caller holds read-only handles for the verified files while
        // the native runtime opens the same paths.
        let path = |name: &str| -> Result<CString> {
            let file = models.dir.join(name);
            #[cfg(unix)]
            let bytes = std::os::unix::ffi::OsStrExt::as_bytes(file.as_os_str());
            #[cfg(windows)]
            let bytes = file.to_str().context("OCR model path")?.as_bytes();
            Ok(CString::new(bytes)?)
        };
        let paths = [
            path("det.lwm")?,
            path("cls.lwm")?,
            path("rec.lwm")?,
            path("ppocr_keys.txt")?,
        ];
        let mut options = Options::default();
        let mut info = Info::default();
        let mut raw = std::ptr::null_mut();
        // SAFETY: all paths are NUL-terminated, live through create, and
        // all structs use the pinned C layout. Error details are optional.
        let handle = unsafe {
            lw_ocr_options_init(&mut options);
            ensure!(options.size as usize == size_of::<Options>());
            // Zero lets the engine size its worker pool for the machine.
            options.workers = 0;
            options.threshold = 0.7;
            options.detector.limit = 1536;
            options.recognizer.width = 3200;
            let [det, cls, rec, keys] = &paths;
            ensure!(
                lw_ocr_create(
                    det.as_ptr(),
                    cls.as_ptr(),
                    rec.as_ptr(),
                    keys.as_ptr(),
                    &options,
                    &mut raw,
                    std::ptr::null_mut()
                ) == 0,
                "PP-OCR initialization"
            );
            let handle = Handle(NonNull::new(raw).context("OCR handle")?);
            lw_ocr_info_init(&mut info);
            ensure!(lw_ocr_get_info(raw, &mut info) == 0);
            handle
        };
        ensure!((1..=8192).contains(&info.lines) && (1..=16_777_216).contains(&info.bytes));
        Ok(Self {
            handle,
            lines: vec![Line::default(); info.lines as usize],
            text: vec![0; info.bytes as usize],
        })
    }
    pub fn run(
        &mut self,
        bgr: &[u8],
        w: u32,
        h: u32,
        mut accept: impl FnMut(&str, f32, [[f32; 2]; 4]),
    ) -> Result<()> {
        let stride = w.checked_mul(3).context("OCR stride")?;
        ensure!(w > 0 && h > 0 && bgr.len() as u64 == u64::from(stride) * u64::from(h));
        let mut retried = false;
        let output = loop {
            let mut output = Output::default();
            // SAFETY: exclusive handle, fixed allocations for the entire call,
            // checked pitch. Reacquire both buffer pointers on every attempt.
            let status = unsafe {
                lw_ocr_result_init(&mut output);
                lw_ocr_run_bgr_u8(
                    self.handle.0.as_ptr(),
                    bgr.as_ptr(),
                    bgr.len() as u64,
                    w,
                    h,
                    stride,
                    self.lines.as_mut_ptr(),
                    self.lines.len() as u32,
                    self.text.as_mut_ptr(),
                    self.text.len() as u64,
                    &mut output,
                    std::ptr::null_mut(),
                )
            };
            ensure!(status == 0, "PP-OCR inference {status}");
            if output.required as usize <= self.lines.len()
                && output.bytes <= self.text.len() as u64
            {
                break output;
            }
            ensure!(
                !retried && output.required <= 8192 && output.bytes <= 16_777_216,
                "PP-OCR output capacity"
            );
            self.lines.resize(
                self.lines.len().max(output.required as usize),
                Line::default(),
            );
            self.text
                .resize(self.text.len().max(output.bytes as usize), 0);
            retried = true;
        };
        for line in self
            .lines
            .get(..output.count as usize)
            .context("OCR lines")?
        {
            let end = line.offset.checked_add(line.length).context("OCR length")?;
            ensure!(end <= output.bytes);
            let text = std::str::from_utf8(&self.text[line.offset as usize..end as usize])?;
            accept(text.trim(), line.score, line.points);
        }
        Ok(())
    }
}
