#include <dlfcn.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/time.h>
#include <sys/ucontext.h>

static uintptr_t pcs[32000];
static volatile sig_atomic_t used;
static const char *output;

static void record_pc(int signal_number, siginfo_t *info, void *context) {
    ucontext_t *state = context;
    if (used < sizeof(pcs) / sizeof(*pcs))
        pcs[used++] = state->uc_mcontext->__ss.__pc;
}

void bench_begin(void) {
    output = getenv("FAUX_PC_LOG");
    if (!output) return;
    struct sigaction action = {.sa_sigaction = record_pc, .sa_flags = SA_SIGINFO};
    sigemptyset(&action.sa_mask);
    if (sigaction(SIGALRM, &action, NULL)) abort();
    struct itimerval timer = {{0, 997}, {0, 997}};
    if (setitimer(ITIMER_REAL, &timer, NULL)) abort();
}

void bench_end(void) {
    if (!output) return;
    struct itimerval timer = {0};
    if (setitimer(ITIMER_REAL, &timer, NULL)) abort();
    FILE *file = fopen(output, "w");
    if (!file) abort();
    Dl_info image, main_image;
    dladdr(bench_end, &main_image);
    for (int index = 0; index < used; index++) {
        if (!dladdr((void *)pcs[index], &image)) fprintf(file, "?\n");
        else if (image.dli_fbase == main_image.dli_fbase)
            fprintf(file, "0x%lx\n", pcs[index] - (uintptr_t)image.dli_fbase);
        else fprintf(file, "%s:%s\n", image.dli_fname, image.dli_sname ? image.dli_sname : "?");
    }
    fclose(file);
}
