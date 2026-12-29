/* Use the same header and ownership contract as Engine.swift. */
#include "Faux.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static void expect(char **paths, const char *request, const char *result) {
    char *reply = faux_apple_request(request, paths[0], paths[1], paths[2]);
    if (!strstr(reply, result)) {
        fprintf(stderr, "unexpected reply to %s\n%s\n", request, reply);
        assert(0);
    }
    faux_apple_free(reply);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    expect(argv + 1, "{\"op\":\"load\",\"enabled\":[]}", "\"frame\":0");
    expect(argv + 1, "{", "\"errors\":[");
    expect(argv + 1, "{\"op\":\"step\"}", "\"frame\":1");
    expect(argv + 1, "{\"op\":\"load\",\"enabled\":[\"source\",\"normalize\",\"monitor\"]}", "\"value\":27");
    puts("faux_apple_request passed");
}
