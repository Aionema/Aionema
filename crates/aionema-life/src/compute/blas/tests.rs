//! Exercise the real call path with an in-memory implementation of both ABIs.

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Default)]
struct State {
    step: usize,
    fail_at: usize,
    handle: bool,
    allocations: HashMap<Ptr, Vec<f32>>,
    mode: i32,
    ops: (i32, i32),
    round: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn failing() -> bool {
    STATE.with_borrow_mut(|s| {
        s.step += 1;
        s.step == s.fail_at
    })
}

unsafe extern "C" fn count(out: *mut i32) -> i32 {
    unsafe { out.write(1) };
    if failing() { 100 } else { 0 }
}

unsafe extern "C" fn device(out: *mut i32) -> i32 {
    unsafe { out.write(0) };
    i32::from(failing())
}

unsafe extern "C" fn create(out: *mut Ptr) -> i32 {
    if failing() {
        return 1;
    }
    unsafe { out.write(ptr::NonNull::<u8>::dangling().as_ptr().cast()) };
    STATE.with_borrow_mut(|s| s.handle = true);
    0
}

unsafe extern "C" fn destroy(_: Ptr) -> i32 {
    STATE.with_borrow_mut(|s| s.handle = false);
    0
}

unsafe extern "C" fn math_mode(_: Ptr, mode: i32) -> i32 {
    STATE.with_borrow_mut(|s| s.mode = mode);
    i32::from(failing())
}

unsafe extern "C" fn allocate(out: *mut Ptr, bytes: usize) -> i32 {
    if failing() {
        return 1;
    }
    let mut buffer = vec![0f32; bytes / size_of::<f32>()];
    let ptr = buffer.as_mut_ptr().cast();
    STATE.with_borrow_mut(|s| s.allocations.insert(ptr, buffer));
    unsafe { out.write(ptr) };
    0
}

unsafe extern "C" fn free(ptr: Ptr) -> i32 {
    STATE.with_borrow_mut(|s| s.allocations.remove(&ptr));
    0
}

unsafe extern "C" fn copy(dst: Ptr, src: *const c_void, bytes: usize, direction: i32) -> i32 {
    let device = match direction {
        1 => dst,
        2 => src.cast_mut(),
        _ => return 1,
    };
    if failing() || !has_size(device, bytes / size_of::<f32>()) {
        return 1;
    }
    // SAFETY: Host slices in these tests have exactly the requested size.
    unsafe { ptr::copy_nonoverlapping(src.cast::<u8>(), dst.cast::<u8>(), bytes) };
    0
}

fn has_size(ptr: Ptr, len: usize) -> bool {
    STATE.with_borrow(|s| s.allocations.get(&ptr).map(Vec::len) == Some(len))
}

unsafe extern "C" fn sgemm(
    _: Ptr,
    ta: i32,
    tb: i32,
    m: i32,
    n: i32,
    k: i32,
    alpha: *const f32,
    a: *const f32,
    lda: i32,
    b: *const f32,
    ldb: i32,
    beta: *const f32,
    c: *mut f32,
    ldc: i32,
) -> i32 {
    STATE.with_borrow_mut(|s| s.ops = (ta, tb));
    if failing()
        || (lda, ldb, ldc) != (k, k, m)
        || !has_size(a.cast_mut().cast(), (k * m) as usize)
        || !has_size(b.cast_mut().cast(), (k * n) as usize)
        || !has_size(c.cast(), (m * n) as usize)
    {
        return 1;
    }
    let round = STATE.with_borrow(|s| s.round);
    // SAFETY: The three distinct buffers were checked above. Read the host
    // scalar pointers and evaluate column-major SGEMM with A transposed.
    unsafe {
        if *alpha != 1. || *beta != 0. {
            return 1;
        }
        for col in 0..n {
            for row in 0..m {
                let mut sum = 0.;
                for inner in 0..k {
                    sum +=
                        *a.add((row * lda + inner) as usize) * *b.add((col * ldb + inner) as usize);
                }
                *c.add((col * ldc + row) as usize) = if round { sum.round() } else { sum };
            }
        }
    }
    0
}

fn backend(vendor: Vendor) -> Backend {
    let backend = Backend::new(vendor);
    backend.api.get_or_init(|| {
        Ok(Api {
            _libraries: None,
            vendor,
            count,
            device,
            allocate,
            free,
            copy,
            create,
            destroy,
            math_mode,
            sgemm,
        })
    });
    backend
}

fn clean() {
    STATE.with_borrow(|s| {
        assert!(s.allocations.is_empty());
        assert!(!s.handle);
    });
}

#[test]
fn fp32_layout_and_math_mode() {
    for (vendor, mode, ops) in [
        (Vendor::Cuda, 2, (1, 0)),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        (Vendor::Rocm, 0, (112, 111)),
    ] {
        STATE.replace(State::default());
        let backend = backend(vendor);
        let y = backend
            .run(false, |s| {
                s.multiply(
                    &[1., 2., -1., 3., 4., 0.],
                    &[1., 0., 0., 2., 1., -1., 2., 1.],
                    2,
                    4,
                )
            })
            .unwrap();
        assert_eq!(y, [1., 4., -1., 4., -1., 6., -4., 1., 4., 0., 4., 8.]);
        STATE.with_borrow(|s| assert_eq!((s.mode, s.ops), (mode, ops)));
        clean();
    }
}

#[test]
fn failure_releases_every_partial_allocation_and_rechecks_device() {
    let backend = backend(Vendor::Cuda);
    for fail_at in 1..=11 {
        STATE.replace(State {
            fail_at,
            ..State::default()
        });
        let error = backend.run(true, |_| Ok(())).unwrap_err();
        assert_eq!(
            error,
            match fail_at {
                1 => GpuError::NoGpu,
                2..=4 => GpuError::Initialization,
                5 | 7 | 9 => GpuError::Allocation,
                _ => GpuError::Execution,
            }
        );
        clean();
        STATE.replace(State {
            round: true,
            ..State::default()
        });
        assert_eq!(backend.run(false, |_| Ok(())), Err(GpuError::Verification));
        clean();
        STATE.replace(State::default());
        backend.run(false, |_| Ok(())).unwrap();
        clean();
    }
}
