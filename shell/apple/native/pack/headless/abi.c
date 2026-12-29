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

static char *snapshot(char **paths) {
    return faux_apple_request("{\"op\":\"step\",\"frames\":0}", paths[0], paths[1], paths[2]);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    expect(argv + 1, "{\"op\":\"load\",\"enabled\":[]}", "\"frame\":0");
    expect(argv + 1, "{", "\"errors\":[");
    expect(argv + 1, "{\"op\":\"step\"}", "\"frame\":1");
    expect(argv + 1, "{\"op\":\"load\",\"enabled\":[\"source\",\"normalize\",\"monitor\"]}", "\"value\":27");
    expect(argv + 1, "{\"op\":\"step\"}", "\"frame\":1");
    char *before = snapshot(argv + 1);
    assert(strstr(before, "\"value\":27"));
    /* A valid extension faults only after it invokes the original setup. */
    expect(argv + 1, "{\"op\":\"load\",\"enabled\":[\"broken\"]}", "DivideZero");
    char *after = snapshot(argv + 1);
    assert(strcmp(before, after) == 0);
    faux_apple_free(before);
    faux_apple_free(after);
    expect(argv + 1, "{\"op\":\"step\"}", "\"frame\":2");
    expect(argv + 1, "{\"op\":\"load\",\"enabled\":[]}", "\"frame\":0");
    puts("faux_apple_request passed");
}
