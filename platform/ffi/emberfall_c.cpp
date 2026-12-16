#include "emberfall_c.h"

#include "nnn/runtime_context.hpp"

#include <cstdlib>
#include <exception>
#include <filesystem>
#include <memory>
#include <string>
#include <utility>

// Phase 0 opaque runtime handle: a shared reference to the core context so
// forks and (Phase 1) sessions can share it safely.
struct ef_runtime {
    std::shared_ptr<nnn::RuntimeContext> context;
};

namespace {

thread_local std::string g_last_error;

void clear_error() { g_last_error.clear(); }

ef_status fail(ef_status status, const std::string& message) {
    g_last_error = message;
    return status;
}

} // namespace

extern "C" {

uint32_t ef_abi_version(void) {
    return EF_ABI_VERSION;
}

const char* ef_version_string(void) {
    return "emberfall-c/1 phase0";
}

ef_status ef_runtime_create(const char* utf8_root, ef_runtime** out) {
    clear_error();
    if (utf8_root == nullptr || out == nullptr)
        return fail(EF_STATUS_INVALID_ARGUMENT, "ef_runtime_create: null argument");
    *out = nullptr;
    try {
        // RuntimeContext reads optional defaults from the directory and falls
        // back to built-in values for missing files; an empty directory is a
        // valid root.
        auto context = std::make_shared<nnn::RuntimeContext>(std::filesystem::u8path(utf8_root));
        auto handle = std::make_unique<ef_runtime>();
        handle->context = std::move(context);
        *out = handle.release();
        return EF_STATUS_OK;
    } catch (const std::exception& error) {
        return fail(EF_STATUS_EXCEPTION, std::string("ef_runtime_create: ") + error.what());
    } catch (...) {
        return fail(EF_STATUS_UNKNOWN, "ef_runtime_create: unknown exception");
    }
}

ef_status ef_runtime_fork(const ef_runtime* runtime, ef_runtime** out) {
    clear_error();
    if (runtime == nullptr || runtime->context == nullptr || out == nullptr)
        return fail(EF_STATUS_INVALID_ARGUMENT, "ef_runtime_fork: null argument");
    *out = nullptr;
    try {
        auto context = runtime->context->fork();
        auto handle = std::make_unique<ef_runtime>();
        handle->context = std::move(context);
        *out = handle.release();
        return EF_STATUS_OK;
    } catch (const std::exception& error) {
        return fail(EF_STATUS_EXCEPTION, std::string("ef_runtime_fork: ") + error.what());
    } catch (...) {
        return fail(EF_STATUS_UNKNOWN, "ef_runtime_fork: unknown exception");
    }
}

void ef_runtime_free(ef_runtime* runtime) {
    delete runtime; // deleting nullptr is well-defined
}

const char* ef_last_error(void) {
    return g_last_error.c_str();
}

void ef_bytes_free(ef_bytes bytes) {
    // Convention (see emberfall_c.h): spans handed out by this facade are
    // malloc-compatible allocations. A null span is a safe no-op. Borrowed
    // pointers such as ef_last_error() must never reach this function.
    if (bytes.data == nullptr) return;
    std::free(const_cast<uint8_t*>(bytes.data));
}

} // extern "C"
