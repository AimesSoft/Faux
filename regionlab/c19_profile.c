#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

__attribute__((constructor)) static void record_base(void) {
    Dl_info info;
    if (!dladdr((void *)record_base,&info)) abort();
    FILE *out=fopen(getenv("C19_BASE"),"w");
    if (!out) abort();
    fprintf(out,"%p\n",info.dli_fbase);
    fclose(out);
}
