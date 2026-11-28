#include <libproc.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
void lab_counts(uint64_t *out) {
    struct rusage_info_v4 counts;
    if(proc_pid_rusage(getpid(), RUSAGE_INFO_V4,(rusage_info_t *)&counts)) {perror("进程计数失败");abort();}
    out[0]=counts.ri_instructions;out[1]=counts.ri_cycles;
}
