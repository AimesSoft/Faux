#include "faux_host.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <inttypes.h>

static const FauxHostApi *api;
static FauxHost *host;

static FauxSpan span(const char *text) {
    return (FauxSpan){(const uint8_t *)text, strlen(text)};
}

static int equal(FauxBuffer bytes, const char *expected) {
    return bytes.len == strlen(expected) && memcmp(bytes.data, expected, bytes.len) == 0;
}

static uint32_t bonus(void *context, FauxSpan json, FauxWrite write, void *dest) {
    assert(context == host && json.len != 0);
    FauxBuffer busy;
    assert(api->call(host, span("\"status\""), NULL, NULL, &busy) == FAUX_BLOCKED);
    api->release(busy);
    return write(dest, span("5"));
}

static void expect(const char *query, uint32_t code, const char *expected, FauxCallback cb) {
    FauxBuffer result;
    assert(api->call(host, span(query), cb, host, &result) == code);
    if (expected) { assert(equal(result, expected)); }
    api->release(result);
}

static uint64_t begin(void) {
    FauxBuffer result;
    assert(api->call(host, span("{\"begin\":{\"entry\":\"service::step\"}}"), NULL, NULL, &result) == 0);
    char text[40] = {0};
    assert(result.len < sizeof(text));
    memcpy(text, result.data, result.len);
    api->release(result);
    return strtoull(text, NULL, 10);
}

int main(int argc, char **argv) {
    assert(argc == 2 && faux_host_api(2) == NULL);
    api = faux_host_api(1);
    assert(api && api->version == 1 && api->size >= sizeof(*api));
    FILE *file = fopen(argv[1], "rb");
    assert(file && fseek(file, 0, SEEK_END) == 0);
    long size = ftell(file);
    assert(size > 0);
    rewind(file);
    uint8_t *bytes = malloc((size_t)size);
    assert(bytes && fread(bytes, 1, (size_t)size, file) == (size_t)size);
    fclose(file);
    FauxBuffer result;
    assert(api->open((FauxSpan){bytes, (size_t)size}, &host, &result) == 0);
    free(bytes);
    api->release(result);

    expect("{}", FAUX_INVALID, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"service::external\",\"args\":[]}}", FAUX_FAULT, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"service::external\",\"args\":[]}}", FAUX_OK, "6", bonus);
    uint64_t id = begin();
    char query[128];
    snprintf(query, sizeof(query), "{\"complete\":{\"id\":%" PRIu64 ",\"args\":[4]}}", id);
    expect(query, FAUX_OK, "10", NULL);
    expect(query, FAUX_STALE, NULL, NULL);
    uint64_t second = begin();
    assert(id != second);
    snprintf(query, sizeof(query), "{\"cancel\":{\"id\":%" PRIu64 "}}", second);
    expect(query, FAUX_OK, NULL, NULL);
    expect(query, FAUX_STALE, NULL, NULL);
    api->close(host);
    puts("faux_host_api v1 passed");
}
