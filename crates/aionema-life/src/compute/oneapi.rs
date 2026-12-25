//! Optional Intel SYCL/Level Zero projections. The bridge and its queue stay
//! live for the process. A missing bridge leaves CPU inference available.

use super::{GpuError, blas};
use std::ffi::c_void;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const BRIDGE: &str = "/usr/local/lib/aionema/libaionema_oneapi.so";
type Project =
    unsafe extern "C" fn(*const f32, *const f32, *mut f32, u32, u32, u32, *mut u8, usize) -> i32;

struct Runtime {
    _library: Option<blas::Library>,
    project: Project,
    // Serialize the entire verification + projection on the same queue.
    verified: Mutex<Option<String>>,
}

fn runtime() -> Result<&'static Runtime, GpuError> {
    static RUNTIME: OnceLock<Result<Runtime, GpuError>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let library =
                blas::Library::open(Path::new(BRIDGE)).ok_or(GpuError::RuntimeUnavailable)?;
            let address = library
                .symbol(c"aionema_oneapi_project_v1")
                .ok_or(GpuError::RuntimeUnavailable)?;
            // SAFETY: Fixed system path and versioned ABI from packaging/oneapi.cpp.
            // Runtime keeps the loader reference alive for every call.
            let project = unsafe { std::mem::transmute::<*mut c_void, Project>(address) };
            Ok(Runtime {
                _library: Some(library),
                project,
                verified: Mutex::new(None),
            })
        })
        .as_ref()
        .map_err(|e| *e)
}

pub(super) fn probe() -> Result<String, GpuError> {
    runtime()?.run(true, |name, _| Ok(name.to_owned()))
}

pub(super) fn linear(x: &[f32], w: &[f32], d: usize, n: usize) -> Result<Vec<f32>, GpuError> {
    runtime()?.run(false, |_, project| multiply(project, x, w, d, n, &mut []))
}

impl Runtime {
    fn run<T>(
        &self,
        probe: bool,
        work: impl FnOnce(&str, Project) -> Result<T, GpuError>,
    ) -> Result<T, GpuError> {
        let mut verified = self.verified.lock().map_err(|_| GpuError::Initialization)?;
        let name = match verified.take() {
            Some(name) if !probe => name,
            _ => {
                let mut label = [0u8; 256];
                blas::verify_fp32(|x, w, d, n| multiply(self.project, x, w, d, n, &mut label))?;
                let device: String = String::from_utf8_lossy(&label)
                    .chars()
                    .take_while(|c| *c != '\0')
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect();
                format!("Intel oneAPI (Level Zero) {device}")
                    .trim_end()
                    .to_owned()
            }
        };
        let result = work(&name, self.project)?;
        *verified = Some(name);
        Ok(result)
    }
}

fn multiply(
    project: Project,
    x: &[f32],
    w: &[f32],
    d: usize,
    n: usize,
    name: &mut [u8],
) -> Result<Vec<f32>, GpuError> {
    let len = super::shape(x.len(), w.len(), d, n)?;
    let mut y = vec![f32::NAN; len];
    // SAFETY: shape bounds the dimensions and all buffer lengths. The bridge
    // completes the product and releases the host slices before returning.
    let status = unsafe {
        project(
            x.as_ptr(),
            w.as_ptr(),
            y.as_mut_ptr(),
            (x.len() / d) as u32,
            d as u32,
            n as u32,
            name.as_mut_ptr(),
            name.len(),
        )
    };
    match status {
        0 if y.iter().all(|v| v.is_finite()) => Ok(y),
        0 => Err(GpuError::NonFinite),
        1 => Err(GpuError::NoGpu),
        2 => Err(GpuError::Initialization),
        3 => Err(GpuError::Allocation),
        5 => Err(GpuError::Build),
        _ => Err(GpuError::Execution),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static PROBES: Cell<usize> = const { Cell::new(0) };
        static STATUS: Cell<i32> = const { Cell::new(0) };
    }

    unsafe extern "C" fn mock(
        x: *const f32,
        w: *const f32,
        y: *mut f32,
        rows: u32,
        d: u32,
        n: u32,
        name: *mut u8,
        capacity: usize,
    ) -> i32 {
        // SAFETY: multiply checked the three lengths. Only probes request a name.
        unsafe {
            if capacity >= 5 {
                PROBES.set(PROBES.get() + 1);
                name.copy_from_nonoverlapping(b"A\nB\0C".as_ptr(), 5);
            }
            if STATUS.get() > 0 {
                return STATUS.get();
            }
            for i in 0..rows {
                for j in 0..n {
                    let mut sum = 0.;
                    for k in 0..d {
                        sum += *x.add((i * d + k) as usize) * *w.add((j * d + k) as usize);
                    }
                    *y.add((i * n + j) as usize) = match STATUS.get() {
                        -1 => sum.round(),
                        -2 => f32::NAN,
                        _ => sum,
                    };
                }
            }
        }
        0
    }

    #[test]
    fn checks_device_before_model_data_and_rechecks_after_failure() {
        let runtime = Runtime {
            _library: None,
            project: mock,
            verified: Mutex::new(None),
        };
        let work = |_: &str, project| multiply(project, &[2., -3.], &[4., 1.], 2, 1, &mut []);
        STATUS.set(-1);
        assert_eq!(runtime.run(false, work), Err(GpuError::Verification));
        STATUS.set(0);
        assert_eq!(runtime.run(false, work).unwrap(), [5.]);
        assert_eq!(runtime.run(false, work).unwrap(), [5.]);
        assert_eq!(PROBES.get(), 2);
        let name = runtime.run(true, |name, _| Ok(name.to_owned())).unwrap();
        assert_eq!(name, "Intel oneAPI (Level Zero) AB");
        assert_eq!(PROBES.get(), 3);
        for (code, error) in [
            (1, GpuError::NoGpu),
            (2, GpuError::Initialization),
            (3, GpuError::Allocation),
            (4, GpuError::Execution),
            (5, GpuError::Build),
            (-2, GpuError::NonFinite),
        ] {
            STATUS.set(code);
            assert_eq!(runtime.run(false, work), Err(error));
            let before = PROBES.get();
            STATUS.set(0);
            assert_eq!(runtime.run(false, work).unwrap(), [5.]);
            assert_eq!(PROBES.get(), before + 1);
        }
        assert_eq!(
            multiply(mock, &[1.], &[1.], 2, 1, &mut []),
            Err(GpuError::InvalidShape)
        );
    }
}
