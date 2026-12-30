#include "client.h"

static const char *receive = "{\"invoke\":{\"entry\":\"service::receive\",\"args\":[\"two\"]}}";

typedef struct {
    const char *version;
    const char *source;
    const char *location;
} Publication;

/* Match fields of this object only, skipping nested records and escaped strings. */
static const char *field(const char *json, const char *key) {
    assert(json && *json == '{');
    int depth = 0;
    for (const char *p = json; *p; ++p) {
        if (*p == '{' || *p == '[') { ++depth; }
        if ((*p == '}' || *p == ']') && --depth == 0) { break; }
        if (*p != '"') { continue; }
        if (depth == 1 && !strncmp(p, key, strlen(key))) { return p + strlen(key); }
        for (++p; *p != '"'; ++p) {
            assert(*p);
            if (*p == '\\') { ++p; assert(*p); }
        }
    }
    return NULL;
}

static void check_string(const char *value, const char *expected) {
    if (!expected) { assert(!value); return; }
    size_t len = strlen(expected);
    assert(len && value && *value == '"' && !strncmp(value + 1, expected, len));
    assert(value[1 + len] == '"');
}

static void identity(const char *json, Publication expected) {
    check_string(field(json, "\"version\":"), expected.version);
    check_string(field(json, "\"projectRevision\":"), expected.source);
}

static void check_number(const char *value, unsigned long expected) {
    char *end;
    assert(value && strtoul(value, &end, 10) == expected);
    assert(end != value && (*end == ',' || *end == '}'));
}

static void fault(const char *trial, Publication expected, unsigned generation) {
    char request[160];
    int size = snprintf(request, sizeof(request),
        trial ? "{\"trial_work\":{\"id\":%s,\"entry\":\"service::broken\",\"args\":[0]}}"
              : "{\"invoke\":{\"entry\":\"service::broken\",\"args\":[0]}}", trial);
    assert(size > 0 && (size_t)size < sizeof(request));
    char *error = response(request, FAUX_FAULT);
    check_string(field(error, "\"status\":"), "Fault");
    identity(error, expected);
    check_number(field(error, "\"generation\":"), generation);
    const char *detail = field(error, "\"fault\":");
    check_string(field(detail, "\"kind\":"), "DivideZero");
    identity(detail, expected);
    const char *location = field(detail, "\"projectSource\":");
    if (expected.source) {
        unsigned long line, column, start;
        assert(sscanf(expected.location, "%lu:%lu:%lu", &line, &column, &start) == 3);
        check_number(field(detail, "\"line\":"), line);
        check_number(field(detail, "\"column\":"), column);
        check_string(field(location, "\"path\":"), "service.fox");
        const char *range = field(location, "\"range\":");
        check_number(field(range, "\"start\":"), start);
        check_number(field(range, "\"end\":"), start + strlen("14/n"));
    } else {
        assert(!location);
    }
    free(error);
}

static void revision(const char *id) {
    char key[128];
    int size = snprintf(key, sizeof(key), "\"projectRevision\":\"%s\"", id);
    assert(*id && size > 0 && (size_t)size < sizeof(key));
    contains("\"status\"", key, 1);
    contains("\"project\"", key, 1);
}

static void reject(FauxBuffer query) {
    FauxBuffer result;
    assert(api->call(host, view(query), NULL, NULL, &result) == FAUX_STALE);
    api->release(result);
}

static char *query_id(const char *op, const char *id) {
    char request[128];
    int size = snprintf(request, sizeof(request), "{\"%s\":{\"id\":%s}}", op, id);
    assert(size > 0 && (size_t)size < sizeof(request));
    return response(request, FAUX_OK);
}

/* The receiving host has no parser. Reuse its checked plan for an isolated trial. */
static char *start_trial(FauxBuffer query, char token[21]) {
    FauxBuffer plan = command(view(query));
    assert(plan.len && plan.len <= 20);
    memcpy(token, plan.data, plan.len);
    token[plan.len] = 0;
    api->release(plan);
    return query_id("trial_plan", token);
}

static void adopt(FauxBuffer query, Publication base, Publication next) {
    char token[21];
    char *trial = start_trial(query, token);
    if (base.source) { revision(base.source); }
    else { expect("\"project\"", FAUX_UNAVAILABLE, NULL, NULL); }
    /* Same P and g. Only S distinguishes the trial from live work. */
    fault(trial, next, 0);
    fault(NULL, base, 0);
    free(query_id("release", trial));
    free(trial);
    free(query_id("adopt_plan", token));
    revision(next.source);
    fault(NULL, next, 1);
}

static void try_project(FauxBuffer query, Publication base, Publication next) {
    char token[21];
    char *trial = start_trial(query, token);
    /* Both programs reuse the same machine code for the failing entry. */
    fault(NULL, base, 1);
    fault(trial, next, 0);
    char work[160];
    int size = snprintf(work, sizeof(work),
        "{\"trial_work\":{\"id\":%s,\"entry\":\"service::receive\",\"args\":[\"two\"]}}", trial);
    assert(size > 0 && (size_t)size < sizeof(work));
    contains(work, "\"value\":17", 1);
    contains(work, "\"value\":24", 1);
    revision(base.source);
    free(query_id("promote", trial));
    free(trial);
    revision(next.source);
    fault(NULL, next, 2);
}

/* Archive selection pins the target and the online state independently. */
static char *select_release(FauxBuffer query, uint32_t code, Publication expected, unsigned generation) {
    FauxBuffer plan = command(view(query));
    assert(plan.len > 0 && plan.len <= 20);
    char request[96];
    int size = snprintf(request, sizeof(request), "{\"adopt_plan\":{\"id\":%.*s}}",
                        (int)plan.len, (const char *)plan.data);
    assert(size > 0 && (size_t)size < sizeof(request));
    api->release(plan);
    char *result = response(request, code);
    char *status = response("\"status\"", FAUX_OK);
    identity(status, expected);
    check_number(field(status, "\"generation\":"), generation);
    free(status);
    return result;
}

static void history(char **paths, Publication base, Publication edited, FauxBuffer latest) {
    FauxBuffer skipped = read_file(paths[0]), failed = read_file(paths[1]);
    FauxBuffer jump = read_file(paths[2]), back = read_file(paths[3]), result;
    FauxBuffer original = command(span("\"export\""));
    expect(receive, FAUX_OK, "5", NULL);
    /* Ordinary prepare_project still requires a direct parent. */
    assert(api->call(host, view(skipped), NULL, NULL, &result) == FAUX_CONFLICT);
    api->release(result);
    /* The converter runs against the selected archive, while status and export stay on base. */
    char *error = select_release(failed, FAUX_FAILED, base, 0);
    assert(strstr(error, "DivideZero") && strstr(error, "service::reject"));
    assert(strstr(error, edited.version) && strstr(error, edited.source));
    char location[64];
    /* reject follows broken on the next line of the generated service fixture. */
    int size = snprintf(location, sizeof(location), "service.fox:%lu:", strtoul(edited.location, NULL, 10) + 1);
    assert(size > 0 && (size_t)size < sizeof(location) && strstr(error, location));
    free(error);
    same_output("\"export\"", original);
    free(select_release(jump, FAUX_OK, edited, 1));
    same_output("\"export\"", latest);
    expect(receive, FAUX_OK, "12", NULL);
    free(select_release(back, FAUX_OK, base, 2));
    same_output("\"export\"", original);
    reject(jump);
    expect(receive, FAUX_OK, "17", NULL);
    api->release(original);
    free(skipped.data);
    free(failed.data);
    free(jump.data);
    free(back.data);
}

int main(int argc, char **argv) {
    api = faux_host_api(1);
    assert(argc == 19 && api && api->open_linked && !api->open_package);
    FauxBuffer base = read_file(argv[1]), catalog = read_file(argv[2]), bare = read_file(argv[3]), result;
    FauxBuffer comment = read_file(argv[4]), stale = read_file(argv[5]), change = read_file(argv[6]);
    Publication first = {argv[11], argv[7], argv[13]}, notes = {argv[11], argv[8], argv[14]};
    Publication edited = {argv[12], argv[9], argv[14]}, detached = {argv[11], NULL, NULL};
    FauxBuffer attach = read_file(argv[10]);

    assert(api->open(view(base), &host, &result) == FAUX_OK);
    api->release(result);
    expect(receive, FAUX_OK, "5", NULL);
    adopt(comment, first, notes);
    expect(receive, FAUX_OK, "10", NULL);
    FauxBuffer annotated = command(span("\"export\""));
    reject(stale);
    try_project(change, notes, edited);
    expect(receive, FAUX_OK, "17", NULL);
    FauxBuffer reference = command(span("\"export\""));
    api->close(host);

    assert(api->open_linked(view(base), view(catalog), resolve, &host, &result) == FAUX_OK);
    api->release(result);
    initial_report();
    expect(receive, FAUX_OK, "5", NULL);
    adopt(comment, first, notes);
    initial_report();
    expect(receive, FAUX_OK, "10", NULL);
    same_output("\"export\"", annotated);
    char *before = selection();
    char *saved = response("\"checkpoint\"", FAUX_OK);
    api->close(host);

    /* A fresh instance must open the annotated revision despite identical code. */
    open_revision(view(base), view(annotated), view(catalog), FAUX_OK);
    initial_report();
    contains("\"status\"", "\"generation\":0", 1);
    revision(notes.source);
    same_output("\"export\"", annotated);
    expect(receive, FAUX_OK, "5", NULL);
    api->close(host);

    /* Explicitly dropping or supplying the source must also survive the equal-P shortcut. */
    open_revision(view(base), view(bare), view(catalog), FAUX_OK);
    initial_report();
    expect("\"project\"", FAUX_UNAVAILABLE, NULL, NULL);
    contains("\"status\"", "\"projectRevision\"", 0);
    expect(receive, FAUX_OK, "5", NULL);
    adopt(attach, detached, notes);
    initial_report();
    same_output("\"export\"", annotated);
    expect(receive, FAUX_OK, "10", NULL);
    api->close(host);
    open_revision(view(bare), view(annotated), view(catalog), FAUX_OK);
    revision(notes.source);
    same_output("\"export\"", annotated);
    api->close(host);

    open_record(view(base), ",\"resume\":", span(saved), view(catalog), FAUX_OK);
    contains("\"status\"", "\"generation\":1", 1);
    revision(notes.source);
    same_output("\"export\"", annotated);
    char *after = selection();
    assert(!strcmp(before, after));
    free(before);
    free(after);
    /* P and g both match the prepared input. Only S is stale. */
    reject(stale);
    same_output("\"export\"", annotated);
    try_project(change, notes, edited);
    contains("\"report\"", "\"bytecode\":{}", 0);
    contains("\"report\"", "\"compiled\":[]", 1);
    expect(receive, FAUX_OK, "17", NULL);
    same_output("\"export\"", reference);
    api->close(host);

    /* Keep the complete current archive, but pair it with the other revision in state. */
    char *state = strstr(saved, "\"state\":\"");
    assert(state && strlen(first.source) == strlen(notes.source));
    const char *key = "\\\"projectRevision\\\":\\\"";
    char *revision_in_state = strstr(state, key);
    assert(revision_in_state);
    revision_in_state += strlen(key);
    assert(!strncmp(revision_in_state, notes.source, strlen(notes.source)));
    memcpy(revision_in_state, first.source, strlen(first.source));
    open_record(view(base), ",\"resume\":", span(saved), view(catalog), FAUX_STALE);

    assert(api->open(view(base), &host, &result) == FAUX_OK);
    api->release(result);
    history(argv + 15, first, edited, reference);
    api->close(host);
    assert(api->open_linked(view(base), view(catalog), resolve, &host, &result) == FAUX_OK);
    api->release(result);
    history(argv + 15, first, edited, reference);
    initial_report();
    api->close(host);

    free(saved);
    free(base.data);
    free(catalog.data);
    free(bare.data);
    free(comment.data);
    free(stale.data);
    free(change.data);
    free(attach.data);
    api->release(annotated);
    api->release(reference);
    puts("source project: reference and linked 5 10 17");
    puts("archive switch: reference and linked 5 12 17");
}
