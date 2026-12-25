//! Optional CUDA/cuBLAS and HIP/rocBLAS inference. The public compute entry
//! checks tensor sizes and finiteness. Native calls use the caller's current
//! visible device without changing thread or process configuration.

use super::GpuError;
use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, OnceLock};

mod loader;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) use loader::Library;
#[cfg(test)]
mod tests;

type Ptr = *mut c_void;
type GetInt = unsafe extern "C" fn(*mut i32) -> i32;
type Allocate = unsafe extern "C" fn(*mut Ptr, usize) -> i32;
type Release = unsafe extern "C" fn(Ptr) -> i32;
type CopyBytes = unsafe extern "C" fn(Ptr, *const c_void, usize, i32) -> i32;
type Create = unsafe extern "C" fn(*mut Ptr) -> i32;
type MathMode = unsafe extern "C" fn(Ptr, i32) -> i32;
type Sgemm = unsafe extern "C" fn(
    Ptr,
    i32,
    i32,
    i32,
    i32,
    i32,
    *const f32,
    *const f32,
    i32,
    *const f32,
    i32,
    *const f32,
    *mut f32,
    i32,
) -> i32;

#[derive(Clone, Copy)]
enum Vendor {
    Cuda,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    Rocm,
}

struct Api {
    // Successful loads are pinned by the backend's process-lifetime OnceLock.
    _libraries: Option<[loader::Library; 2]>,
    vendor: Vendor,
    count: GetInt,
    device: GetInt,
    allocate: Allocate,
    free: Release,
    copy: CopyBytes,
    create: Create,
    destroy: Release,
    math_mode: MathMode,
    sgemm: Sgemm,
}

// Both libraries have thread-affine device state. Keep handles and allocations
// local to a synchronous call. Serialize each backend to bound device memory.
struct Backend {
    vendor: Vendor,
    api: OnceLock<Result<Api, GpuError>>,
    verified_device: Mutex<Option<i32>>,
}

impl Backend {
    const fn new(vendor: Vendor) -> Self {
        Self {
            vendor,
            api: OnceLock::new(),
            verified_device: Mutex::new(None),
        }
    }

    fn run<T>(
        &self,
        probe: bool,
        work: impl FnOnce(&Session<'_>) -> Result<T, GpuError>,
    ) -> Result<T, GpuError> {
        let api = self
            .api
            .get_or_init(|| loader::load(self.vendor))
            .as_ref()
            .map_err(|e| *e)?;
        let mut verified = self
            .verified_device
            .lock()
            .map_err(|_| GpuError::Initialization)?;
        let previous = verified.take();
        let session = Session::new(api)?;
        if probe || previous != Some(session.device) {
            verify_fp32(|x, w, d, n| session.multiply(x, w, d, n))?;
        }
        let output = work(&session)?;
        *verified = Some(session.device);
        Ok(output)
    }
}

macro_rules! backend {
    ($module:ident, $vendor:ident, $name:literal) => {
        pub(super) mod $module {
            use super::*;

            static BACKEND: Backend = Backend::new(Vendor::$vendor);

            pub(in super::super) fn probe() -> Result<String, GpuError> {
                BACKEND.run(true, |s| Ok(format!("{} device {}", $name, s.device)))
            }

            pub(in super::super) fn linear(
                input: &[f32],
                weight: &[f32],
                in_dim: usize,
                out_dim: usize,
            ) -> Result<Vec<f32>, GpuError> {
                BACKEND.run(false, |s| s.multiply(input, weight, in_dim, out_dim))
            }
        }
    };
}

backend!(cuda, Cuda, "CUDA");
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
backend!(rocm, Rocm, "ROCm");

pub(super) fn verify_fp32(
    product: impl FnOnce(&[f32], &[f32], usize, usize) -> Result<Vec<f32>, GpuError>,
) -> Result<(), GpuError> {
    // Non-square shapes check transpose and leading dimensions. The small
    // increment disappears if the inputs are rounded to TF32.
    let d = 1.0 / 4096.0;
    let a = 1.0 + d;
    let result = product(
        &[a, -1., 0., 0., -1., 3.],
        &[1., 1., 0., 0., 1., 1., -1., 0., 0., 0., 0., 1., 1., 0., 1.],
        3,
        5,
    )?;
    if result != [d, -1., -a, 0., a, -1., 2., 0., 3., 3.] {
        return Err(GpuError::Verification);
    }
    Ok(())
}

struct Session<'a> {
    api: &'a Api,
    handle: Ptr,
    device: i32,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // SAFETY: Each successful create has a single owner on this thread.
        unsafe { (self.api.destroy)(self.handle) };
    }
}

impl<'a> Session<'a> {
    fn new(api: &'a Api) -> Result<Self, GpuError> {
        let mut count = 0;
        let mut device = -1;
        let mut handle = ptr::null_mut();
        // SAFETY: Runtime calls have live output slots. Only a successfully
        // initialized handle is adopted, then dropped even if setup fails.
        unsafe {
            match (api.count)(&mut count) {
                100 => return Err(GpuError::NoGpu), // cudaErrorNoDevice / hipErrorNoDevice
                0 if count > 0 => (),
                0 => return Err(GpuError::NoGpu),
                _ => return Err(GpuError::Initialization),
            }
            if (api.device)(&mut device) != 0
                || !(0..count).contains(&device)
                || (api.create)(&mut handle) != 0
                || handle.is_null()
            {
                return Err(GpuError::Initialization);
            }
            let session = Session {
                api,
                handle,
                device,
            };
            let mode = match api.vendor {
                Vendor::Cuda => 2, // CUBLAS_PEDANTIC_MATH, no TF32
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                Vendor::Rocm => 0, // rocblas_default_math, no XF32
            };
            if (api.math_mode)(handle, mode) != 0 {
                return Err(GpuError::Initialization);
            }
            Ok(session)
        }
    }

    fn multiply(
        &self,
        input: &[f32],
        weight: &[f32],
        in_dim: usize,
        out_dim: usize,
    ) -> Result<Vec<f32>, GpuError> {
        let rows = input
            .len()
            .checked_div(in_dim)
            .ok_or(GpuError::InvalidShape)?;
        if rows * in_dim != input.len() || in_dim.checked_mul(out_dim) != Some(weight.len()) {
            return Err(GpuError::InvalidShape);
        }
        let [m, n, k] = [out_dim, rows, in_dim];
        if [m, n, k].iter().any(|d| !(1..=4096).contains(d)) {
            return Err(GpuError::InvalidShape);
        }
        let mut output = vec![0f32; m * n];
        let w = Buffer::upload(self.api, weight)?;
        let x = Buffer::upload(self.api, input)?;
        let bytes = size_of_val(output.as_slice());
        let y = Buffer::new(self.api, bytes)?;
        let (transpose, straight) = match self.api.vendor {
            Vendor::Cuda => (1, 0),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            Vendor::Rocm => (112, 111),
        };
        let (m, n, k) = (m as i32, n as i32, k as i32);
        // SAFETY: Column-major BLAS sees W as [k,m], X as [k,n]. Computing
        // W^T X yields [m,n], laid out as row-major [rows,out_dim]. Fresh
        // handles use host scalars and the default stream. Synchronous D2H
        // waits for the entire product before returning or dropping buffers.
        unsafe {
            if (self.api.sgemm)(
                self.handle,
                transpose,
                straight,
                m,
                n,
                k,
                &1.,
                w.ptr.cast(),
                k,
                x.ptr.cast(),
                k,
                &0.,
                y.ptr.cast(),
                m,
            ) != 0
                || (self.api.copy)(output.as_mut_ptr().cast(), y.ptr, bytes, 2) != 0
            {
                return Err(GpuError::Execution);
            }
        }
        Ok(output)
    }
}

struct Buffer<'a> {
    api: &'a Api,
    ptr: Ptr,
}

impl<'a> Buffer<'a> {
    fn new(api: &'a Api, bytes: usize) -> Result<Self, GpuError> {
        let mut ptr = ptr::null_mut();
        // SAFETY: Both cudaMalloc and hipMalloc write to a void**.
        if unsafe { (api.allocate)(&mut ptr, bytes) } != 0 || ptr.is_null() {
            return Err(GpuError::Allocation);
        }
        Ok(Self { api, ptr })
    }

    fn upload(api: &'a Api, data: &[f32]) -> Result<Self, GpuError> {
        let bytes = size_of_val(data);
        let buffer = Self::new(api, bytes)?;
        // SAFETY: The host slice and device allocation both cover bytes.
        if unsafe { (api.copy)(buffer.ptr, data.as_ptr().cast(), bytes, 1) } != 0 {
            return Err(GpuError::Execution);
        }
        Ok(buffer)
    }
}

impl Drop for Buffer<'_> {
    fn drop(&mut self) {
        // SAFETY: Only a successful same-runtime allocation enters Buffer.
        unsafe { (self.api.free)(self.ptr) };
    }
}
