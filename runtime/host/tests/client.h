#ifndef FAUX_TEST_CLIENT_H
#define FAUX_TEST_CLIENT_H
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

static void expect(const char *query, uint32_t code, const char *expected, FauxCallback cb) {
    FauxBuffer result;
    assert(api->call(host, span(query), cb, host, &result) == code);
    if (expected) { assert(equal(result, expected)); }
    api->release(result);
}

/* Transfer the output into a NUL-terminated copy owned by the test. */
static char *response(const char *query, uint32_t code) {
    FauxBuffer result;
    assert(api->call(host, span(query), NULL, NULL, &result) == code);
    char *text = calloc(result.len + 1, 1);
    assert(text);
    memcpy(text, result.data, result.len);
    api->release(result);
    return text;
}

static void contains(const char *query, const char *part, int expected) {
    char *text = response(query, FAUX_OK);
    assert((strstr(text, part) != NULL) == expected);
    free(text);
}

static FauxBuffer read_file(const char *path) {
    FILE *file = fopen(path, "rb");
    assert(file && fseek(file, 0, SEEK_END) == 0);
    long size = ftell(file);
    assert(size > 0);
    rewind(file);
    uint8_t *bytes = malloc((size_t)size);
    assert(bytes && fread(bytes, 1, (size_t)size, file) == (size_t)size);
    fclose(file);
    return (FauxBuffer){bytes, (size_t)size};
}

static FauxSpan view(FauxBuffer data) { return (FauxSpan){data.data,data.len}; }

#ifdef FAUX_NATIVE
extern void *resolve(FauxSpan name);
static void initial_report(void) {
    contains("\"report\"", "\"aot\":[\"", 1);
    contains("\"report\"", "\"bytecode\":{}", 1);
    contains("\"report\"", "\"compiled\":[]", 1);
    contains("\"report\"", "\"reused_jit\":[]", 1);
}

static FauxBuffer command(FauxSpan query) {
    FauxBuffer result;
    assert(api->call(host, query, NULL, NULL, &result) == FAUX_OK);
    return result;
}

static void same_output(const char *query, FauxBuffer expected) {
    FauxBuffer actual = command(span(query));
    assert(actual.len == expected.len && !memcmp(actual.data, expected.data, actual.len));
    api->release(actual);
}

/* The interpreter never compiles a batch. Only the preparation duration varies. */
static char *selection(void) {
    char *text = response("\"report\"", FAUX_OK);
    const char *key = "\"prepare_ns\":";
    char *start = strstr(text, key);
    assert(start);
    start += strlen(key);
    char *end = start + strspn(start, "0123456789");
    assert(end != start);
    memmove(start, end, strlen(end) + 1);
    return text;
}

static void open_record(FauxSpan base, const char *right, FauxSpan current,
                        FauxSpan catalog, uint32_t expected) {
    const char *left = "{\"base\":";
    size_t length = strlen(left) + base.len + strlen(right) + current.len + 1;
    uint8_t *data = malloc(length);
    assert(data);
    memcpy(data, left, strlen(left));
    memcpy(data + strlen(left), base.data, base.len);
    memcpy(data + strlen(left) + base.len, right, strlen(right));
    memcpy(data + length - 1 - current.len, current.data, current.len);
    data[length - 1] = '}';
    FauxBuffer result;
    assert(api->open_linked((FauxSpan){data, length}, catalog, resolve, &host, &result) == expected);
    assert((host != NULL) == (expected == FAUX_OK));
    api->release(result);
    free(data);
}

static void open_revision(FauxSpan base, FauxSpan current, FauxSpan catalog, uint32_t expected) {
    open_record(base, ",\"current\":", current, catalog, expected);
}

#endif
#endif
