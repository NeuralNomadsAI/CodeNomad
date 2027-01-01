// Emulator only. Blood 0.0.30 asks the machine for its futex syscall number at run time
// (std/rt/futex.blood). Under x86_64's arm64 translation it hears "x86_64", calls 202, which is
// `accept` on arm64, and seccomp kills the process. This answers what an arm64 phone answers. Hidden:
// only this library's own calls see it.
#include <dlfcn.h>
#include <sys/auxv.h>

__attribute__((visibility("hidden"))) unsigned long getauxval(unsigned long type) {
    if (type == AT_PLATFORM) return (unsigned long)"aarch64";
    unsigned long (*real)(unsigned long) = (unsigned long (*)(unsigned long))dlsym(RTLD_DEFAULT, "getauxval");
    return real ? real(type) : 0;
}
