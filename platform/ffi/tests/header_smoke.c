#include "emberfall_c.h"

#include <stdio.h>

int main(int argc, char** argv) {
    printf("ef_abi_version=%u\n", (unsigned)ef_abi_version());
    printf("ef_version_string=%s\n", ef_version_string());
    if (ef_abi_version() != EF_ABI_VERSION) {
        fprintf(stderr, "ABI version mismatch\n");
        return 1;
    }

    /* Phase 0 error-path check: null arguments are rejected without throwing. */
    ef_status status = ef_runtime_create(NULL, NULL);
    printf("null-arg create status=%d error=%s\n", (int)status, ef_last_error());
    if (status != EF_STATUS_INVALID_ARGUMENT) {
        fprintf(stderr, "null-argument create did not return EF_STATUS_INVALID_ARGUMENT\n");
        return 1;
    }

    /* An empty ef_bytes span must be a safe no-op for ef_bytes_free. */
    {
        ef_bytes empty = { NULL, 0 };
        ef_bytes_free(empty);
    }

    if (argc <= 1) return 0;

    ef_runtime* runtime = NULL;
    status = ef_runtime_create(argv[1], &runtime);
    printf("ef_runtime_create status=%d runtime=%p error=%s\n",
           (int)status, (void*)runtime, ef_last_error());
    if (status != EF_STATUS_OK || runtime == NULL) return 1;

    ef_runtime* fork = NULL;
    status = ef_runtime_fork(runtime, &fork);
    printf("ef_runtime_fork status=%d runtime=%p error=%s\n",
           (int)status, (void*)fork, ef_last_error());
    if (status != EF_STATUS_OK || fork == NULL) {
        ef_runtime_free(runtime);
        return 1;
    }

    ef_runtime_free(fork);
    ef_runtime_free(runtime);
    ef_runtime_free(NULL); /* NULL must be a safe no-op. */
    printf("header smoke OK\n");
    return 0;
}
