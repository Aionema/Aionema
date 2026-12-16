//! Minimal OpenCL 1.2 ABI. A missing loader or symbol leaves CPU inference intact.
use super::GpuError;
use std::ffi::{CStr, c_char, c_void};
#[cfg(any(windows, target_os = "linux"))]
use std::ptr::null_mut;

pub(super) type Id = *mut c_void;
pub(super) type Release = unsafe extern "system" fn(Id) -> i32;
type ContextNotify = unsafe extern "system" fn(*const c_char, *const c_void, usize, Id);
type BuildNotify = unsafe extern "system" fn(Id, Id);

struct Library(Id);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExA(name: *const c_char, file: Id, flags: u32) -> Id;
    fn GetProcAddress(library: Id, name: *const c_char) -> Id;
    fn FreeLibrary(library: Id) -> i32;
}

#[cfg(unix)]
#[cfg_attr(target_os = "linux", link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> Id;
    fn dlsym(library: Id, name: *const c_char) -> Id;
    fn dlclose(library: Id) -> i32;
}

impl Library {
    fn open() -> Result<Self, GpuError> {
        // Only system locations. Do not search the current directory or PATH.
        #[cfg(windows)]
        // SAFETY: NUL-terminated constant, null reserved handle, SEARCH_SYSTEM32.
        let handle = unsafe { LoadLibraryExA(c"OpenCL.dll".as_ptr(), null_mut(), 0x800) };
        #[cfg(target_os = "macos")]
        // SAFETY: system framework, RTLD_NOW | RTLD_LOCAL.
        let handle = unsafe {
            dlopen(
                c"/System/Library/Frameworks/OpenCL.framework/OpenCL".as_ptr(),
                2 | 4,
            )
        };
        #[cfg(target_os = "linux")]
        let handle = [
            #[cfg(target_arch = "x86_64")]
            c"/usr/lib/x86_64-linux-gnu/libOpenCL.so.1",
            #[cfg(target_arch = "aarch64")]
            c"/usr/lib/aarch64-linux-gnu/libOpenCL.so.1",
            c"/usr/lib64/libOpenCL.so.1",
            c"/usr/lib/libOpenCL.so.1",
            c"/lib64/libOpenCL.so.1",
            c"/lib/libOpenCL.so.1",
        ]
        .iter()
        // SAFETY: fixed absolute C strings, RTLD_NOW | RTLD_LOCAL.
        .map(|path| unsafe { dlopen(path.as_ptr(), 2) })
        .find(|p| !p.is_null())
        .unwrap_or(null_mut());
        if handle.is_null() {
            Err(GpuError::RuntimeUnavailable)
        } else {
            Ok(Self(handle))
        }
    }

    fn symbol(&self, name: &CStr) -> Result<Id, GpuError> {
        // SAFETY: the library handle is live and name has a trailing NUL.
        #[cfg(windows)]
        let address = unsafe { GetProcAddress(self.0, name.as_ptr()) };
        #[cfg(unix)]
        let address = unsafe { dlsym(self.0, name.as_ptr()) };
        if address.is_null() {
            Err(GpuError::RuntimeUnavailable)
        } else {
            Ok(address)
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: exactly one matching close for a successful system load.
        unsafe {
            #[cfg(windows)]
            FreeLibrary(self.0);
            #[cfg(unix)]
            dlclose(self.0);
        }
    }
}

macro_rules! opencl {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        #[allow(non_snake_case)]
        pub(super) struct Api {
            $(pub(super) $name: unsafe extern "system" fn($($arg),*) -> $ret,)*
            _library: Library,
        }

        impl Api {
            pub(super) fn load() -> Result<Self, GpuError> {
                let library = Library::open()?;
                Ok(Self {
                    $($name: {
                        let name = CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes()).unwrap();
                        let address = library.symbol(name)?;
                        // SAFETY: each symbol has the cl.h signature listed below.
                        // Api retains the loader until after device objects drop.
                        unsafe { std::mem::transmute::<Id, unsafe extern "system" fn($($arg),*) -> $ret>(address) }
                    },)*
                    _library: library,
                })
            }
        }
    };
}

opencl! {
    clGetPlatformIDs(u32, *mut Id, *mut u32) -> i32;
    clGetDeviceIDs(Id, u64, u32, *mut Id, *mut u32) -> i32;
    clGetDeviceInfo(Id, u32, usize, Id, *mut usize) -> i32;
    clCreateContext(*const isize, u32, *const Id, Option<ContextNotify>, Id, *mut i32) -> Id;
    clCreateCommandQueue(Id, Id, u64, *mut i32) -> Id;
    clCreateProgramWithSource(Id, u32, *const *const c_char, *const usize, *mut i32) -> Id;
    clBuildProgram(Id, u32, *const Id, *const c_char, Option<BuildNotify>, Id) -> i32;
    clCreateKernel(Id, *const c_char, *mut i32) -> Id;
    clCreateBuffer(Id, u64, usize, Id, *mut i32) -> Id;
    clSetKernelArg(Id, u32, usize, *const c_void) -> i32;
    clEnqueueNDRangeKernel(Id, Id, u32, *const usize, *const usize, *const usize, u32, *const Id, *mut Id) -> i32;
    clEnqueueReadBuffer(Id, Id, u32, usize, usize, Id, u32, *const Id, *mut Id) -> i32;
    clReleaseMemObject(Id) -> i32;
    clReleaseKernel(Id) -> i32;
    clReleaseProgram(Id) -> i32;
    clReleaseCommandQueue(Id) -> i32;
    clReleaseContext(Id) -> i32;
}
