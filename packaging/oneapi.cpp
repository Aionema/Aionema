// Private C ABI for the Linux x86-64 oneAPI image. Rust serializes calls,
// bounds all three tensors and rechecks the kernel after any error.
#include <sycl/sycl.hpp>

#include <algorithm>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>

namespace {
enum Status { ok, no_gpu, initialization, allocation, execution, build };

// Keep only the selected queue. No host buffers or model data outlive a call.
std::atomic<bool> async_error{false};
std::unique_ptr<sycl::queue> active;

bool select_gpu() {
    for (const auto &device : sycl::device::get_devices(sycl::info::device_type::gpu)) {
        if (device.get_backend() != sycl::backend::ext_oneapi_level_zero ||
            device.get_info<sycl::info::device::vendor_id>() != 0x8086)
            continue;
        active = std::make_unique<sycl::queue>(device, [](sycl::exception_list errors) {
            if (errors.size() != 0)
                async_error = true;
        });
        return true;
    }
    return false;
}

void project(const float *x, const float *w, float *y, uint32_t rows, uint32_t d,
             uint32_t n) {
    // Rust may share either read-only slice with another inference. Copy via
    // iterator constructors so SYCL never assumes exclusive access to them.
    sycl::buffer<float, 1> input{x, x + rows * d};
    sycl::buffer<float, 1> weight{w, w + n * d};
    sycl::buffer<float, 1> output{y, sycl::range<1>{rows * n}};
    active->submit([&](sycl::handler &h) {
        sycl::accessor a{input, h, sycl::read_only};
        sycl::accessor b{weight, h, sycl::read_only};
        sycl::accessor c{output, h, sycl::write_only, sycl::no_init};
        h.parallel_for(sycl::range<2>{rows, n}, [=](sycl::id<2> pos) {
            float sum = 0.0f;
            for (uint32_t k = 0; k < d; ++k)
                sum += a[pos[0] * d + k] * b[pos[1] * d + k];
            c[pos[0] * n + pos[1]] = sum;
        });
    });
    active->wait_and_throw();
    // Destruction synchronizes the output copy back to y.
}
} // namespace

extern "C" int aionema_oneapi_project_v1(const float *x, const float *w, float *y,
                                         uint32_t rows, uint32_t d, uint32_t n,
                                         char *name, std::size_t capacity) noexcept {
    Status failure = initialization;
    try {
        async_error = false;
        if (!active && !select_gpu())
            return no_gpu;
        if (capacity > 0) {
            const auto label = active->get_device().get_info<sycl::info::device::name>();
            const auto count = std::min(label.size(), capacity - 1);
            std::copy_n(label.data(), count, name);
            name[count] = '\0';
        }
        failure = execution;
        project(x, w, y, rows, d, n);
        active->throw_asynchronous();
        if (!async_error)
            return ok;
    } catch (const std::bad_alloc &) {
        failure = allocation;
    } catch (const sycl::exception &error) {
        if (error.code() == sycl::errc::memory_allocation)
            failure = allocation;
        if (error.code() == sycl::errc::build)
            failure = build;
    } catch (...) {
        // Never propagate exceptions or driver messages through the C ABI.
    }
    active.reset();
    return failure;
}
