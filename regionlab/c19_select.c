#include <stdlib.h>

int active;
__attribute__((constructor)) static void select_case(void) {
    active=atoi(getenv("REGIONLAB_KIND"));
}
