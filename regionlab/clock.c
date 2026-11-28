#include <time.h>
#include <stdint.h>

uint64_t region_clock(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }
