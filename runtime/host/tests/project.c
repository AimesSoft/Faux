#include "client.h"

static const char *receive = "{\"invoke\":{\"entry\":\"service::receive\",\"args\":[\"two\"]}}";

static void revision(const char *id) {
    char key[128];
    int size = snprintf(key, sizeof(key), "\"projectRevision\":\"%s\"", id);
    assert(*id && size > 0 && (size_t)size < sizeof(key));
    contains("\"status\"", key, 1);
    contains("\"project\"", key, 1);
}

static void adopt(FauxBuffer query, const char *base, const char *next) {
    FauxBuffer plan = command(view(query));
    assert(plan.len && plan.len <= 20);
    if (base) { revision(base); }
    else { expect("\"project\"", FAUX_UNAVAILABLE, NULL, NULL); }
    char request[128];
    int size = snprintf(request, sizeof(request), "{\"adopt_plan\":{\"id\":%.*s}}",
                        (int)plan.len, (const char *)plan.data);
    api->release(plan);
    assert(size > 0 && (size_t)size < sizeof(request));
    expect(request, FAUX_OK, NULL, NULL);
    revision(next);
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
static void try_project(FauxBuffer query, const char *base, const char *next) {
    FauxBuffer plan = command(view(query));
    assert(plan.len && plan.len <= 20);
    char token[21] = {0};
    memcpy(token, plan.data, plan.len);
    api->release(plan);
    char *trial = query_id("trial_plan", token);
    char work[160];
    int size = snprintf(work, sizeof(work),
        "{\"trial_work\":{\"id\":%s,\"entry\":\"service::receive\",\"args\":[\"two\"]}}", trial);
    assert(size > 0 && (size_t)size < sizeof(work));
    contains(work, "\"value\":17", 1);
    contains(work, "\"value\":24", 1);
    revision(base);
    free(query_id("promote", trial));
    free(trial);
    revision(next);
}

int main(int argc, char **argv) {
    api = faux_host_api(1);
    assert(argc == 11 && api && api->open_linked && !api->open_package);
    FauxBuffer base = read_file(argv[1]), catalog = read_file(argv[2]), bare = read_file(argv[3]), result;
    FauxBuffer comment = read_file(argv[4]), stale = read_file(argv[5]), change = read_file(argv[6]);
    const char *first = argv[7], *notes = argv[8], *edited = argv[9];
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
    revision(notes);
    same_output("\"export\"", annotated);
    expect(receive, FAUX_OK, "5", NULL);
    api->close(host);

    /* Explicitly dropping or supplying the source must also survive the equal-P shortcut. */
    open_revision(view(base), view(bare), view(catalog), FAUX_OK);
    initial_report();
    expect("\"project\"", FAUX_UNAVAILABLE, NULL, NULL);
    contains("\"status\"", "\"projectRevision\"", 0);
    expect(receive, FAUX_OK, "5", NULL);
    adopt(attach, NULL, notes);
    initial_report();
    same_output("\"export\"", annotated);
    expect(receive, FAUX_OK, "10", NULL);
    api->close(host);
    open_revision(view(bare), view(annotated), view(catalog), FAUX_OK);
    revision(notes);
    same_output("\"export\"", annotated);
    api->close(host);

    open_record(view(base), ",\"resume\":", span(saved), view(catalog), FAUX_OK);
    contains("\"status\"", "\"generation\":1", 1);
    revision(notes);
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
    assert(state && strlen(first) == strlen(notes));
    const char *key = "\\\"projectRevision\\\":\\\"";
    char *revision_in_state = strstr(state, key);
    assert(revision_in_state);
    revision_in_state += strlen(key);
    assert(!strncmp(revision_in_state, notes, strlen(notes)));
    memcpy(revision_in_state, first, strlen(first));
    open_record(view(base), ",\"resume\":", span(saved), view(catalog), FAUX_STALE);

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
}
