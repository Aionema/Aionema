//! Resolve only matched runtime/BLAS pairs in system installation directories.

use super::*;
use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};

pub(in super::super) struct Library(Ptr);

// SAFETY: An owned loader reference may be released from any thread. It is
// immutable, and the API table keeps both libraries alive while in use.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    pub(in super::super) fn open(path: &Path) -> Option<Self> {
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        let ptr = platform::open(path);
        (!ptr.is_null()).then(|| Self(ptr))
    }

    pub(in super::super) fn symbol(&self, name: &CStr) -> Option<Ptr> {
        // SAFETY: The handle is live and name has a terminating NUL.
        let ptr = unsafe { platform::symbol(self.0, name.as_ptr()) };
        (!ptr.is_null()).then_some(ptr)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: One release for each successful open, including partial loads.
        unsafe { platform::close(self.0) };
    }
}

pub(super) fn load(vendor: Vendor) -> Result<Api, GpuError> {
    for (runtime, blas) in platform::candidates(vendor) {
        if let Some(api) = bind(vendor, &runtime, &blas) {
            return Ok(api);
        }
    }
    Err(GpuError::RuntimeUnavailable)
}

fn bind(vendor: Vendor, runtime_path: &Path, blas_path: &Path) -> Option<Api> {
    let rt = Library::open(runtime_path)?;
    let blas = Library::open(blas_path)?;
    macro_rules! function {
        ($lib:ident, $ty:ty, $cuda:literal, $hip:literal) => {{
            let name = match vendor {
                Vendor::Cuda => $cuda,
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                Vendor::Rocm => $hip,
            };
            let ptr = $lib.symbol(name)?;
            // SAFETY: The supported runtimes use the C ABI for their
            // 32-bit-index SGEMM entry points. Library references outlive calls.
            unsafe { std::mem::transmute::<Ptr, $ty>(ptr) }
        }};
    }
    Some(Api {
        vendor,
        count: function!(rt, GetInt, c"cudaGetDeviceCount", c"hipGetDeviceCount"),
        device: function!(rt, GetInt, c"cudaGetDevice", c"hipGetDevice"),
        allocate: function!(rt, Allocate, c"cudaMalloc", c"hipMalloc"),
        free: function!(rt, Release, c"cudaFree", c"hipFree"),
        copy: function!(rt, CopyBytes, c"cudaMemcpy", c"hipMemcpy"),
        create: function!(blas, Create, c"cublasCreate_v2", c"rocblas_create_handle"),
        destroy: function!(
            blas,
            Release,
            c"cublasDestroy_v2",
            c"rocblas_destroy_handle"
        ),
        math_mode: function!(
            blas,
            MathMode,
            c"cublasSetMathMode",
            c"rocblas_set_math_mode"
        ),
        sgemm: function!(blas, Sgemm, c"cublasSgemm_v2", c"rocblas_sgemm"),
        _libraries: Some([blas, rt]),
    })
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> Ptr;
        #[link_name = "dlsym"]
        pub(super) fn symbol(handle: Ptr, name: *const c_char) -> Ptr;
        #[link_name = "dlclose"]
        pub(super) fn close(handle: Ptr) -> i32;
    }

    pub(super) fn open(path: &Path) -> Ptr {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return ptr::null_mut();
        };
        // SAFETY: Absolute path, RTLD_NOW | RTLD_LOCAL on Linux.
        unsafe { dlopen(path.as_ptr(), 2) }
    }

    pub(super) fn candidates(vendor: Vendor) -> Vec<(PathBuf, PathBuf)> {
        let (directories, pairs): (&[&str], &[(&str, &str)]) = match vendor {
            Vendor::Cuda => (
                &[
                    "/usr/local/cuda/lib64",
                    #[cfg(target_arch = "x86_64")]
                    "/usr/local/cuda/targets/x86_64-linux/lib",
                    #[cfg(target_arch = "aarch64")]
                    "/usr/local/cuda/targets/sbsa-linux/lib",
                    #[cfg(target_arch = "aarch64")]
                    "/usr/local/cuda/targets/aarch64-linux/lib",
                ],
                &[
                    ("libcudart.so.13", "libcublas.so.13"),
                    ("libcudart.so.12", "libcublas.so.12"),
                ],
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            Vendor::Rocm => (
                &["/opt/rocm/lib", "/opt/rocm/lib64"],
                &[
                    ("libamdhip64.so.7", "librocblas.so.5"),
                    ("libamdhip64.so.6", "librocblas.so.4"),
                ],
            ),
        };
        let mut result = Vec::new();
        for dir in directories.iter().copied().chain([
            #[cfg(target_arch = "x86_64")]
            "/usr/lib/x86_64-linux-gnu",
            #[cfg(target_arch = "aarch64")]
            "/usr/lib/aarch64-linux-gnu",
            "/usr/lib64",
            "/usr/lib",
        ]) {
            let path = Path::new(dir);
            for (runtime, blas) in pairs {
                result.push((path.join(runtime), path.join(blas)));
            }
        }
        result
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: Ptr, flags: u32) -> Ptr;
        #[link_name = "GetProcAddress"]
        pub(super) fn symbol(handle: Ptr, name: *const c_char) -> Ptr;
        #[link_name = "FreeLibrary"]
        pub(super) fn close(handle: Ptr) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetFolderPathW(hwnd: Ptr, folder: i32, token: Ptr, flags: u32, path: *mut u16) -> i32;
    }

    pub(super) fn open(path: &Path) -> Ptr {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: Absolute UTF-16 path. Search dependencies only beside the
        // DLL and in System32 (LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | SYSTEM32).
        unsafe { LoadLibraryExW(path.as_ptr(), ptr::null_mut(), 0x100 | 0x800) }
    }

    pub(super) fn candidates(_: Vendor) -> Vec<(PathBuf, PathBuf)> {
        let mut result = Vec::new();
        let mut path = [0u16; 260];
        // SAFETY: MAX_PATH buffer for CSIDL_PROGRAM_FILES on 64-bit Windows.
        if unsafe { SHGetFolderPathW(ptr::null_mut(), 0x26, ptr::null_mut(), 0, path.as_mut_ptr()) }
            != 0
        {
            return result;
        }
        let end = path.iter().position(|&x| x == 0).unwrap_or(path.len());
        let root = PathBuf::from(std::ffi::OsString::from_wide(&path[..end]))
            .join(r"NVIDIA GPU Computing Toolkit\CUDA");
        for major in [13, 12] {
            for minor in (0..=9).rev() {
                let bin = root.join(format!("v{major}.{minor}")).join("bin");
                for dir in [bin.join("x64"), bin] {
                    result.push((
                        dir.join(format!("cudart64_{major}.dll")),
                        dir.join(format!("cublas64_{major}.dll")),
                    ));
                }
            }
        }
        result
    }
}

#[cfg(test)]
#[test]
fn rejects_relative_paths_and_absent_libraries() {
    assert!(Library::open(Path::new("libcudart.so.12")).is_none());
    assert!(
        platform::candidates(Vendor::Cuda)
            .iter()
            .all(|(a, b)| { a.is_absolute() && b.is_absolute() && a.parent() == b.parent() })
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    assert!(bind(Vendor::Rocm, Path::new("/dev/null"), Path::new("/dev/null")).is_none());
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_images_use_native_matched_pairs() {
    let cuda = platform::candidates(Vendor::Cuda);
    for dir in [
        "/usr/local/cuda/lib64",
        #[cfg(target_arch = "aarch64")]
        "/usr/local/cuda/targets/sbsa-linux/lib",
        #[cfg(target_arch = "aarch64")]
        "/usr/lib/aarch64-linux-gnu",
        #[cfg(target_arch = "x86_64")]
        "/usr/local/cuda/targets/x86_64-linux/lib",
    ] {
        let path = Path::new(dir);
        assert!(cuda.contains(&(path.join("libcudart.so.12"), path.join("libcublas.so.12"))));
    }
    #[cfg(target_arch = "aarch64")]
    assert!(
        cuda.iter()
            .all(|(path, _)| !path.to_string_lossy().contains("x86_64"))
    );
    #[cfg(target_arch = "x86_64")]
    assert!(platform::candidates(Vendor::Rocm).contains(&(
        PathBuf::from("/opt/rocm/lib/libamdhip64.so.6"),
        PathBuf::from("/opt/rocm/lib/librocblas.so.4"),
    )));
}
