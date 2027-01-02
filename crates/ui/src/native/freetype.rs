//! FreeType vector text via `dlopen` / `LoadLibrary`. No new Rust crates.
//!
//! The loader looks for a system UI sans (Noto Sans, DejaVu, Segoe UI) and
//! rasterizes grayscale coverage at the requested physical pixel size.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::{Mutex, OnceLock};

use super::font::GlyphBitmap;

const FT_LOAD_RENDER: i32 = 1 << 2;
const FT_PIXEL_MODE_MONO: u8 = 1;
const FT_PIXEL_MODE_GRAY: u8 = 2;

type FtError = c_int;
type FtLibrary = *mut c_void;
type FtFace = *mut FtFaceRec;
type FtGlyphSlot = *mut FtGlyphSlotRec;

#[repr(C)]
struct FtGeneric {
    data: *mut c_void,
    finalizer: *mut c_void,
}

#[repr(C)]
struct FtBBox {
    x_min: c_long,
    y_min: c_long,
    x_max: c_long,
    y_max: c_long,
}

#[repr(C)]
struct FtVector {
    x: c_long,
    y: c_long,
}

#[repr(C)]
struct FtBitmap {
    rows: c_uint,
    width: c_uint,
    pitch: c_int,
    buffer: *mut u8,
    num_grays: u16,
    pixel_mode: u8,
    palette_mode: u8,
    palette: *mut c_void,
}

#[repr(C)]
struct FtGlyphMetrics {
    width: c_long,
    height: c_long,
    hori_bearing_x: c_long,
    hori_bearing_y: c_long,
    hori_advance: c_long,
    vert_bearing_x: c_long,
    vert_bearing_y: c_long,
    vert_advance: c_long,
}

#[repr(C)]
struct FtGlyphSlotRec {
    library: FtLibrary,
    face: FtFace,
    next: FtGlyphSlot,
    glyph_index: c_uint,
    generic: FtGeneric,
    metrics: FtGlyphMetrics,
    linear_hori_advance: c_long,
    linear_vert_advance: c_long,
    advance: FtVector,
    format: c_uint,
    bitmap: FtBitmap,
    bitmap_left: c_int,
    bitmap_top: c_int,
}

#[repr(C)]
struct FtFaceRec {
    num_faces: c_long,
    face_index: c_long,
    face_flags: c_long,
    style_flags: c_long,
    num_glyphs: c_long,
    family_name: *mut c_char,
    style_name: *mut c_char,
    num_fixed_sizes: c_int,
    available_sizes: *mut c_void,
    num_charmaps: c_int,
    charmaps: *mut c_void,
    generic: FtGeneric,
    bbox: FtBBox,
    units_per_em: u16,
    ascender: i16,
    descender: i16,
    height: i16,
    max_advance_width: i16,
    max_advance_height: i16,
    underline_position: i16,
    underline_thickness: i16,
    glyph: FtGlyphSlot,
}

struct Api {
    _library: Lib,
    init: unsafe extern "C" fn(*mut FtLibrary) -> FtError,
    done: unsafe extern "C" fn(FtLibrary) -> FtError,
    new_face: unsafe extern "C" fn(FtLibrary, *const c_char, c_long, *mut FtFace) -> FtError,
    done_face: unsafe extern "C" fn(FtFace) -> FtError,
    set_pixel_sizes: unsafe extern "C" fn(FtFace, c_uint, c_uint) -> FtError,
    load_char: unsafe extern "C" fn(FtFace, c_ulong, i32) -> FtError,
    get_char_index: unsafe extern "C" fn(FtFace, c_ulong) -> c_uint,
}

struct Engine {
    api: Api,
    library: FtLibrary,
    sans: FtFace,
    sans_bold: FtFace,
    mono: FtFace,
    cache: HashMap<(u32, i32, bool, bool), GlyphBitmap>,
}

unsafe impl Send for Engine {}

static ENGINE: OnceLock<Option<Mutex<Engine>>> = OnceLock::new();

#[allow(dead_code)]
pub(crate) fn available() -> bool {
    engine().is_some()
}

pub(crate) fn raster(ch: char, px: i32, mono: bool) -> Option<GlyphBitmap> {
    raster_weight(ch, px, mono, false)
}

pub(crate) fn raster_weight(ch: char, px: i32, mono: bool, bold: bool) -> Option<GlyphBitmap> {
    let mutex = engine()?;
    let mut engine = mutex.lock().ok()?;
    let key = (ch as u32, px, mono, bold);
    if let Some(hit) = engine.cache.get(&key) {
        return Some(hit.clone());
    }
    let glyph = engine.raster_uncached(ch, px, mono, bold)?;
    engine.cache.insert(key, glyph.clone());
    Some(glyph)
}

fn engine() -> Option<&'static Mutex<Engine>> {
    ENGINE.get_or_init(Engine::load).as_ref()
}

impl Engine {
    fn load() -> Option<Mutex<Self>> {
        let api = Api::load()?;
        let mut library = std::ptr::null_mut();
        // SAFETY: FT_Init_FreeType writes a library handle on success.
        if unsafe { (api.init)(&mut library) } != 0 || library.is_null() {
            return None;
        }
        let sans = open_face(&api, library, SANS_CANDIDATES)?;
        let sans_bold = open_face(&api, library, SANS_BOLD_CANDIDATES).unwrap_or(sans);
        let mono = open_face(&api, library, MONO_CANDIDATES).unwrap_or(sans);
        liucast_log::info!("ui::freetype", "FreeType faces loaded");
        Some(Mutex::new(Self {
            api,
            library,
            sans,
            sans_bold,
            mono,
            cache: HashMap::new(),
        }))
    }

    fn raster_uncached(
        &mut self,
        ch: char,
        px: i32,
        mono: bool,
        bold: bool,
    ) -> Option<GlyphBitmap> {
        let face = if mono {
            self.mono
        } else if bold {
            self.sans_bold
        } else {
            self.sans
        };
        if face.is_null() {
            return None;
        }
        let px = px.max(8) as c_uint;
        // SAFETY: face belongs to this engine and stays alive until Drop.
        unsafe {
            if (self.api.set_pixel_sizes)(face, 0, px) != 0 {
                return None;
            }
            let code = ch as c_ulong;
            if ch != ' ' && (self.api.get_char_index)(face, code) == 0 {
                return None;
            }
            if (self.api.load_char)(face, code, FT_LOAD_RENDER) != 0 {
                return None;
            }
            let slot = (*face).glyph;
            if slot.is_null() {
                return None;
            }
            Some(compose_slot(&*slot, px as i32, mono))
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: faces and library were created by this engine.
        unsafe {
            if !self.sans.is_null() {
                (self.api.done_face)(self.sans);
            }
            if !self.sans_bold.is_null() && self.sans_bold != self.sans {
                (self.api.done_face)(self.sans_bold);
            }
            if !self.mono.is_null() && self.mono != self.sans && self.mono != self.sans_bold {
                (self.api.done_face)(self.mono);
            }
            if !self.library.is_null() {
                (self.api.done)(self.library);
            }
        }
    }
}

fn ft_long_to_i32(value: c_long) -> i32 {
    #[cfg(windows)]
    {
        value
    }
    #[cfg(not(windows))]
    {
        i32::try_from(value).unwrap_or(i32::MAX)
    }
}

fn compose_slot(slot: &FtGlyphSlotRec, px: i32, mono: bool) -> GlyphBitmap {
    let advance_px = ft_long_to_i32(((slot.advance.x + 32) >> 6).max(1));
    let height = px + 4;
    let bitmap_w = slot.bitmap.width as i32;
    let bitmap_h = slot.bitmap.rows as i32;
    let ink_w = if mono {
        advance_px.max(bitmap_w + slot.bitmap_left.max(0) + 1)
    } else {
        advance_px.max(bitmap_w + slot.bitmap_left.max(0))
    };
    let width = ink_w.max(1);
    let mut coverage = vec![0_u8; (width * height) as usize];
    if slot.bitmap.buffer.is_null() || bitmap_w <= 0 || bitmap_h <= 0 {
        return GlyphBitmap {
            width,
            height,
            advance: width,
            coverage,
        };
    }
    let baseline = px;
    let origin_x = if mono {
        ((width - bitmap_w) / 2).max(0)
    } else {
        slot.bitmap_left.max(0)
    };
    let origin_y = baseline - slot.bitmap_top;
    let pitch = slot.bitmap.pitch;
    for row in 0..bitmap_h {
        let dest_y = origin_y + row;
        if dest_y < 0 || dest_y >= height {
            continue;
        }
        for col in 0..bitmap_w {
            let dest_x = origin_x + col;
            if dest_x < 0 || dest_x >= width {
                continue;
            }
            let sample = sample_bitmap(&slot.bitmap, pitch, col, row);
            coverage[(dest_y * width + dest_x) as usize] = sample;
        }
    }
    GlyphBitmap {
        width,
        height,
        advance: if mono { width } else { advance_px.max(width) },
        coverage,
    }
}

fn sample_bitmap(bitmap: &FtBitmap, pitch: i32, col: i32, row: i32) -> u8 {
    let pitch_abs = pitch.unsigned_abs() as usize;
    let row_ptr = if pitch >= 0 {
        row as usize * pitch_abs
    } else {
        (bitmap.rows as usize - 1 - row as usize) * pitch_abs
    };
    // SAFETY: FreeType owns the buffer for the lifetime of the loaded slot.
    unsafe {
        match bitmap.pixel_mode {
            FT_PIXEL_MODE_GRAY => *bitmap.buffer.add(row_ptr + col as usize),
            FT_PIXEL_MODE_MONO => {
                let byte = *bitmap.buffer.add(row_ptr + (col as usize / 8));
                if byte & (0x80 >> (col as usize % 8)) != 0 {
                    255
                } else {
                    0
                }
            }
            _ => 0,
        }
    }
}

fn open_face(api: &Api, library: FtLibrary, candidates: &[&str]) -> Option<FtFace> {
    for path in candidates {
        if !std::path::Path::new(path).is_file() {
            continue;
        }
        let Ok(c_path) = std::ffi::CString::new(*path) else {
            continue;
        };
        let mut face = std::ptr::null_mut();
        // SAFETY: path is a live font file; FreeType copies the needed tables.
        let error = unsafe { (api.new_face)(library, c_path.as_ptr(), 0, &mut face) };
        if error == 0 && !face.is_null() {
            liucast_log::debug!("ui::freetype", "loaded face {path}");
            return Some(face);
        }
    }
    None
}

const SANS_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
    "C:\\Windows\\Fonts\\arial.ttf",
];

const SANS_BOLD_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "C:\\Windows\\Fonts\\segoeuib.ttf",
    "C:\\Windows\\Fonts\\arialbd.ttf",
];

const MONO_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "C:\\Windows\\Fonts\\consola.ttf",
    "C:\\Windows\\Fonts\\cour.ttf",
];

impl Api {
    fn load() -> Option<Self> {
        let library = Lib::open()?;
        Some(Self {
            init: library.symbol(c"FT_Init_FreeType")?,
            done: library.symbol(c"FT_Done_FreeType")?,
            new_face: library.symbol(c"FT_New_Face")?,
            done_face: library.symbol(c"FT_Done_Face")?,
            set_pixel_sizes: library.symbol(c"FT_Set_Pixel_Sizes")?,
            load_char: library.symbol(c"FT_Load_Char")?,
            get_char_index: library.symbol(c"FT_Get_Char_Index")?,
            _library: library,
        })
    }
}

struct Lib(*mut c_void);

impl Lib {
    fn open() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            for name in [c"libfreetype.so.6", c"libfreetype.so"] {
                let handle = unsafe { dlopen(name.as_ptr(), 1) };
                if !handle.is_null() {
                    return Some(Self(handle));
                }
            }
            liucast_log::warn!("ui::freetype", "libfreetype.so.6 unavailable");
            None
        }
        #[cfg(target_os = "windows")]
        {
            let handle = unsafe { LoadLibraryW(wide("freetype.dll").as_ptr()) };
            if handle.is_null() {
                liucast_log::warn!("ui::freetype", "freetype.dll unavailable");
                None
            } else {
                Some(Self(handle))
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            None
        }
    }

    fn symbol<T: Copy>(&self, name: &std::ffi::CStr) -> Option<T> {
        #[cfg(target_os = "linux")]
        let pointer = unsafe { dlsym(self.0, name.as_ptr()) };
        #[cfg(target_os = "windows")]
        let pointer = unsafe { GetProcAddress(self.0, name.as_ptr()) };
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let pointer = std::ptr::null_mut();
        if pointer.is_null() {
            liucast_log::warn!(
                "ui::freetype",
                "missing FreeType symbol {}",
                name.to_string_lossy()
            );
            return None;
        }
        debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        Some(unsafe { std::mem::transmute_copy(&pointer) })
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            let _ = dlclose(self.0);
        }
        #[cfg(target_os = "windows")]
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

#[cfg(target_os = "linux")]
#[cfg_attr(not(target_env = "musl"), link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> c_int;
}

#[cfg(target_os = "windows")]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freetype_raster_covers_ascii_and_spanish_when_the_library_loads() {
        if !available() {
            return;
        }
        let a = raster('A', 16, false).expect("FreeType A");
        assert!(a.coverage.iter().any(|value| *value > 0));
        assert!(a.advance >= 4);
        let a_acute = raster('á', 16, false).expect("FreeType á");
        assert!(a_acute.coverage.iter().any(|value| *value > 0));
        let n_tilde = raster('ñ', 14, false).expect("FreeType ñ");
        assert!(n_tilde.coverage.iter().any(|value| *value > 0));
        let gray = a.coverage.iter().any(|value| *value > 0 && *value < 255);
        assert!(gray || a.coverage.contains(&255));
    }
}
