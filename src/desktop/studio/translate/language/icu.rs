//! Use the stable ICU C ABI when the runtime is present without uconv.
use anyhow::{Result, ensure};
use libloading::Library;
use std::{ffi::c_void, ptr, sync::OnceLock};

type Open = unsafe extern "C" fn(
    *const u16,
    i32,
    i32,
    *const u16,
    i32,
    *mut c_void,
    *mut i32,
) -> *mut c_void;
type Apply = unsafe extern "C" fn(*const c_void, *mut u16, *mut i32, i32, i32, *mut i32, *mut i32);
type Close = unsafe extern "C" fn(*mut c_void);

struct Icu {
    _library: Library,
    open: Open,
    apply: Apply,
    close: Close,
}

impl Icu {
    fn load() -> Option<Self> {
        // Most Linux builds version both the soname and the symbols. Also
        // support distributions that disable ICU symbol renaming.
        for major in (60..=85).rev() {
            // SAFETY: load the system ICU library by soname, with symbol
            // signatures from unicode/utrans.h. Keep it alive for all calls.
            unsafe {
                let Ok(library) = Library::new(format!("libicui18n.so.{major}")) else {
                    continue;
                };
                for suffix in [format!("_{major}"), String::new()] {
                    if let (Ok(open), Ok(apply), Ok(close)) = (
                        library
                            .get::<Open>(format!("utrans_openU{suffix}").as_bytes())
                            .map(|f| *f),
                        library
                            .get::<Apply>(format!("utrans_transUChars{suffix}").as_bytes())
                            .map(|f| *f),
                        library
                            .get::<Close>(format!("utrans_close{suffix}").as_bytes())
                            .map(|f| *f),
                    ) {
                        return Some(Self {
                            open,
                            apply,
                            close,
                            _library: library,
                        });
                    }
                }
            }
        }
        None
    }
}

pub(super) fn convert(text: &str, transform: &str) -> Result<String> {
    static ICU: OnceLock<Option<Icu>> = OnceLock::new();
    let icu = ICU
        .get_or_init(Icu::load)
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("ICU"))?;
    let id: Vec<u16> = transform.encode_utf16().collect();
    let mut buffer: Vec<u16> = text.encode_utf16().collect();
    let mut len = i32::try_from(buffer.len())?;
    let mut limit = len;
    let capacity = i32::try_from(buffer.len().saturating_mul(2).saturating_add(8))?;
    buffer.resize(capacity as usize, 0);
    let mut status = 0;
    // SAFETY: lengths are in UTF-16 code units. The per-call handle is
    // closed even if transliteration reports an error. Warnings are negative.
    unsafe {
        let handle = (icu.open)(
            id.as_ptr(),
            i32::try_from(id.len())?,
            0,
            ptr::null(),
            0,
            ptr::null_mut(),
            &mut status,
        );
        ensure!(!handle.is_null());
        if status <= 0 {
            (icu.apply)(
                handle,
                buffer.as_mut_ptr(),
                &mut len,
                capacity,
                0,
                &mut limit,
                &mut status,
            );
        }
        (icu.close)(handle);
    }
    ensure!(status <= 0 && (0..=capacity).contains(&len));
    Ok(String::from_utf16(&buffer[..len as usize])?)
}

#[cfg(test)]
#[test]
#[ignore = "Requires system ICU with the Chinese transliteration data"]
fn preserves_lines_and_surrogate_pairs() {
    let result = convert("软件🎥\n截图", "Simplified-Traditional").unwrap();
    assert_eq!(result, "軟件🎥\n截圖");
    assert_eq!(
        convert(&result, "Traditional-Simplified").unwrap(),
        "软件🎥\n截图"
    );
}
