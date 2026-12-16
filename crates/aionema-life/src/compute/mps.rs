//! Synchronous FP32 inference on macOS using MPSMatrixMultiplication.
//! Only the device and command queue survive a call. Each invocation has
//! private shared-storage buffers and waits for completion before reading them.

use super::GpuError;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Mutex;

type Id = *mut c_void;
type Sel = *const c_void;

// Objective-C BOOL has different ABIs on Apple silicon and Intel Macs.
#[cfg(target_arch = "aarch64")]
type ObjcBool = bool;
#[cfg(not(target_arch = "aarch64"))]
type ObjcBool = i8;

const MPS_DATA_TYPE_FLOAT32: u32 = 0x1000_0000 | 32;
const STORAGE_MODE_SHARED: usize = 0;
const COMMAND_BUFFER_COMPLETED: usize = 4;

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> Id;
}

#[link(name = "MetalPerformanceShaders", kind = "framework")]
unsafe extern "C" {
    fn MPSSupportsMTLDevice(device: Id) -> ObjcBool;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_release(object: Id);
    fn objc_autoreleasePoolPush() -> Id;
    fn objc_autoreleasePoolPop(pool: Id);
}

// objc_msgSend must use the exact, non-variadic ABI of the selected method.
// Every call supplies the return and argument types from the framework headers.
macro_rules! msg {
    ($object:expr, $selector:literal -> $ret:ty $(, $arg_ty:ty => $arg:expr)* $(,)?) => {{
        let send: unsafe extern "C" fn(Id, Sel, $($arg_ty,)*) -> $ret =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        send($object, sel_registerName($selector.as_ptr()), $($arg,)*)
    }};
}

struct Pool(Id);

impl Drop for Pool {
    fn drop(&mut self) {
        // SAFETY: Each pool is popped on the calling thread, in stack order.
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}

struct Owned(Id);

impl Owned {
    // SAFETY: The caller must pass a +1 object (or nil).
    unsafe fn take(object: Id, error: GpuError) -> Result<Self, GpuError> {
        check(object, error).map(Self)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: Each successful create, new or alloc/init transfers one retain.
        unsafe { objc_release(self.0) }
    }
}

fn check(object: Id, error: GpuError) -> Result<Id, GpuError> {
    (!object.is_null()).then_some(object).ok_or(error)
}

fn class(name: &CStr) -> Result<Id, GpuError> {
    // SAFETY: Runtime classes are process-lifetime objects.
    check(
        unsafe { objc_getClass(name.as_ptr()) },
        GpuError::RuntimeUnavailable,
    )
}

struct Context {
    device: Owned,
    queue: Owned,
    name: String,
}

// SAFETY: MTLDevice and MTLCommandQueue can be used across threads. The mutex
// serializes access and no per-call objects or buffer pointers are stored here.
unsafe impl Send for Context {}

static CONTEXT: Mutex<Option<Context>> = Mutex::new(None);

fn with_context<T>(
    recheck: bool,
    run: impl FnOnce(&Context) -> Result<T, GpuError>,
) -> Result<T, GpuError> {
    // SAFETY: Pool is a local guard, outside all Objective-C temporaries.
    let _pool = Pool(unsafe { objc_autoreleasePoolPush() });
    let mut slot = CONTEXT.lock().map_err(|_| GpuError::Initialization)?;
    let verify = recheck || slot.is_none();
    let context = match slot.take() {
        Some(context) => context,
        None => Context::new()?,
    };
    if verify {
        // Non-square, unaligned shapes catch stride and transpose mistakes.
        let product = context.multiply(
            &[1., 2., -1., -2., 0., 3.],
            &[
                1., 3., -2., 2., -1., 1., -3., 0., 1., 1., 1., 1., 2., 1., -1.,
            ],
            3,
            5,
        )?;
        if product != [9., -1., -4., 2., 5., -8., -1., 9., 1., -7.] {
            return Err(GpuError::Verification);
        }
    }
    // A failed command drops the context so the next request can retry.
    let result = run(&context)?;
    *slot = Some(context);
    Ok(result)
}

pub(super) fn probe() -> Result<String, GpuError> {
    with_context(true, |context| Ok(context.name.clone()))
}

pub(super) fn linear(
    input: &[f32],
    weight: &[f32],
    in_dim: usize,
    out_dim: usize,
) -> Result<Vec<f32>, GpuError> {
    with_context(false, |context| {
        context.multiply(input, weight, in_dim, out_dim)
    })
}

impl Context {
    fn new() -> Result<Self, GpuError> {
        // SAFETY: Both constructors return retained objects. The UTF-8 string is
        // copied while the device and the enclosing autorelease pool are live.
        unsafe {
            let device = Owned::take(MTLCreateSystemDefaultDevice(), GpuError::NoGpu)?;
            if MPSSupportsMTLDevice(device.0) == ObjcBool::from(false) {
                return Err(GpuError::Unsupported);
            }
            let queue = Owned::take(
                msg!(device.0, c"newCommandQueue" -> Id),
                GpuError::Initialization,
            )?;
            let name = check(msg!(device.0, c"name" -> Id), GpuError::Initialization)?;
            let utf8 = msg!(name, c"UTF8String" -> *const c_char);
            if utf8.is_null() {
                return Err(GpuError::Initialization);
            }
            let name: String = CStr::from_ptr(utf8)
                .to_string_lossy()
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
            Ok(Self {
                device,
                queue,
                name,
            })
        }
    }

    fn matrix(
        &self,
        rows: usize,
        columns: usize,
        values: Option<&[f32]>,
    ) -> Result<Matrix, GpuError> {
        let row_bytes = columns
            .checked_mul(size_of::<f32>())
            .ok_or(GpuError::InvalidShape)?;
        let bytes = row_bytes.checked_mul(rows).ok_or(GpuError::InvalidShape)?;
        if bytes == 0 || bytes > isize::MAX as usize {
            return Err(GpuError::InvalidShape);
        }
        // SAFETY: MPS accepts any row stride in whole elements. Metal makes a
        // synchronous copy of exactly the supplied slice, or allocates output.
        unsafe {
            let buffer = match values {
                Some(slice) if size_of_val(slice) == bytes => msg!(
                    self.device.0, c"newBufferWithBytes:length:options:" -> Id,
                    *const c_void => slice.as_ptr().cast(), usize => bytes, usize => STORAGE_MODE_SHARED,
                ),
                Some(_) => return Err(GpuError::InvalidShape),
                None => msg!(
                    self.device.0, c"newBufferWithLength:options:" -> Id,
                    usize => bytes, usize => STORAGE_MODE_SHARED,
                ),
            };
            let buffer = Owned::take(buffer, GpuError::Allocation)?;
            let descriptor = check(
                msg!(
                    class(c"MPSMatrixDescriptor")?, c"matrixDescriptorWithRows:columns:rowBytes:dataType:" -> Id,
                    usize => rows, usize => columns, usize => row_bytes, u32 => MPS_DATA_TYPE_FLOAT32,
                ),
                GpuError::Allocation,
            )?;
            let matrix = msg!(class(c"MPSMatrix")?, c"alloc" -> Id);
            let object = Owned::take(
                msg!(
                    matrix, c"initWithBuffer:descriptor:" -> Id, Id => buffer.0, Id => descriptor,
                ),
                GpuError::Allocation,
            )?;
            Ok(Matrix { object, buffer })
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
        let left = self.matrix(rows, in_dim, Some(input))?;
        let right = self.matrix(out_dim, in_dim, Some(weight))?;
        let result = self.matrix(rows, out_dim, None)?;
        // SAFETY: All three descriptors match their allocations. The right
        // operand is stored as [out_dim, in_dim] and transposed by the kernel.
        // All resources remain live through waitUntilCompleted. Shared storage
        // is CPU-coherent at that boundary, and contains rows * out_dim floats.
        unsafe {
            let kernel = msg!(class(c"MPSMatrixMultiplication")?, c"alloc" -> Id);
            let kernel = Owned::take(
                msg!(
                    kernel, c"initWithDevice:transposeLeft:transposeRight:resultRows:resultColumns:interiorColumns:alpha:beta:" -> Id,
                    Id => self.device.0, ObjcBool => ObjcBool::from(false), ObjcBool => ObjcBool::from(true),
                    usize => rows, usize => out_dim, usize => in_dim, f64 => 1.0, f64 => 0.0,
                ),
                GpuError::Build,
            )?;
            let command = check(
                msg!(self.queue.0, c"commandBuffer" -> Id),
                GpuError::Execution,
            )?;
            msg!(
                kernel.0, c"encodeToCommandBuffer:leftMatrix:rightMatrix:resultMatrix:" -> (),
                Id => command, Id => left.object.0, Id => right.object.0, Id => result.object.0,
            );
            msg!(command, c"commit" -> ());
            msg!(command, c"waitUntilCompleted" -> ());
            if msg!(command, c"status" -> usize) != COMMAND_BUFFER_COMPLETED
                || !msg!(command, c"error" -> Id).is_null()
            {
                return Err(GpuError::Execution);
            }
            let contents = msg!(result.buffer.0, c"contents" -> *const f32);
            if contents.is_null() || !contents.is_aligned() {
                return Err(GpuError::Execution);
            }
            Ok(std::slice::from_raw_parts(contents, rows * out_dim).to_vec())
        }
    }
}

struct Matrix {
    object: Owned,
    buffer: Owned,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a Metal device with MPS support"]
    fn concurrent_products_match_exact_fp32_reference() {
        // Small dyadic values keep each multiply and partial sum exact in f32.
        std::thread::scope(|scope| {
            for (rows, inner, columns) in [(1, 1, 1), (7, 11, 5), (1, 410, 64), (3, 1584, 17)] {
                scope.spawn(move || {
                    let values = |n, k| {
                        (0..n)
                            .map(|i: usize| ((i * k % 17) as f32 - 8.) / 8.)
                            .collect::<Vec<_>>()
                    };
                    let input = values(rows * inner, 3);
                    let weight = values(columns * inner, 5);
                    let result = linear(&input, &weight, inner, columns).unwrap();
                    assert_eq!(result.len(), rows * columns);
                    for (i, row) in input.chunks_exact(inner).enumerate() {
                        for (j, w) in weight.chunks_exact(inner).enumerate() {
                            let dot: f32 = row.iter().zip(w).map(|(x, y)| x * y).sum();
                            assert_eq!(result[i * columns + j], dot);
                        }
                    }
                });
            }
        });
    }
}
