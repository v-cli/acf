/* Linux test shim scoped to the synthetic CLI child and its test paths. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

/* The stop apply has no other expected sleep; SQLite calls this on BUSY. */
int nanosleep(const struct timespec *request, struct timespec *remaining) {
    int (*real_nanosleep)(const struct timespec *, struct timespec *) =
        dlsym(RTLD_NEXT, "nanosleep");
    static int paused;
    if (getenv("ACF_TEST_STOP_BUSY") && !paused) {
        paused = 1;
        raise(SIGSTOP);
    }
    return real_nanosleep(request, remaining);
}

static int fd_path(int fd, char path[PATH_MAX]) {
    char proc[64];
    snprintf(proc, sizeof(proc), "/proc/self/fd/%d", fd);
    ssize_t length = readlink(proc, path, PATH_MAX - 1);
    if (length < 0 || length == PATH_MAX - 1) return 0;
    path[length] = '\0';
    return 1;
}

static int synced_state;

/* Skip the registry header probe; pause only after a private DB sync. */
int close(int fd) {
    int (*real_close)(int) = dlsym(RTLD_NEXT, "close");
    const char *registry = getenv("ACF_TEST_PAUSE_REGISTRY_CLOSE");
    char path[PATH_MAX];
    static int paused;
    int pause = !paused && synced_state && registry && fd_path(fd, path) && strcmp(path, registry) == 0;
    int rc = real_close(fd);
    if (rc == 0 && pause) {
        paused = 1;
        raise(SIGSTOP);
    }
    return rc;
}

int fsync(int fd) {
    int (*real_fsync)(int) = dlsym(RTLD_NEXT, "fsync");
    const char *dir = getenv("ACF_TEST_SNAPSHOT_DIR");
    const char *fault = getenv("ACF_TEST_SNAPSHOT_FAULT");
    const char *state = getenv("ACF_TEST_PRIVATE_DB");
    const char *journal = getenv("ACF_TEST_PAUSE_PRIVATE_JOURNAL");
    char path[PATH_MAX];
    if ((!dir && !state && !journal) || !fd_path(fd, path)) return real_fsync(fd);
    /* In DELETE mode the rollback journal is synced before the private DB commits. */
    if (journal && strcmp(path, journal) == 0) raise(SIGSTOP);
    if (state && strcmp(path, state) == 0) {
        int rc = real_fsync(fd);
        if (rc == 0) synced_state = 1;
        return rc;
    }
    if (!dir || !fault) return real_fsync(fd);
    int is_parent = strcmp(path, dir) == 0;
    size_t prefix = strlen(dir);
    int is_temp = strncmp(path, dir, prefix) == 0 &&
        strncmp(path + prefix, "/.acf-tmp-", sizeof("/.acf-tmp-") - 1) == 0;
    if (is_temp && strcmp(fault, "temp-enospc") == 0) {
        errno = ENOSPC;
        return -1;
    }
    if (is_parent && strcmp(fault, "dir-eio") == 0) {
        errno = EIO;
        return -1;
    }
    int rc = real_fsync(fd);
    if (rc == 0 && ((is_temp && strcmp(fault, "pause-before-rename") == 0) ||
                    (is_parent && strcmp(fault, "pause-after-rename") == 0))) {
        raise(SIGSTOP);
    }
    return rc;
}
