//! Windows builds with the GNU toolchain only: Microsoft's loader for the web
//! view is linked in, like MSVC builds do it. It was made for Microsoft's C++
//! runtime. The few parts of that runtime it needs are in here.
use std::{
    alloc::{alloc, dealloc, Layout},
    ffi::c_void,
    sync::{
        atomic::{AtomicU64, Ordering},
        Condvar, Mutex,
    },
};

/// Every block starts with its size, because `delete` does not get it.
const HEAD: usize = 16;
fn layout(size: usize) -> Option<Layout> {
    Layout::from_size_align(size.checked_add(HEAD)?, HEAD).ok()
}
unsafe extern "system" fn new(size: usize) -> *mut c_void {
    let Some(l) = layout(size) else {
        return std::ptr::null_mut();
    };
    let p = alloc(l);
    if p.is_null() {
        return p.cast();
    }
    p.cast::<usize>().write(size);
    p.add(HEAD).cast()
}
unsafe extern "system" fn delete(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    let p = p.cast::<u8>().sub(HEAD);
    if let Some(l) = layout(p.cast::<usize>().read()) {
        dealloc(p, l);
    }
}
#[export_name = "??2@YAPEAX_KAEBUnothrow_t@std@@@Z"]
unsafe extern "system" fn new_one(size: usize, _: *const c_void) -> *mut c_void {
    new(size)
}
#[export_name = "??_U@YAPEAX_K@Z"]
unsafe extern "system" fn new_many(size: usize) -> *mut c_void {
    new(size)
}
#[export_name = "??3@YAXPEAX_K@Z"]
unsafe extern "system" fn delete_one(p: *mut c_void, _: usize) {
    delete(p)
}
#[export_name = "??_V@YAXPEAX@Z"]
unsafe extern "system" fn delete_many(p: *mut c_void) {
    delete(p)
}
#[export_name = "?nothrow@std@@3Unothrow_t@1@B"]
static NOTHROW: u8 = 0;

/// Lies on the stack of the loader's functions. If it changed when one returns,
/// something wrote past its end and the program stops at once.
#[export_name = "__security_cookie"]
static COOKIE: AtomicU64 = AtomicU64::new(0x2b99_2ddf_a232);

/// Has to run before the loader does.
pub fn protect() {
    let mut random = [0; 8];
    if getrandom::fill(&mut random).is_ok() {
        // The upper two bytes are 0, so no text can run over it.
        COOKIE.store(u64::from_le_bytes(random) >> 16, Ordering::SeqCst);
    }
}

// Values that are made on first use, by one thread only. The guard is 0 at
// first, -1 while one thread is at it, then the number of the epoch.
static EPOCH: Mutex<i32> = Mutex::new(i32::MIN);
static DONE: Condvar = Condvar::new();
extern "C" {
    fn sf_bot_set_epoch(value: i32);
}
#[no_mangle]
unsafe extern "system" fn _Init_thread_header(guard: *mut i32) {
    let mut epoch = EPOCH.lock().unwrap_or_else(|e| e.into_inner());
    while guard.read_volatile() == -1 {
        epoch = DONE.wait(epoch).unwrap_or_else(|e| e.into_inner());
    }
    if guard.read_volatile() == 0 {
        guard.write_volatile(-1);
    } else {
        sf_bot_set_epoch(*epoch);
    }
}
#[no_mangle]
unsafe extern "system" fn _Init_thread_footer(guard: *mut i32) {
    let mut epoch = EPOCH.lock().unwrap_or_else(|e| e.into_inner());
    *epoch += 1;
    guard.write_volatile(*epoch);
    sf_bot_set_epoch(*epoch);
    DONE.notify_all();
}

// The epoch of a thread lies in its own storage, where the loader reads it.
// Calls through pointers go straight on, this toolchain has no table to check.
std::arch::global_asm!(
    ".section .tls$,\"dw\"",
    ".balign 4",
    ".globl _Init_thread_epoch",
    "_Init_thread_epoch: .long 0x80000000",
    ".text",
    ".globl sf_bot_set_epoch",
    "sf_bot_set_epoch:",
    "mov eax, dword ptr [rip + _tls_index]",
    "mov rdx, qword ptr gs:[0x58]",
    "mov rax, qword ptr [rdx + 8*rax]",
    "mov dword ptr [rax + _Init_thread_epoch@SECREL32], ecx",
    "ret",
    "sf_bot_call: jmp rax",
    // Must leave rax alone, it holds the result of the function.
    ".globl __security_check_cookie",
    "__security_check_cookie:",
    "cmp rcx, qword ptr [rip + __security_cookie]",
    "jne 2f",
    "ret",
    "2: mov ecx, 2",
    "int 0x29",
    ".section .rdata,\"dr\"",
    ".balign 8",
    ".globl __guard_dispatch_icall_fptr",
    "__guard_dispatch_icall_fptr: .quad sf_bot_call",
);

macro_rules! imports {
    ($($name:ident $imp:ident;)*) => {
        #[link(name = "webview2static", kind = "static", modifiers = "-bundle")]
        extern "system" { $(fn $name();)* }
        /// Where callers look up the address of an imported function.
        $(#[no_mangle]
        pub static $imp: unsafe extern "system" fn() = $name;)*
    };
}
#[allow(non_snake_case, non_upper_case_globals)]
mod calls {
    imports! {
        CompareBrowserVersions __imp_CompareBrowserVersions;
        CreateCoreWebView2Environment __imp_CreateCoreWebView2Environment;
        CreateCoreWebView2EnvironmentWithOptions __imp_CreateCoreWebView2EnvironmentWithOptions;
        GetAvailableCoreWebView2BrowserVersionString __imp_GetAvailableCoreWebView2BrowserVersionString;
        GetAvailableCoreWebView2BrowserVersionStringWithOptions __imp_GetAvailableCoreWebView2BrowserVersionStringWithOptions;
    }
}
