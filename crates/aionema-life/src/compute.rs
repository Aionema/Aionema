//! Optional, synchronous GPU projections for local inference.
//!
//! CPU is the default. A host must explicitly enter a scope on the thread
//! running inference. Keep replay, state transitions and CPU reference checks
//! outside enabled scopes. No tensors, request errors or mode flags are shared
//! between scopes. A backend may reuse its system device and compiled kernel.

use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[cfg(any(
    all(target_arch = "x86_64", windows),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
mod blas;
#[cfg(target_os = "macos")]
mod mps;
#[cfg(all(feature = "ethos5m", any(target_os = "macos", target_os = "linux")))]
mod mps_bridge;
#[cfg(all(feature = "ethos5m", target_os = "macos"))]
pub use mps_bridge::serve_mps;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod oneapi;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod opencl;

/// The requested API. Auto prefers native GPU libraries, then OpenCL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuBackend {
    #[default]
    Auto,
    OpenCl,
    Mps,
    Cuda,
    Rocm,
    #[serde(rename = "oneapi", alias = "one")]
    OneApi,
}

impl GpuBackend {
    /// Parse an operator's device preference. Unset or off means CPU.
    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "auto" => Some(Self::Auto),
            "mps" => Some(Self::Mps),
            "cuda" => Some(Self::Cuda),
            "rocm" => Some(Self::Rocm),
            "opencl" => Some(Self::OpenCl),
            "one" | "oneapi" => Some(Self::OneApi),
            _ => None,
        }
    }
}

/// Stable, data-free diagnostics. Driver logs and inputs never enter a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuError {
    Unsupported,
    RuntimeUnavailable,
    NoGpu,
    Initialization,
    Build,
    Allocation,
    Execution,
    InvalidShape,
    NonFinite,
    Verification,
}

impl GpuError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::RuntimeUnavailable => "runtime_unavailable",
            Self::NoGpu => "no_gpu",
            Self::Initialization => "initialization",
            Self::Build => "build",
            Self::Allocation => "allocation",
            Self::Execution => "execution",
            Self::InvalidShape => "invalid_shape",
            Self::NonFinite => "non_finite",
            Self::Verification => "verification",
        }
    }
}

/// A single scope's work, excluding probes and any nested scopes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputeReport {
    pub requested: bool,
    /// The backend that returned usable results. None for CPU-only scopes.
    pub backend: Option<GpuBackend>,
    /// Successful matrix products, including any before a later failure.
    pub gpu_ops: u64,
    /// First reason the caller needed to resume CPU execution.
    pub fallback: Option<GpuError>,
}

#[derive(Clone, Copy, Default)]
struct Scope {
    preference: GpuBackend,
    report: ComputeReport,
}

thread_local! {
    static CURRENT: Cell<Scope> = Cell::default();
}

/// Run a synchronous inference with automatic device selection.
pub fn with_device<T>(enabled: bool, f: impl FnOnce() -> T) -> (T, ComputeReport) {
    with_backend(enabled, GpuBackend::Auto, f)
}

/// Select a backend for this thread only. Opening a scope does no device work.
/// An explicit backend never silently selects another GPU API. Nested scopes
/// restore their parent on return or panic. Spawned threads start in CPU mode.
pub fn with_backend<T>(
    enabled: bool,
    backend: GpuBackend,
    f: impl FnOnce() -> T,
) -> (T, ComputeReport) {
    struct Restore(Scope);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0);
        }
    }
    let _restore = Restore(CURRENT.replace(Scope {
        preference: backend,
        report: ComputeReport {
            requested: enabled,
            ..ComputeReport::default()
        },
    }));
    (f(), CURRENT.get().report)
}

/// Check the system device with synthetic FP32 data, without entering a scope.
pub fn probe() -> Result<String, GpuError> {
    probe_for(GpuBackend::Auto).map(|(_, name)| name)
}

/// Return the verified API and device name without counting a model operation.
pub fn probe_for(backend: GpuBackend) -> Result<(GpuBackend, String), GpuError> {
    dispatch(backend, |driver| (driver.probe)())
}

type Product = fn(&[f32], &[f32], usize, usize) -> Result<Vec<f32>, GpuError>;

struct Driver {
    backend: GpuBackend,
    probe: fn() -> Result<String, GpuError>,
    linear: Product,
}

// Keep discovery and inference in the same preference order.
const DRIVERS: &[Driver] = &[
    #[cfg(target_os = "macos")]
    Driver {
        backend: GpuBackend::Mps,
        probe: mps::probe,
        linear: mps::linear,
    },
    #[cfg(any(
        all(target_arch = "x86_64", windows),
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    Driver {
        backend: GpuBackend::Cuda,
        probe: blas::cuda::probe,
        linear: blas::cuda::linear,
    },
    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    Driver {
        backend: GpuBackend::Rocm,
        probe: blas::rocm::probe,
        linear: blas::rocm::linear,
    },
    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    Driver {
        backend: GpuBackend::OneApi,
        probe: oneapi::probe,
        linear: oneapi::linear,
    },
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    Driver {
        backend: GpuBackend::OpenCl,
        probe: opencl::probe,
        linear: opencl::linear,
    },
    #[cfg(all(target_os = "linux", feature = "ethos5m"))]
    Driver {
        backend: GpuBackend::Mps,
        probe: mps_bridge::probe,
        linear: mps_bridge::linear,
    },
];

fn configured(driver: &Driver) -> bool {
    // Do not open a host connection on an ordinary Linux deployment.
    if cfg!(target_os = "linux") && driver.backend == GpuBackend::Mps {
        return std::env::var_os("AIONEMA_MPS_DIR").is_some_and(|s| !s.is_empty());
    }
    true
}

/// Configured backends in automatic preference order. Availability
/// still requires a successful probe on this particular machine.
pub fn backends() -> impl Iterator<Item = GpuBackend> {
    DRIVERS
        .iter()
        .filter(|driver| configured(driver))
        .map(|driver| driver.backend)
}

fn dispatch<T>(
    backend: GpuBackend,
    run: impl Fn(&Driver) -> Result<T, GpuError>,
) -> Result<(GpuBackend, T), GpuError> {
    // Keep the first device error in preference order. A missing secondary
    // runtime should never obscure an actual verification or execution error.
    let priority = |error| match error {
        GpuError::Unsupported => 0,
        GpuError::RuntimeUnavailable => 1,
        GpuError::NoGpu => 2,
        _ => 3,
    };
    let mut reason = GpuError::Unsupported;
    for driver in DRIVERS {
        if (backend != GpuBackend::Auto && backend != driver.backend) || !configured(driver) {
            continue;
        }
        match run(driver) {
            Ok(value) => return Ok((driver.backend, value)),
            Err(error) if priority(error) > priority(reason) => reason = error,
            Err(_) => (),
        }
    }
    Err(reason)
}

/// Try `X[rows, in_dim] × W[out_dim, in_dim]ᵀ` in FP32, without bias. All data
/// are contiguous row-major. On None, compute this projection on the CPU.
/// The first success pins that API. A failure after pinning (or exhaustion of
/// all candidates) disables GPU attempts for the rest of the current scope.
pub fn linear(input: &[f32], weight: &[f32], in_dim: usize, out_dim: usize) -> Option<Vec<f32>> {
    let mut scope = CURRENT.get();
    let report = &mut scope.report;
    if !report.requested || report.fallback.is_some() {
        return None;
    }
    let selected = report.backend.unwrap_or(scope.preference);
    let result = validate(input, weight, in_dim, out_dim).and_then(|len| {
        dispatch(selected, |driver| {
            let out = (driver.linear)(input, weight, in_dim, out_dim)?;
            if out.len() != len {
                return Err(GpuError::Verification);
            }
            if !out.iter().all(|v| v.is_finite()) {
                return Err(GpuError::NonFinite);
            }
            Ok(out)
        })
    });
    let out = match result {
        Ok((backend, out)) => {
            report.backend = Some(backend);
            report.gpu_ops = report.gpu_ops.saturating_add(1);
            Some(out)
        }
        Err(error) => {
            report.fallback = Some(error);
            None
        }
    };
    CURRENT.set(scope);
    out
}

fn validate(input: &[f32], weight: &[f32], d: usize, n: usize) -> Result<usize, GpuError> {
    let len = shape(input.len(), weight.len(), d, n)?;
    if !input.iter().chain(weight).all(|v| v.is_finite()) {
        return Err(GpuError::NonFinite);
    }
    Ok(len)
}

fn shape(x: usize, w: usize, d: usize, n: usize) -> Result<usize, GpuError> {
    // Limit host and device allocations to 16 MiB per tensor, and bound
    // kernel work independently. All device indices fit a 32-bit uint.
    const MAX_ELEMENTS: usize = 1 << 22;
    let m = x.checked_div(d).ok_or(GpuError::InvalidShape)?;
    if ![m, d, n].iter().all(|x| (1..=4096).contains(x))
        || x != m * d
        || w != n * d
        || x.max(w).max(m * n) > MAX_ELEMENTS
        || (m * n) as u64 * d as u64 > 1 << 30
    {
        return Err(GpuError::InvalidShape);
    }
    Ok(m * n)
}

#[cfg(test)]
mod tests;
