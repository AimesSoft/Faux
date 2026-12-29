#include "client.h"

static void submit(const char *file, const char *expected) {
    FauxBuffer request = read_file(file);
    FauxBuffer result = command(view(request));
    assert(equal(result, expected));
    fwrite(result.data, 1, result.len, stdout);
    putchar(' ');
    free(request.data);
    api->release(result);
    expect("{\"invoke\":{\"entry\":\"notebook::status\",\"args\":[]}}", FAUX_OK, "\"Adopted\"", NULL);
}

int main(int argc, char **argv) {
    api = faux_host_api(1);
    assert(argc == 7 && api && api->open_linked && !api->open_package);
    FauxBuffer program = read_file(argv[1]), catalog = read_file(argv[2]), result;
    assert(api->open_linked(view(program), view(catalog), resolve, &host, &result) == FAUX_OK);
    api->release(result);
    initial_report();
    FauxBuffer original = command(span("\"export\""));
    const char *score = "{\"invoke\":{\"entry\":\"notebook::score\",\"args\":[1]}}";
    submit(argv[3], "2");
    expect(score, FAUX_OK, "4", NULL);
    submit(argv[4], "4");
    expect(score, FAUX_OK, "7", NULL);
    FauxBuffer edited = command(span("\"export\""));
    char *before = selection();
    api->close(host);

    open_revision(view(program), view(edited), view(catalog), FAUX_OK);
    char *after = selection();
    assert(!strcmp(before, after));
    free(before);
    free(after);
    same_output("\"export\"", edited);
    expect(score, FAUX_OK, "7", NULL);
    expect("{\"invoke\":{\"entry\":\"growth::scale\",\"args\":[2]}}", FAUX_OK, "4", NULL);
    /* Checking edits on the linked target neither publishes nor changes the old plan. */
    char *version = response("{\"invoke\":{\"entry\":\"notebook::version\",\"args\":[]}}", FAUX_OK);
    char check[512];
    int size = snprintf(check, sizeof(check),
        "{\"check_edits\":{\"version\":%s,\"edits\":[{\"patch\":\"third::more\","
        "\"target\":\"bonus::tip\",\"key\":\"$entry\",\"op\":\"add\",\"value\":5}],"
        "\"name\":\"third::more\"}}", version);
    assert(size > 0 && (size_t)size < sizeof(check));
    free(version);
    char *report = response(check, FAUX_OK);
    assert(strstr(report, "\"candidate\":{") && strstr(report, "\"impact\":{"));
    assert(strstr(report, "\"change\":{") && strstr(report, "\"id\":\"third::more\""));
    free(report);
    same_output("\"export\"", edited);
    expect(score, FAUX_OK, "7", NULL);
    submit(argv[5], "7");
    expect(check, FAUX_STALE, NULL, NULL);
    expect(score, FAUX_OK, "12", NULL);
    submit(argv[6], "12");
    initial_report();
    expect(score, FAUX_OK, "2", NULL);
    same_output("\"export\"", original);
    puts("2");
    api->close(host);
    api->release(edited);
    api->release(original);
    free(program.data);
    free(catalog.data);
}
