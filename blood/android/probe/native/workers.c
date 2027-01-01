// The thread the application's workers live on.
#include <pthread.h>
#include <stdint.h>

void cn_android_workers(uint64_t handle);

static void *run(void *handle) {
    cn_android_workers((uint64_t)(uintptr_t)handle);
    return NULL;
}

void cna_spawn_workers(uint64_t handle) {
    pthread_t thread;
    if (!pthread_create(&thread, NULL, run, (void *)(uintptr_t)handle)) pthread_detach(thread);
}
