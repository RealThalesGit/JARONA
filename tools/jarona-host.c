/* Minimal dynamic Android host for --runtime-host. The Android linker
 * loads the Gadget before main. Build for the same ABI as the Gadget. */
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
    while (seconds)
        seconds = sleep((unsigned int)seconds);
    return 0;
}
