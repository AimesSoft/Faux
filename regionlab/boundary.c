#include <libproc.h>
#include <mach/mach_time.h>
#include <pthread/qos.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

typedef void Entry(uint32_t *);
typedef void Sample(uint32_t *, Entry **, uint64_t, uint64_t);
extern Entry native_entry, interp_stub;
extern Sample outer_open, outer_native, outer_empty, inner_open, inner_native, inner_empty;

static uint64_t cycles(void) {
    struct rusage_info_v4 usage;
    if (proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t *)&usage)) abort();
    return usage.ri_cycles;
}

int main(int argc, char **argv) {
    if (argc != 4) return 1;
    int inner = atoi(argv[1]), native = atoi(argv[2]), reverse = atoi(argv[3]);
    Entry *entry = native ? native_entry : interp_stub;
    Sample *base = inner ? (native ? inner_native : inner_empty) : (native ? outer_native : outer_empty);
    Sample *open = inner ? inner_open : outer_open;
    if (pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0)) abort();
    uint64_t rounds = 3000000, trips = 8;
    mach_timebase_info_data_t scale;
    mach_timebase_info(&scale);
    for (int phase = -4; phase < 8; ++phase) {
        uint32_t frame[2] = {0};
        int selected = ((phase & 3) == 1 || (phase & 3) == 2) ^ reverse;
        uint64_t calls = rounds;
        uint64_t start = cycles(), tick = mach_absolute_time();
        (selected ? open : base)(frame, &entry, calls, trips);
        uint64_t elapsed = mach_absolute_time() - tick, used = cycles() - start;
        if (frame[1] != calls * trips || frame[0] != calls * native * (inner ? trips : 1)) abort();
        if (phase >= 0) printf("%d %.0f %llu\n", selected, (double)elapsed * scale.numer / scale.denom, used);
    }
}
