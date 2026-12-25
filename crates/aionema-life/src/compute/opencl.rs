//! One in-order queue for the first GPU that passes an FP32 self-test.
//! Only the context, queue and fixed kernel survive an inference.
mod ffi;

use super::GpuError;
use ffi::{Api, Id, Release};
use std::mem::{size_of, size_of_val};
use std::ptr::{from_ref, null, null_mut};
use std::sync::Mutex;

const GPU: u64 = 1 << 2;
const TILE: usize = 16;

// Each workgroup cooperatively loads contiguous rows of X and W. All lanes,
// including the padding at tile boundaries, participate in both barriers.
const SOURCE: &std::ffi::CStr = cr"
#define T 16
__attribute__((reqd_work_group_size(T, T, 1)))
__kernel void project(__global const float *x, __global const float *w,
                      __global float *y, uint rows, uint d, uint n) {
    uint i = get_global_id(1), j = get_global_id(0);
    uint r = get_local_id(1), c = get_local_id(0);
    uint wrow = get_group_id(0) * T + r;
    __local float X[T][T], W[T][T + 1];
    float sum = 0.0f;
    for (uint k = 0; k < d; k += T) {
        X[r][c] = i < rows && k + c < d ? x[i * d + k + c] : 0.0f;
        W[r][c] = wrow < n && k + c < d ? w[wrow * d + k + c] : 0.0f;
        barrier(CLK_LOCAL_MEM_FENCE);
        for (uint t = 0; t < T; ++t)
            sum += X[r][t] * W[c][t];
        barrier(CLK_LOCAL_MEM_FENCE);
    }
    if (i < rows && j < n) y[i * n + j] = sum;
}
";

struct Object(Id, Release);

impl Object {
    fn new(id: Id, release: Release, error: GpuError) -> Result<Self, GpuError> {
        if id.is_null() {
            Err(error)
        } else {
            Ok(Self(id, release))
        }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: every successful clCreate* owns one reference and carries
        // its corresponding release function from the retained loader.
        unsafe { (self.1)(self.0) };
    }
}

struct Device {
    name: String,
    kernel: Object,
    queue: Object,
    context: Object,
}

struct Runtime {
    // Drop the device (and its release functions) before the loader.
    device: Option<Device>,
    api: Api,
}

// SAFETY: OpenCL 1.2 handles may be used across threads. The mutex serializes
// the entire set-arguments / enqueue / read transaction for the shared kernel.
// No callbacks, borrowed host buffers or device objects escape this lock.
unsafe impl Send for Runtime {}

fn run<T>(op: impl FnOnce(&Device, &Api) -> Result<T, GpuError>) -> Result<T, GpuError> {
    static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);
    let mut slot = RUNTIME.lock().map_err(|_| GpuError::Initialization)?;
    if slot.is_none() {
        *slot = Some(Runtime {
            device: None,
            api: Api::load()?,
        });
    }
    let runtime = slot.as_mut().expect("initialized above");
    let device = match &mut runtime.device {
        Some(device) => device,
        none => none.insert(Device::find(&runtime.api)?),
    };
    let result = op(device, &runtime.api);
    if result.is_err() {
        runtime.device = None;
    }
    result
}

pub(super) fn probe() -> Result<String, GpuError> {
    run(|device, api| {
        device.verify(api)?;
        Ok(device.name.clone())
    })
}

pub(super) fn linear(x: &[f32], w: &[f32], d: usize, n: usize) -> Result<Vec<f32>, GpuError> {
    run(|device, api| device.multiply(api, x, w, d, n))
}

// Query the exact count first. Some 1.2 drivers reject larger capacities.
fn enumerate(query: impl Fn(u32, *mut Id, *mut u32) -> i32) -> Result<Vec<Id>, GpuError> {
    let mut count = 0;
    match query(0, null_mut(), &mut count) {
        0 => (),
        -1 | -1001 => return Ok(Vec::new()), // No matching device or ICD.
        _ => return Err(GpuError::Initialization),
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let capacity = count.min(16);
    let mut ids = vec![null_mut(); capacity as usize];
    if query(capacity, ids.as_mut_ptr(), &mut count) != 0 {
        return Err(GpuError::Initialization);
    }
    ids.retain(|id| !id.is_null());
    Ok(ids)
}

impl Device {
    fn find(api: &Api) -> Result<Self, GpuError> {
        let platforms = enumerate(|capacity, ids, count| {
            // SAFETY: enumerate supplies space for capacity handles and a count.
            unsafe { (api.clGetPlatformIDs)(capacity, ids, count) }
        })?;
        let mut error = GpuError::NoGpu;
        for platform in platforms {
            let devices = enumerate(|capacity, ids, count| {
                // SAFETY: a live platform handle and bounded output storage.
                unsafe { (api.clGetDeviceIDs)(platform, GPU, capacity, ids, count) }
            });
            let devices = match devices {
                Ok(ids) => ids,
                Err(reason) => {
                    error = reason;
                    continue;
                }
            };
            for device in devices {
                match Self::create(api, platform, device) {
                    Ok(candidate) => match candidate.verify(api) {
                        Ok(()) => return Ok(candidate),
                        Err(reason) => error = reason,
                    },
                    Err(reason) => error = reason,
                }
            }
        }
        Err(error)
    }

    fn create(api: &Api, platform: Id, device: Id) -> Result<Self, GpuError> {
        const DEVICE_TYPE: u32 = 0x1000;
        const DEVICE_NAME: u32 = 0x102b;
        const CONTEXT_PLATFORM: isize = 0x1084;
        let mut kind = 0_u64;
        let mut name = [0_u8; 256];
        let props = [CONTEXT_PLATFORM, platform as isize, 0];
        let init = GpuError::Initialization;
        let build = GpuError::Build;
        // SAFETY: device belongs to platform. Query buffers are bounded, the
        // context property list is terminated, and each live parent outlasts
        // the calls creating its children. The source and names are static.
        unsafe {
            if (api.clGetDeviceInfo)(
                device,
                DEVICE_TYPE,
                size_of::<u64>(),
                (&mut kind as *mut u64).cast(),
                null_mut(),
            ) != 0
            {
                return Err(init);
            }
            if kind & GPU == 0 {
                return Err(GpuError::NoGpu);
            }
            if (api.clGetDeviceInfo)(
                device,
                DEVICE_NAME,
                name.len(),
                name.as_mut_ptr().cast(),
                null_mut(),
            ) != 0
            {
                return Err(init);
            }
            let name: String = String::from_utf8_lossy(&name)
                .chars()
                .take_while(|c| *c != '\0')
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
            let context = Object::new(
                (api.clCreateContext)(props.as_ptr(), 1, &device, None, null_mut(), null_mut()),
                api.clReleaseContext,
                init,
            )?;
            let queue = Object::new(
                (api.clCreateCommandQueue)(context.0, device, 0, null_mut()),
                api.clReleaseCommandQueue,
                init,
            )?;
            let program = Object::new(
                (api.clCreateProgramWithSource)(context.0, 1, &SOURCE.as_ptr(), null(), null_mut()),
                api.clReleaseProgram,
                build,
            )?;
            if (api.clBuildProgram)(
                program.0,
                1,
                &device,
                c"-cl-std=CL1.2".as_ptr(),
                None,
                null_mut(),
            ) != 0
            {
                return Err(build);
            }
            let kernel = Object::new(
                (api.clCreateKernel)(program.0, c"project".as_ptr(), null_mut()),
                api.clReleaseKernel,
                build,
            )?;
            Ok(Self {
                name,
                kernel,
                queue,
                context,
            })
        }
    }

    fn verify(&self, api: &Api) -> Result<(), GpuError> {
        // All three tiled tails and the W transpose. The exact binary fraction
        // catches implementations that silently round the operands to FP16.
        let mut x: Vec<_> = (0..17 * 21).map(|i| (i % 5) as f32 - 2.).collect();
        x[0] = 1.0 + 1.0 / 4096.0;
        let w: Vec<_> = (0..19 * 21).map(|i| (i % 8) as f32 - 3.).collect();
        let y = self.multiply(api, &x, &w, 21, 19)?;
        for (i, row) in x.chunks_exact(21).enumerate() {
            for (j, col) in w.chunks_exact(21).enumerate() {
                if y[i * 19 + j] != row.iter().zip(col).map(|(a, b)| a * b).sum::<f32>() {
                    return Err(GpuError::Verification);
                }
            }
        }
        Ok(())
    }

    fn multiply(
        &self,
        api: &Api,
        x: &[f32],
        w: &[f32],
        d: usize,
        n: usize,
    ) -> Result<Vec<f32>, GpuError> {
        let len = super::shape(x.len(), w.len(), d, n)?;
        let rows = x.len() / d;
        let mut y = vec![f32::NAN; len];
        const READ_ONLY: u64 = 1 << 2;
        const WRITE_ONLY: u64 = 1 << 1;
        const COPY_HOST_PTR: u64 = 1 << 5;
        let buffer = |values: &[f32], flags| {
            // SAFETY: COPY_HOST_PTR copies exactly the supplied bytes during
            // this call. No borrowed host memory is retained or modified.
            let mem = unsafe {
                (api.clCreateBuffer)(
                    self.context.0,
                    flags | COPY_HOST_PTR,
                    size_of_val(values),
                    values.as_ptr().cast_mut().cast(),
                    null_mut(),
                )
            };
            Object::new(mem, api.clReleaseMemObject, GpuError::Allocation)
        };
        let input = buffer(x, READ_ONLY)?;
        let weight = buffer(w, READ_ONLY)?;
        let output = buffer(&y, WRITE_ONLY)?;
        let local = [TILE, TILE];
        let global = [n.next_multiple_of(TILE), rows.next_multiple_of(TILE)];
        let kernel = self.kernel.0;
        // SAFETY: arguments are copied by value per the fixed kernel signature.
        // The three buffers have checked dimensions and remain live through
        // enqueue. A blocking read on the same in-order queue completes before
        // we return the vector. OpenCL retains enqueued objects on errors.
        unsafe {
            for (i, id) in [input.0, weight.0, output.0].iter().enumerate() {
                if (api.clSetKernelArg)(kernel, i as u32, size_of::<Id>(), from_ref(id).cast()) != 0
                {
                    return Err(GpuError::Execution);
                }
            }
            for (i, dim) in [rows as u32, d as u32, n as u32].iter().enumerate() {
                if (api.clSetKernelArg)(
                    kernel,
                    3 + i as u32,
                    size_of::<u32>(),
                    from_ref(dim).cast(),
                ) != 0
                {
                    return Err(GpuError::Execution);
                }
            }
            if (api.clEnqueueNDRangeKernel)(
                self.queue.0,
                kernel,
                2,
                null(),
                global.as_ptr(),
                local.as_ptr(),
                0,
                null(),
                null_mut(),
            ) != 0
                || (api.clEnqueueReadBuffer)(
                    self.queue.0,
                    output.0,
                    1,
                    0,
                    size_of_val(y.as_slice()),
                    y.as_mut_ptr().cast(),
                    0,
                    null(),
                    null_mut(),
                ) != 0
            {
                return Err(GpuError::Execution);
            }
        }
        if y.iter().all(|v| v.is_finite()) {
            Ok(y)
        } else {
            Err(GpuError::NonFinite)
        }
    }
}

#[cfg(test)]
#[test]
fn missing_icd_or_gpu_does_not_invent_devices() {
    for code in [-1001, -1, 0] {
        assert!(enumerate(|_, _, _| code).unwrap().is_empty());
    }
    assert_eq!(enumerate(|_, _, _| -30), Err(GpuError::Initialization));
    let devices = enumerate(|capacity, ids, count| {
        // SAFETY: enumerate supplies a live count and space for capacity IDs.
        unsafe {
            *count = 40;
            if capacity > 0 {
                assert_eq!(capacity, 16);
                *ids = std::ptr::NonNull::<u8>::dangling().as_ptr().cast();
            }
        }
        0
    });
    assert_eq!(devices.unwrap().len(), 1);
}
