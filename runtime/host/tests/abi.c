#include "client.h"
#include <pthread.h>

static uint32_t bonus(void *context, FauxSpan json, FauxWrite write, void *dest) {
    assert(context == host && json.len != 0);
    FauxBuffer busy;
    assert(api->call(host, span("\"status\""), NULL, NULL, &busy) == FAUX_BLOCKED);
    api->release(busy);
    return write(dest, span("5"));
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

/* Scalars and closures use the same declaration, including new instantiations after adoption. */
static uint32_t scalar(void *context, FauxSpan json, FauxWrite write, void *dest) {
    char text[256] = {0};
    assert(context == host && json.len < sizeof(text));
    memcpy(text, json.data, json.len);
    assert(strstr(text, "service::reflect") && !strstr(text, "\"layout\""));
    const char *start = strchr(text, '[');
    char *end = strrchr(text, ']');
    assert(start && end && end > start + 1);
    *end = 0;
    return write(dest, span(start + 1));
}

/* The JSON input 1 is identical at the two call sites. */
static _Thread_local int on_caller;
static uint32_t by_layout(void *context, FauxSpan json, FauxWrite write, void *dest) {
    assert(on_caller);
    char text[256] = {0};
    assert(context == host && json.len < sizeof(text));
    memcpy(text, json.data, json.len);
    assert(strstr(text, "\"entry\":\"service::reflect\"") && strstr(text, "\"args\":[1]"));
    assert(strstr(text, "\"layout\":{"));
    if (strstr(text, "\"params\":[\"i64\"]")) {
        assert(strstr(text, "\"result\":\"i64\""));
        return write(dest, span("2147483648"));
    }
    assert(strstr(text, "\"params\":[\"i32\"]") && strstr(text, "\"result\":\"i32\""));
    return write(dest, span("5"));
}

static void number_by_layout(const char *query, const char *expected) {
    FauxBuffer result;
    on_caller = 1;
    assert(api->call_typed(host, span(query), by_layout, host, &result) == FAUX_OK);
    on_caller = 0;
    assert(equal(result, expected));
    api->release(result);
}

static void new_instantiations(void) {
    number_by_layout("{\"invoke\":{\"entry\":\"service::number\",\"args\":[1]}}", "5");
    number_by_layout("{\"invoke\":{\"entry\":\"adjust::wide\",\"args\":[1]}}", "2147483648");
    expect("{\"invoke\":{\"entry\":\"service::number\",\"args\":[1]}}", FAUX_OK, "1", scalar);
    expect("{\"invoke\":{\"entry\":\"adjust::enabled\",\"args\":[true]}}", FAUX_OK, "true", scalar);
    expect("{\"invoke\":{\"entry\":\"adjust::text\",\"args\":[\"ok\"]}}", FAUX_OK, "\"ok\"", scalar);
    expect("{\"invoke\":{\"entry\":\"service::roundtrip\",\"args\":[]}}", FAUX_OK, "10", reflect);
    position("release", callback_closure, FAUX_OK, "null");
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
    char *blocked = response("\"export\"", FAUX_BLOCKED);
    assert(strstr(blocked, "\"status\":\"Blocked\"") && strstr(blocked, "\"error\":\""));
    assert(strstr(blocked, "\"blockers\":[\"") && strstr(blocked, "service::make"));
    free(blocked);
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

/* Check the reported enum schema against the very definition the host inspected. */
static uint32_t typed_rating(void *context, FauxSpan json, FauxWrite write, void *dest) {
    char text[512] = {0};
    assert(json.len < sizeof(text));
    memcpy(text, json.data, json.len);
    assert(strstr(text, "\"entry\":\"service::rating\"") && strstr(text, "\"params\":[]"));
    assert(strstr(text, "\"result\":\"service::Grade\""));
    const char prefix[] = "\"schema\":\"";
    char *schema = strstr(text, prefix);
    assert(schema);
    char *value = schema + strlen(prefix);
    char *end = strchr(value, '"');
    assert(end && end > value);
    end[1] = 0;
    assert(strstr((const char *)context, schema));
    return write(dest, span("{\"$tag\":1}"));
}

static void exercise(int native) {
    expect("{\"invoke\":{\"entry\":\"std.shell::archive\",\"args\":[\"daily\",1]}}", FAUX_OK, "11", NULL);
    expect("{\"invoke\":{\"entry\":\"std.shell::archive\",\"args\":[\"daily\",0]}}", FAUX_FAULT, NULL, NULL);
    if (native) expect("\"checkpoint\"", FAUX_BLOCKED, NULL, NULL);
    char *saved = response("\"saves\"", FAUX_OK);
    assert(strstr(saved, "\"slot\":\"daily\"") && strstr(saved, "\"commit\":1"));
    assert(strstr(saved, "\"error\":null") && !strstr(saved, "scratch"));
    assert(!strstr(saved, "},{\"commit\""));
    if (native) {
        assert(strstr(saved, "\"format\":\"fauxsave-v1\""));
        assert(strstr(saved, "std.shell.sequence") && strstr(saved, "\\\"Int\\\":\\\"1\\\""));
    } else {
        assert(strstr(saved, "\"format\":\"reference-values\""));
        assert(strstr(saved, "std.shell::sequence\\\":1"));
    }
    free(saved);
    expect("\"saves\"", FAUX_OK, "[]", NULL);
    expect("{\"invoke\":{\"entry\":\"service::announce\",\"args\":[\"ping\",2]}}", FAUX_OK, "6", NULL);
    expect("{\"invoke\":{\"entry\":\"service::announce\",\"args\":[\"drop\",0]}}", FAUX_FAULT, NULL, NULL);
    expect("\"requests\"", FAUX_OK, "[]", NULL);
    expect("\"output\"", FAUX_OK, "[\"ping\"]", NULL);
    expect("\"output\"", FAUX_OK, "[]", NULL);
    closures();
    expect("{\"invoke\":{\"entry\":\"service::number\",\"args\":[-3]}}", FAUX_OK, "-3", scalar);
    contains("\"roots\"", "\"service::total\":\"i32\"", 1);
    contains("\"snapshot\"", "\"service::total\":0", 1);
    char *invalid = response("{}", FAUX_INVALID);
    assert(strstr(invalid, "\"input\":\"command\""));
    free(invalid);
    invalid = response("{\"missing_command\":true}", FAUX_INVALID);
    assert(strstr(invalid, "missing_command"));
    free(invalid);
    expect("{\"invoke\":{\"entry\":\"service::grade\",\"args\":[{\"$tag\":1}]}}", FAUX_OK, "20", NULL);
    expect("{\"invoke\":{\"entry\":\"service::grade\",\"args\":[{\"$tag\":-1}]}}", FAUX_FAILED, NULL, NULL);
    const char *rating = "{\"invoke\":{\"entry\":\"service::read_rating\",\"args\":[]}}";
    expect(rating, FAUX_FAULT, NULL, invalid_rating);
    char *definition = response("{\"inspect\":{\"name\":\"service::rating\"}}", FAUX_OK);
    FauxBuffer result;
    assert(api->call_typed(host, span(rating), typed_rating, definition, &result) == FAUX_OK);
    assert(equal(result, "20"));
    api->release(result);
    free(definition);
    const char *current = "{\"work\":{\"entry\":\"service::current\",\"args\":[]}}";
    expect("{\"invoke\":{\"entry\":\"service::delayed\",\"args\":[3]}}", FAUX_FAILED, NULL, NULL);
    expect(current, FAUX_OK, "{\"status\":\"Completed\",\"value\":0}", NULL);
    expect("{\"work\":{\"entry\":\"service::delayed\",\"args\":[3]}}", FAUX_OK, "{\"status\":\"Suspended\"}", NULL);
    expect(current, FAUX_OK, "{\"status\":\"Completed\",\"value\":3}", NULL);
    expect("\"export\"", FAUX_BLOCKED, NULL, NULL);
    expect("\"drain\"", FAUX_OK, NULL, NULL);
    expect(current, FAUX_OK, "{\"status\":\"Completed\",\"value\":6}", NULL);
    char *fault = response("{\"invoke\":{\"entry\":\"service::external\",\"args\":[]}}", FAUX_FAULT);
    assert(strstr(fault, "\"status\":\"Fault\"") && strstr(fault, "\"error\":\""));
    assert(strstr(fault, "\"fault\":{") && strstr(fault, "\"kind\":\"HostError\""));
    assert(strstr(fault, "\"site\":{") && strstr(fault, "\"node\":\"") && strstr(fault, "\"ordinal\":"));
    assert(strstr(fault, "\"segment\":") && strstr(fault, "\"frame\":"));
    free(fault);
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

static void *finish_on_another_thread(void *context) {
    uint64_t operation = *(uint64_t *)context;
    char query[128];
    snprintf(query, sizeof(query), "{\"complete\":{\"id\":%" PRIu64 ",\"args\":[2]}}", operation);
    expect(query, FAUX_OK, "5", NULL);
    return NULL;
}

/* Each poll returns to the caller so the old continuation can still enter. */
static void drain_plan(FauxBuffer prepare) {
    const char *step = "{\"invoke\":{\"entry\":\"service::step\",\"args\":[3]}}";
    uint64_t chosen = request_bytes(view(prepare));
    char command[128];
    snprintf(command, sizeof(command), "{\"drain_plan\":{\"id\":%" PRIu64 ",\"timeout_ms\":30000}}", chosen);
    /* A fault delivered outside drain_plan also ends this wait. The plan
       survives, the callback was consumed and its writes were rolled back. */
    uint64_t failed = request_id("{\"begin\":{\"entry\":\"service::external\"}}");
    expect(command, FAUX_OK, NULL, NULL);
    char query[128];
    snprintf(query, sizeof(query), "{\"poll\":{\"id\":%" PRIu64 "}}", failed);
    char *invalid = response(query, FAUX_INVALID);
    assert(strstr(invalid, "\"input\":\"operation\"") && strstr(invalid, "complete"));
    free(invalid);
    expect(step, FAUX_BLOCKED, NULL, NULL);
    char complete[128];
    snprintf(complete, sizeof(complete), "{\"complete\":{\"id\":%" PRIu64 ",\"args\":[]}}", failed);
    expect(complete, FAUX_FAULT, NULL, NULL);
    expect(complete, FAUX_STALE, NULL, NULL);
    contains("\"status\"", "\"draining\":null", 1);
    position("drain_plan", chosen, FAUX_STALE, NULL);
    uint64_t preview = request_bytes(view(prepare));
    position("plan", chosen, FAUX_OK, NULL);
    position("preview", preview, FAUX_OK, NULL);
    expect(step, FAUX_OK, "3", NULL);
    position("adopt_plan", preview, FAUX_STALE, NULL);
    uint64_t operation = begin();
    const char *acquire = "{\"hold_resource\":{\"generation\":0,\"origin\":\"serializer\"}}";
    uint64_t resource = request_id(acquire);
    contains("\"status\"", "Resource → serializer", 1);
    position("adopt_plan", chosen, FAUX_BLOCKED, NULL);
    expect(command, FAUX_OK, NULL, NULL);
    expect(step, FAUX_BLOCKED, NULL, NULL);
    pthread_t thread;
    assert(pthread_create(&thread, NULL, finish_on_another_thread, &operation) == 0);
    assert(pthread_join(thread, NULL) == 0);
    contains("\"status\"", "\"generation\":0", 1);
    position("drain_plan", chosen, FAUX_OK, NULL);
    contains("\"status\"", "\"generation\":0", 1);
    expect(step, FAUX_BLOCKED, NULL, NULL);
    position("release", resource, FAUX_OK, "null");
    position("drain_plan", chosen, FAUX_OK, NULL);
    expect(acquire, FAUX_STALE, NULL, NULL);
    contains("\"status\"", "\"generation\":1", 1);
    contains("\"status\"", "\"plans\":[]", 1);
    expect(step, FAUX_OK, "18", NULL);
    position("adopt_plan", chosen, FAUX_STALE, NULL);
    uint64_t io = request_id("{\"submit\":{\"entry\":\"service::delivered\",\"request\":\"clock\"}}");
    snprintf(complete, sizeof(complete), "{\"complete\":{\"id\":%" PRIu64 ",\"args\":[]}}", io);
    invalid = response(complete, FAUX_INVALID);
    assert(strstr(invalid, "\"input\":\"operation\"") && strstr(invalid, "poll"));
    free(invalid);
    snprintf(query, sizeof(query), "\"operations\":[%" PRIu64 "]", io);
    contains("\"status\"", query, 1);
    api->close(host);
}

static uint64_t branch(FauxBuffer request) {
    uint64_t id = request_bytes(view(request));
    char query[160];
    snprintf(query, sizeof(query), "{\"trial_work\":{\"id\":%" PRIu64 ",\"entry\":\"service::external\",\"args\":[]}}", id);
    expect(query, FAUX_OK, "{\"output\":[],\"status\":\"Completed\",\"value\":23}", bonus);
    position("trial_status", id, FAUX_OK, NULL);
    position("trial_report", id, FAUX_OK, NULL);
    position("trial_inspect", id, FAUX_OK, NULL);
    snprintf(query, sizeof(query), "{\"trial_inspect\":{\"id\":%" PRIu64 ",\"name\":\"service::step\"}}", id);
    contains(query, "adjust::more", 1);
    snprintf(query, sizeof(query), "{\"trial_frames\":{\"id\":%" PRIu64 ",\"region\":\"service::step\"}}", id);
    contains(query, "adjust::more", 1);
    contains("{\"frames\":{\"region\":\"service::step\"}}", "adjust::more", 0);
    position("trial_roots", id, FAUX_OK, NULL);
    position("trial_snapshot", id, FAUX_OK, NULL);
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[0]}}", FAUX_OK, "10", NULL);
    return id;
}

#ifdef FAUX_NATIVE
static void *legacy_resolve(FauxSpan name) {
    const char prefix[] = "faux_linked_";
    if (name.len >= sizeof(prefix) - 1 && !memcmp(name.data, prefix, sizeof(prefix) - 1)) {
        return NULL;
    }
    return resolve(name);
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

    assert(api->open_linked(base, catalog, legacy_resolve, &host, &result) == FAUX_OK);
    api->release(result);
    initial_report();
    expect(call, FAUX_OK, "2", NULL);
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
    assert(api->open_linked(base, (FauxSpan){different, catalog.len + 1}, resolve, &host, &result) == FAUX_UNAVAILABLE);
    assert(!host);
    api->release(result);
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
    new_instantiations();
    char *after = selection();
    assert(strcmp(before, after) == 0);
    free(before);
    free(after);
    same_output("\"export\"", reference);
    same_output(inspect, definition);
    expect(call, FAUX_OK, "12", NULL);
    same_output("\"snapshot\"", snapshot);
    uint64_t operation = begin();
    expect("\"checkpoint\"", FAUX_BLOCKED, NULL, NULL);
    position("cancel", operation, FAUX_OK, NULL);
    expect("{\"invoke\":{\"entry\":\"service::announce\",\"args\":[\"ready\",3]}}", FAUX_OK, "4", NULL);
    expect("\"checkpoint\"", FAUX_BLOCKED, NULL, NULL);
    expect("\"output\"", FAUX_OK, "[\"ready\"]", NULL);
    FauxBuffer saved = command(span("\"checkpoint\""));
    api->close(host);
    open_record(base, ",\"resume\":", view(saved), catalog, FAUX_OK);
    same_output("\"snapshot\"", snapshot);
    same_output("\"export\"", edited);
    api->release(saved);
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
    new_instantiations();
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
    uint64_t pin = request_id("{\"pin\":{\"generation\":1,\"origin\":\"sampled call\"}}");
    char historical[128];
    snprintf(historical, sizeof(historical),
             "{\"pin_frames\":{\"id\":%" PRIu64 ",\"region\":\"service::step\"}}", pin);
    char *frames = response(historical, FAUX_OK);
    assert(strstr(frames, "adjust::more"));
    assert(api->call(host, view(rollback), NULL, NULL, &result) == FAUX_OK);
    api->release(result);
    /* Content is back at the original version, but generation zero has retired. */
    position("promote", trial, FAUX_STALE, NULL);
    assert(api->call(host, view(request), NULL, NULL, &result) == FAUX_STALE);
    api->release(result);
    contains("\"status\"", "sampled call", 1);
    char *pinned = response(historical, FAUX_OK);
    assert(!strcmp(frames, pinned));
    free(frames);
    free(pinned);
    position("release", pin, FAUX_OK, "null");
    expect(historical, FAUX_STALE, NULL, NULL);
    contains("\"status\"", "sampled call", 0);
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
    assert(argc >= 3 && faux_host_api(2) == NULL);
    api = faux_host_api(1);
    assert(api && api->version == 1 && api->size >= sizeof(*api));
    FauxBuffer program = read_file(argv[1]);
    FauxBuffer prepare = read_file(argv[argc - 2]);
    FauxBuffer request = read_file(argv[argc - 1]);
    FauxBuffer result;
    assert(api->open(view(program), &host, &result) == FAUX_OK);
    api->release(result);
    drain_plan(prepare);
    assert(api->open(view(program), &host, &result) == FAUX_OK);
    api->release(result);
    exercise(0);
    uint64_t trial = branch(request);
    position("promote", trial, FAUX_OK, NULL);
    new_instantiations();
    position("promote", trial, FAUX_STALE, NULL);
    position("release", trial, FAUX_OK, "null");
    position("trial_status", trial, FAUX_STALE, NULL);
    position("trial_report", trial, FAUX_STALE, NULL);
    position("trial_inspect", trial, FAUX_STALE, NULL);
    expect("{\"invoke\":{\"entry\":\"service::step\",\"args\":[2]}}", FAUX_OK, "22", NULL);
    api->close(host);
#ifdef FAUX_NATIVE
    assert(argc == 13 && api->open_linked);
#ifdef FAUX_LINKED_ONLY
    assert(!api->open_package && !api->resume_package);
#else
    assert(api->open_package && api->resume_package);
#endif
    FauxBuffer catalog = read_file(argv[2]), change = read_file(argv[4]);
    FauxBuffer fail = read_file(argv[5]), scale = read_file(argv[6]);
    FauxBuffer rollback = read_file(argv[7]);
    FauxBuffer undo = read_file(argv[8]);
    /* The builds have the same entry names and different constants. */
    FauxBuffer other = read_file(argv[9]), other_catalog = read_file(argv[10]);
    assert(api->open(view(other), &host, &result) == FAUX_OK);
    api->release(result);
    expect("{\"invoke\":{\"entry\":\"service::announce\",\"args\":[\"\",1]}}", FAUX_OK, "13", NULL);
    api->close(host);
    assert(api->open_linked(view(other),view(catalog),resolve,&host,&result)==FAUX_UNAVAILABLE);
    assert(!host);
    api->release(result);
    assert(api->open_linked(view(other),view(other_catalog),resolve,&host,&result)==FAUX_UNAVAILABLE);
    assert(!host);
    api->release(result);
    free(other.data);
    free(other_catalog.data);
    reopen(view(program), view(catalog), view(change), view(undo));
    free(undo.data);
    assert(api->open(view(program),&host,&result)==FAUX_OK);
    api->release(result);
    migrate(fail, scale);
    assert(api->open_linked(view(program),view(catalog),resolve,&host,&result)==FAUX_OK);
    api->release(result);
    drain_plan(prepare);
    assert(api->open_linked(view(program),view(catalog),resolve,&host,&result)==FAUX_OK);
    api->release(result);
    initial_report();
    exercise(1);
    update(change,request,rollback,"Interpreter");
    assert(api->open_linked(view(program),view(catalog),resolve,&host,&result)==FAUX_OK);
    api->release(result);
    migrate(fail, scale);
    free(catalog.data);
#ifndef FAUX_LINKED_ONLY
    for (uint32_t profile = FAUX_JIT; profile <= FAUX_INTERPRETER; ++profile) {
        assert(api->open_package(span(argv[3]),profile,&host,&result)==FAUX_OK);
        api->release(result);
        api->release(command(view(change)));
        const char *step = "{\"invoke\":{\"entry\":\"service::step\",\"args\":[2]}}";
        expect(step, FAUX_OK, "12", NULL);
        FauxBuffer saved = command(span("\"checkpoint\""));
        if (profile == FAUX_JIT) {
            /* Each handle is driven by its own worker. Only the code is shared. */
            FauxHost *first = host;
            assert(api->resume_package(span(argv[3]),profile,view(saved),&host,&result)==FAUX_OK);
            api->release(result);
            contains("\"report\"", "\"compiled\":[]", 1);
            contains("\"report\"", "\"reused_jit\":[\"", 1);
            contains("\"report\"", "\"compile_ns\":0", 1);
            contains("\"report\"", "\"bytecode\":{}", 1);
            expect(step, FAUX_OK, "24", NULL);
            assert(api->call(first,span("\"snapshot\""),NULL,NULL,&result)==FAUX_OK);
            char *snapshot = calloc(result.len + 1, 1);
            assert(snapshot);
            memcpy(snapshot, result.data, result.len);
            assert(strstr(snapshot, "\"service::total\":12"));
            free(snapshot);
            api->release(result);
            api->close(first);
            new_instantiations();
            expect(step, FAUX_OK, "36", NULL);
        }
        api->close(host);
        uint32_t other = profile == FAUX_JIT ? FAUX_INTERPRETER : FAUX_JIT;
        assert(api->resume_package(span(argv[3]),other,span("{}"),&host,&result)==FAUX_INVALID);
        assert(!host);
        char *message = calloc(result.len + 1, 1);
        assert(message);
        memcpy(message, result.data, result.len);
        assert(strstr(message, "\"input\":\"checkpoint\""));
        free(message);
        api->release(result);
        assert(api->resume_package(span(argv[3]),other,view(saved),&host,&result)==FAUX_OK);
        api->release(result);
        api->release(saved);
        contains("\"status\"", "\"generation\":1", 1);
        contains("\"report\"", other == FAUX_JIT ? "\"profile\":\"Jit\"" : "\"profile\":\"Interpreter\"", 1);
        expect(step, FAUX_OK, "24", NULL);
        api->close(host);
        assert(api->open_package(span(argv[3]),profile,&host,&result)==FAUX_OK);
        api->release(result);
        drain_plan(prepare);
        assert(api->open_package(span(argv[3]),profile,&host,&result)==FAUX_OK);
        api->release(result);
        initial_report();
        exercise(1);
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
    assert(argc == 6);
    assert(!api->resume_package);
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
    free(prepare.data);
    free(request.data);
    free(program.data);
    puts("faux_host_api v1 passed");
}
