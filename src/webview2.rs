//! Windows builds with the GNU toolchain only: Microsoft's loader for the web
//! view comes as a DLL. So that one file is enough, the program carries it,
//! writes it into the data folder and forwards the calls.
use std::{ffi::c_void, fs, os::windows::ffi::OsStrExt, sync::OnceLock};

const DLL: &[u8] = include_bytes!(env!("WEBVIEW2_LOADER"));
const FAILED: i32 = 0x8000_4005_u32 as i32;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

fn find(name: &str) -> Option<*mut c_void> {
    static MODULE: OnceLock<usize> = OnceLock::new();
    let module = *MODULE.get_or_init(|| {
        let load = || -> std::io::Result<usize> {
            let path = std::env::current_dir()?
                .join("webview")
                .join("WebView2Loader.dll");
            if fs::read(&path).map_or(true, |old| old != DLL) {
                fs::create_dir_all("webview")?;
                fs::write(&path, DLL)?;
            }
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: the path is a valid string that ends with 0.
            Ok(unsafe { LoadLibraryW(wide.as_ptr()) } as usize)
        };
        load().unwrap_or(0)
    });
    if module == 0 {
        return None;
    }
    let name = format!("{name}\0");
    // SAFETY: the module is loaded and the name ends with 0.
    let f = unsafe { GetProcAddress(module as *mut c_void, name.as_ptr()) };
    (!f.is_null()).then_some(f)
}

macro_rules! forward {
    ($($name:ident $imp:ident ($($arg:ident),*);)*) => {$(
        /// # Safety
        /// Same as the function of the DLL.
        #[no_mangle]
        pub unsafe extern "system" fn $name($($arg: *mut c_void),*) -> i32 {
            type F = unsafe extern "system" fn($(forward!(@ $arg)),*) -> i32;
            match find(stringify!($name)) {
                Some(f) => std::mem::transmute::<*mut c_void, F>(f)($($arg),*),
                None => FAILED,
            }
        }
        /// Where callers look up the address of an imported function.
        #[no_mangle]
        pub static $imp: unsafe extern "system" fn($(forward!(@ $arg)),*) -> i32 = $name;
    )*};
    (@ $arg:ident) => { *mut c_void };
}
#[allow(non_snake_case, non_upper_case_globals)]
mod calls {
    use super::*;
    forward! {
        CompareBrowserVersions __imp_CompareBrowserVersions (a, b, c);
        CreateCoreWebView2Environment __imp_CreateCoreWebView2Environment (a);
        CreateCoreWebView2EnvironmentWithOptions __imp_CreateCoreWebView2EnvironmentWithOptions (a, b, c, d);
        GetAvailableCoreWebView2BrowserVersionString __imp_GetAvailableCoreWebView2BrowserVersionString (a, b);
        GetAvailableCoreWebView2BrowserVersionStringWithOptions __imp_GetAvailableCoreWebView2BrowserVersionStringWithOptions (a, b, c);
    }
}
