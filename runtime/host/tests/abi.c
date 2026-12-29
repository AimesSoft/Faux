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

static uint64_t request_bytes(FauxSpan query) {
    FauxBuffer result;
    uint32_t status = api->call(host, query, NULL, NULL, &result);
    if (status != FAUX_OK) {
        fwrite(result.data, 1, result.len, stderr);
        fputc('\n', stderr);
    }
    assert(status == FAUX_OK);
    char text[40] = {0};
    assert(result.len < sizeof(text));
    memcpy(text, result.data, result.len);
    api->release(result);
    return strtoull(text, NULL, 10);
}

static uint64_t request_id(const char *query) { return request_bytes(span(query)); }

static uint64_t begin(void) {
    return request_id("{\"begin\":{\"entry\":\"service::step\"}}");
}

static void contains(const char *query, const char *part, int expected) {
    FauxBuffer result;
    assert(api->call(host, span(query), NULL, NULL, &result) == FAUX_OK);
    char *text = calloc(result.len + 1, 1);
    assert(text);
    memcpy(text, result.data, result.len);
    api->release(result);
    assert((strstr(text, part) != NULL) == expected);
    free(text);
}

static void callback_status(uint64_t id, int live) {
    char chain[96];
    snprintf(chain, sizeof(chain), "service::step@0 → service::step #%" PRIu64 "\"", id);
    contains("\"status\"", chain, live);
}

static uint64_t register_step(void) {
    return request_id("{\"register\":{\"entry\":\"service::step\",\"params\":[\"i32\"],\"result\":\"i32\"}}");
}

static void deliver(uint64_t id, int n, uint32_t status, const char *expected) {
    char query[128];
    snprintf(query, sizeof(query), "{\"deliver\":{\"id\":%" PRIu64 ",\"args\":[%d]}}", id, n);
    expect(query, status, expected, NULL);
}

static uint64_t track_total(void) {
    return request_id("{\"track\":{\"name\":\"service::total\"}}");
}

static void position(const char *action, uint64_t id, uint32_t status, const char *expected) {
    char query[128];
    snprintf(query, sizeof(query), "{\"%s\":{\"id\":%" PRIu64 "}}", action, id);
    expect(query, status, expected, NULL);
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

static uint64_t callback_closure;
static uint32_t reflect(void *context, FauxSpan json, FauxWrite write, void *dest) {
    char text[256] = {0}, token[48];
    assert(context == host && json.len < sizeof(text));
    memcpy(text, json.data, json.len);
    const char *arg = strstr(text, "{\"$closure\":");
    assert(arg && sscanf(arg, "{\"$closure\":%" SCNu64 "}", &callback_closure) == 1);
    snprintf(token, sizeof(token), "{\"$closure\":%" PRIu64 "}", callback_closure);
    return write(dest, span(token));
}

static void closures(void) {
    FauxBuffer result;
    const char *make = "{\"invoke\":{\"entry\":\"service::make\",\"args\":[4]}}";
    assert(api->call(host, span(make), NULL, NULL, &result) == FAUX_OK);
    char token[48] = {0}, query[128];
    assert(result.len < sizeof(token));
    memcpy(token, result.data, result.len);
    api->release(result);
    uint64_t id;
    assert(sscanf(token, "{\"$closure\":%" SCNu64 "}", &id) == 1);
    uint64_t operation = begin();
    position("cancel", id, FAUX_STALE, NULL);
    position("release", operation, FAUX_STALE, NULL);
    position("cancel", operation, FAUX_OK, NULL);
    snprintf(query, sizeof(query), "{\"invoke\":{\"entry\":\"service::apply\",\"args\":[%s,3]}}", token);
    expect(query, FAUX_OK, "7", NULL);
    expect("\"export\"", FAUX_BLOCKED, NULL, NULL);
    position("release", id, FAUX_OK, "null");
    expect(query, FAUX_STALE, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"service::roundtrip\",\"args\":[]}}", FAUX_OK, "10", reflect);
    expect("\"export\"", FAUX_BLOCKED, NULL, NULL);
    position("release", callback_closure, FAUX_OK, "null");
}

static uint32_t invalid_rating(void *context, FauxSpan json, FauxWrite write, void *dest) {
    assert(context == host && json.len != 0);
    return write(dest, span("{\"$tag\":2}"));
}

static void exercise(void) {
    closures();
    contains("\"roots\"", "\"service::total\":\"i32\"", 1);
    contains("\"snapshot\"", "\"service::total\":0", 1);
    expect("{}", FAUX_INVALID, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"service::grade\",\"args\":[{\"$tag\":1}]}}", FAUX_OK, "20", NULL);
    expect("{\"invoke\":{\"entry\":\"service::grade\",\"args\":[{\"$tag\":-1}]}}", FAUX_FAILED, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"service::read_rating\",\"args\":[]}}", FAUX_FAULT, NULL, invalid_rating);
    const char *current = "{\"work\":{\"entry\":\"service::current\",\"args\":[]}}";
    expect("{\"invoke\":{\"entry\":\"service::delayed\",\"args\":[3]}}", FAUX_FAILED, NULL, NULL);
    expect(current, FAUX_OK, "{\"status\":\"Completed\",\"value\":0}", NULL);
    expect("{\"work\":{\"entry\":\"service::delayed\",\"args\":[3]}}", FAUX_OK, "{\"status\":\"Suspended\"}", NULL);
    expect(current, FAUX_OK, "{\"status\":\"Completed\",\"value\":3}", NULL);
    expect("\"export\"", FAUX_BLOCKED, NULL, NULL);
    expect("\"drain\"", FAUX_OK, NULL, NULL);
    expect(current, FAUX_OK, "{\"status\":\"Completed\",\"value\":6}", NULL);
    expect("{\"invoke\":{\"entry\":\"service::external\",\"args\":[]}}", FAUX_FAULT, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"service::external\",\"args\":[]}}", FAUX_OK, "6", bonus);
    uint64_t handle = track_total();
    position("read", handle, FAUX_OK, "6");
    uint64_t id = begin();
    uint64_t sibling = begin();
    callback_status(id, 1);
    callback_status(sibling, 1);
    position("cancel", sibling, FAUX_OK, NULL);
    callback_status(sibling, 0);
    callback_status(id, 1);
    char query[128];
    snprintf(query, sizeof(query), "{\"complete\":{\"id\":%" PRIu64 ",\"args\":[4]}}", id);
    expect(query, FAUX_OK, "10", NULL);
    callback_status(id, 0);
    expect(query, FAUX_STALE, NULL, NULL);
    position("read", handle, FAUX_OK, "10");
    uint64_t entry = register_step();
    deliver(entry, 0, FAUX_OK, "10");
    position("release", entry, FAUX_OK, "null");
    deliver(entry, 0, FAUX_STALE, NULL);
    snprintf(query, sizeof(query), "{\"borrow\":{\"id\":%" PRIu64 ",\"origin\":\"worker\"}}", handle);
    uint64_t borrow = request_id(query);
    position("release", handle, FAUX_OK, "null");
    position("read", handle, FAUX_STALE, NULL);
    expect("\"export\"", FAUX_BLOCKED, NULL, NULL);
    position("release", borrow, FAUX_OK, "null");
    position("release", borrow, FAUX_STALE, NULL);
    uint64_t second = begin();
    assert(id != second);
    snprintf(query, sizeof(query), "{\"cancel\":{\"id\":%" PRIu64 "}}", second);
    expect(query, FAUX_OK, NULL, NULL);
    expect(query, FAUX_STALE, NULL, NULL);
}

static FauxSpan view(FauxBuffer data) { return (FauxSpan){data.data,data.len}; }
static uint64_t branch(FauxBuffer request) {
    uint64_t id = request_bytes(view(request));
    char query[160];
    snprintf(query, sizeof(query), "{\"trial_work\":{\"id\":%" PRIu64 ",\"entry\":\"service::external\",\"args\":[]}}", id);
    expect(query, FAUX_OK, "{\"output\":[],\"status\":\"Completed\",\"value\":23}", bonus);
    position("trial_status", id, FAUX_OK, NULL);
    position("trial_roots", id, FAUX_OK, NULL);
    position("trial_snapshot", id, FAUX_OK, NULL);
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[0]}}", FAUX_OK, "10", NULL);
    return id;
}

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
    FauxBuffer report = command(span("\"report\""));
    char *text = calloc(report.len + 1, 1);
    assert(text);
    memcpy(text, report.data, report.len);
    api->release(report);
    const char *key = "\"prepare_ns\":";
    char *start = strstr(text, key);
    assert(start);
    start += strlen(key);
    char *end = start + strspn(start, "0123456789");
    assert(end != start);
    memmove(start, end, strlen(end) + 1);
    return text;
}

static void open_revision(FauxSpan base, FauxSpan current, FauxSpan catalog, uint32_t expected) {
    const char *left = "{\"base\":", *right = ",\"current\":";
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

static void reopen(FauxSpan base, FauxSpan catalog, FauxSpan change, FauxSpan undo) {
    const char *call = "{\"invoke\":{\"entry\":\"service::step\",\"args\":[2]}}";
    const char *inspect = "{\"inspect\":{\"name\":\"service::step\"}}";
    FauxBuffer result;
    assert(api->open(base, &host, &result) == FAUX_OK);
    api->release(result);
    FauxBuffer original = command(span("\"export\""));
    api->release(command(change));
    FauxBuffer reference = command(span("\"export\""));
    api->close(host);

    assert(api->open_linked(base, catalog, resolve, &host, &result) == FAUX_OK);
    api->release(result);
    same_output("\"export\"", original);
    api->release(command(change));
    contains("\"report\"", "\"aot\":[\"", 1);
    contains("\"report\"", "\"bytecode\":{}", 0);
    char *before = selection();
    same_output("\"export\"", reference);
    FauxBuffer edited = command(span("\"export\""));
    FauxBuffer definition = command(span(inspect));
    api->close(host);

    /* Reject swapped bases, a different catalog, and an invalid current definition. */
    open_revision(view(edited), base, catalog, FAUX_UNAVAILABLE);
    uint8_t *different = malloc(catalog.len + 1);
    assert(different);
    memcpy(different, catalog.data, catalog.len);
    different[catalog.len] = '\n';
    open_revision(base, view(edited), (FauxSpan){different, catalog.len + 1}, FAUX_UNAVAILABLE);
    free(different);
    open_revision(base, span("{}"), catalog, FAUX_CONFLICT);
    char *unbound = calloc(edited.len + 1, 1);
    assert(unbound);
    memcpy(unbound, edited.data, edited.len);
    char *pkg = strstr(unbound, "\"pkg\":\"service\"");
    assert(pkg);
    pkg[strlen("\"pkg\":\"")] = 'X';
    open_revision(base, span(unbound), catalog, FAUX_CONFLICT);
    free(unbound);
    open_revision(base, view(original), catalog, FAUX_OK);
    initial_report();
    same_output("\"export\"", original);
    api->close(host);
    assert(api->open(view(edited), &host, &result) == FAUX_OK);
    api->release(result);
    expect(call, FAUX_OK, "12", NULL);
    FauxBuffer snapshot = command(span("\"snapshot\""));
    api->close(host);

    open_revision(base, view(edited), catalog, FAUX_OK);
    char *after = selection();
    assert(strcmp(before, after) == 0);
    free(before);
    free(after);
    same_output("\"export\"", reference);
    same_output(inspect, definition);
    expect(call, FAUX_OK, "12", NULL);
    same_output("\"snapshot\"", snapshot);
    api->release(command(undo));
    initial_report();
    same_output("\"export\"", original);
    expect(call, FAUX_OK, "14", NULL);
    api->close(host);
    api->release(snapshot);
    api->release(definition);
    api->release(edited);
    api->release(reference);
    api->release(original);
}

static void migrate(FauxBuffer fail, FauxBuffer scale) {
    FauxBuffer result;
    uint64_t handle = track_total();
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[10]}}", FAUX_OK, "10", NULL);
    uint64_t id = begin();
    assert(api->call(host, view(fail), NULL, NULL, &result) == FAUX_BLOCKED);
    api->release(result);
    char query[128];
    snprintf(query, sizeof(query), "{\"cancel\":{\"id\":%" PRIu64 "}}", id);
    expect(query, FAUX_OK, NULL, NULL);
    assert(api->call(host, view(fail), NULL, NULL, &result) == FAUX_FAILED);
    api->release(result);
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[0]}}", FAUX_OK, "10", NULL);
    position("read", handle, FAUX_OK, "10");
    assert(api->call(host, view(scale), NULL, NULL, &result) == FAUX_OK);
    api->release(result);
    position("read", handle, FAUX_STALE, NULL);
    position("release", handle, FAUX_OK, "null");
    assert(api->call(host, view(scale), NULL, NULL, &result) == FAUX_STALE);
    api->release(result);
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[2]}}", FAUX_OK, "1012", NULL);
    api->close(host);
}

static void update(FauxBuffer change, FauxBuffer request, FauxBuffer rollback, const char *profile) {
    FauxBuffer report, result;
    uint64_t trial = branch(request);
    uint64_t handle = track_total();
    uint64_t entry = register_step();
    uint64_t id = begin();
    position("promote", trial, FAUX_BLOCKED, NULL);
    assert(api->call(host, view(change), NULL, NULL, &result) == FAUX_BLOCKED);
    api->release(result);
    char query[128];
    snprintf(query,sizeof(query),"{\"cancel\":{\"id\":%" PRIu64 "}}", id);
    expect(query, FAUX_OK, NULL, NULL);
    assert(api->call(host, view(change), NULL, NULL, &result) == FAUX_OK);
    api->release(result);
    position("promote", trial, FAUX_STALE, NULL);
    deliver(entry, 2, FAUX_OK, "22");
    position("read", handle, FAUX_OK, "22");
    assert(api->call(host,span("\"report\""),NULL,NULL,&report) == FAUX_OK);
    char *text = calloc(report.len + 1, 1);
    assert(text);
    memcpy(text,report.data,report.len);
    assert(strstr(text,profile));
    if (!strcmp(profile, "Jit")) {
        /* The matching branch still owned all required JIT code during adoption. */
        assert(strstr(text,"\"bytecode\":{}") && strstr(text,"\"compiled\":[]"));
        assert(strstr(text,"\"reused_jit\":[\"") && strstr(text,"\"compile_ns\":0"));
    } else {
        assert(!strstr(text,"\"bytecode\":{}") && strstr(text,"\"compiled\":[]"));
    }
    free(text);
    api->release(report);
    assert(api->call(host, view(rollback), NULL, NULL, &result) == FAUX_OK);
    api->release(result);
    /* Content is back at the original version, but generation zero has retired. */
    position("promote", trial, FAUX_STALE, NULL);
    assert(api->call(host, view(request), NULL, NULL, &result) == FAUX_STALE);
    api->release(result);
    deliver(entry, 2, FAUX_OK, "24");
    position("read", handle, FAUX_OK, "24");
    contains("\"roots\"", "\"generation\":2", 1);
    contains("\"snapshot\"", "\"service::total\":24", 1);
    position("release", trial, FAUX_OK, "null");
    position("release", entry, FAUX_OK, "null");
    position("release", handle, FAUX_OK, "null");
    api->close(host);
}
#endif

int main(int argc, char **argv) {
    assert(argc >= 2 && faux_host_api(2) == NULL);
    api = faux_host_api(1);
    assert(api && api->version == 1 && api->size >= sizeof(*api));
    FauxBuffer program = read_file(argv[1]);
    FauxBuffer request = read_file(argv[argc - 1]);
    FauxBuffer result;
    assert(api->open((FauxSpan){program.data, program.len}, &host, &result) == 0);
    api->release(result);
    exercise();
    uint64_t trial = branch(request);
    position("promote", trial, FAUX_OK, NULL);
    position("promote", trial, FAUX_STALE, NULL);
    position("release", trial, FAUX_OK, "null");
    position("trial_status", trial, FAUX_STALE, NULL);
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[2]}}", FAUX_OK, "22", NULL);
    api->close(host);
#ifdef FAUX_NATIVE
    assert(argc == 10 && api->open_linked);
#ifdef FAUX_LINKED_ONLY
    assert(!api->open_package);
#else
    assert(api->open_package);
#endif
    FauxBuffer catalog = read_file(argv[2]), change = read_file(argv[4]);
    FauxBuffer fail = read_file(argv[5]), scale = read_file(argv[6]);
    FauxBuffer rollback = read_file(argv[7]);
    FauxBuffer undo = read_file(argv[8]);
    reopen(view(program), view(catalog), view(change), view(undo));
    free(undo.data);
    assert(api->open(view(program),&host,&result)==FAUX_OK);
    api->release(result);
    migrate(fail, scale);
    assert(api->open_linked(view(program),view(catalog),resolve,&host,&result)==FAUX_OK);
    api->release(result);
    initial_report();
    exercise();
    update(change,request,rollback,"Interpreter");
    assert(api->open_linked(view(program),view(catalog),resolve,&host,&result)==FAUX_OK);
    api->release(result);
    migrate(fail, scale);
    free(catalog.data);
#ifndef FAUX_LINKED_ONLY
    for (uint32_t profile = FAUX_JIT; profile <= FAUX_INTERPRETER; ++profile) {
        assert(api->open_package(span(argv[3]),profile,&host,&result)==FAUX_OK);
        api->release(result);
        initial_report();
        exercise();
        update(change,request,rollback,profile==FAUX_JIT ? "Jit":"Interpreter");
        assert(api->open_package(span(argv[3]),profile,&host,&result)==FAUX_OK);
        api->release(result);
        migrate(fail, scale);
    }
#endif
    free(change.data);
    free(rollback.data);
    free(fail.data);
    free(scale.data);
#else
    assert(argc == 5);
    FauxBuffer notebook = read_file(argv[2]);
    assert(api->open((FauxSpan){notebook.data, notebook.len}, &host, &result) == FAUX_OK);
    free(notebook.data);
    api->release(result);
    expect("{\"invoke\":{\"entry\":\"notebook::fail\",\"args\":[3]}}", FAUX_FAULT, NULL, NULL);
    expect("{\"invoke\":{\"entry\":\"notebook::status\",\"args\":[]}}", FAUX_OK, "\"Unknown\"", NULL);
    expect("{\"invoke\":{\"entry\":\"notebook::revise\",\"args\":[3]}}", FAUX_OK, "2", bonus);
    expect("{\"invoke\":{\"entry\":\"notebook::status\",\"args\":[]}}", FAUX_OK, "\"Adopted\"", NULL);
    expect("{\"invoke\":{\"entry\":\"notebook::score\",\"args\":[1]}}", FAUX_OK, "5", NULL);
    FauxBuffer edited;
    assert(api->call(host, span("\"export\""), NULL, NULL, &edited) == FAUX_OK);
    api->close(host);
    assert(api->open((FauxSpan){edited.data, edited.len}, &host, &result) == FAUX_OK);
    api->release(edited);
    api->release(result);
    expect("{\"invoke\":{\"entry\":\"notebook::score\",\"args\":[1]}}", FAUX_OK, "5", NULL);
    api->close(host);
    FauxBuffer receiver = read_file(argv[3]);
    assert(api->open((FauxSpan){receiver.data, receiver.len}, &host, &result) == FAUX_OK);
    free(receiver.data);
    api->release(result);
    uint64_t entry = request_id("{\"register\":{\"entry\":\"receiver::receive\",\"params\":[\"i32\"],\"result\":\"i32\"}}");
    expect("{\"invoke\":{\"entry\":\"receiver::configure\",\"args\":[7]}}", FAUX_OK, NULL, NULL);
    deliver(entry, 5, FAUX_OK, "12");
    uint64_t work = request_id("{\"begin\":{\"entry\":\"receiver::receive\"}}");
    const char *update = "{\"invoke\":{\"entry\":\"receiver::update\",\"args\":[]}}";
    const char *status = "{\"invoke\":{\"entry\":\"receiver::status\",\"args\":[]}}";
    expect(update, FAUX_OK, NULL, NULL);
    expect(status, FAUX_OK, "\"Blocked\"", NULL);
    char complete[128];
    snprintf(complete, sizeof(complete), "{\"complete\":{\"id\":%" PRIu64 ",\"args\":[5]}}", work);
    expect(complete, FAUX_OK, "12", NULL);
    expect(update, FAUX_OK, NULL, NULL);
    expect(status, FAUX_OK, "\"Adopted\"", NULL);
    deliver(entry, 5, FAUX_OK, "17");
    position("release", entry, FAUX_OK, "null");
    api->close(host);
#endif
    free(request.data);
    free(program.data);
    puts("faux_host_api v1 passed");
}
