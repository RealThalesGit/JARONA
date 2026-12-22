/* Minimal host for --runtime-host: a process that loads the Gadget named by
 * JARONA_GADGET and waits. LD_PRELOAD is not enough: Termux removes it when
 * a 64-bit program starts a 32-bit one. Build for the ABI of the Gadget. */
#include <dlfcn.h>
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--check") == 0) {
        printf("jarona-host: %zu-bit OK\n", sizeof(void *) * CHAR_BIT);
        return 0;
    }
    if (argc != 2 || argv[1][0] < '0' || argv[1][0] > '9') {
        fprintf(stderr,
                "jarona-host produces no output by itself: JARONA starts it to load a Frida gadget.\n"
                "  jarona-decompile --runtime -d --runtime-host %s SCRIPT\n"
                "  %s --check    test that it runs here\n",
                argv[0], argv[0]);
        return 2;
    }
    char *end;
    errno = 0;
    unsigned long seconds = strtoul(argv[1], &end, 10);
    if (errno || *end || seconds > UINT_MAX)
        return 2;
    /* JARONA looks for this name in the file: older hosts lack it */
    const char *gadget = getenv("JARONA_GADGET");
    if (gadget && !dlopen(gadget, RTLD_NOW | RTLD_GLOBAL)) {
        fprintf(stderr, "jarona-host: cannot load the gadget: %s\n", dlerror());
        return 3;
    }
    while (seconds)
        seconds = sleep((unsigned int)seconds);
    return 0;
}
