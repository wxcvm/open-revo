//! Temporary test target for the Windows desktop uninstall dispatch test.
#![windows_subsystem = "windows"]

use std::ffi::c_void;

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        class: i32,
        output: *mut c_void,
        length: u32,
        result_length: *mut u32,
    ) -> i32;
}

fn main() {
    if !std::env::args_os()
        .skip(1)
        .eq(["--openrevo-removal-fixture"])
    {
        std::process::exit(2);
    }
    let mut handle = std::ptr::null_mut();
    let mut elevated = 0u32;
    let mut size = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), 0x0008, &mut handle) == 0 {
            std::process::exit(3);
        }
        let ok = GetTokenInformation(handle, 20, (&mut elevated as *mut u32).cast(), 4, &mut size);
        CloseHandle(handle);
        if ok == 0 || elevated != 0 {
            std::process::exit(4);
        }
    }
    let path = std::env::current_exe().expect("test path");
    std::fs::write(path.with_extension("started"), "standard-user").expect("test marker");
}
