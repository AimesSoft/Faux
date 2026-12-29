#ifndef FAUX_HOST_H
#define FAUX_HOST_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct FauxHost FauxHost;
typedef struct { const uint8_t *data; size_t len; } FauxSpan;
typedef struct { uint8_t *data; size_t len; } FauxBuffer;

enum FauxStatus {
    FAUX_OK = 0, FAUX_INVALID = 1, FAUX_STALE = 2, FAUX_BLOCKED = 3,
    FAUX_CONFLICT = 4, FAUX_UNAVAILABLE = 5, FAUX_FAULT = 6,
    FAUX_CANCELLED = 7, FAUX_FAILED = 8, FAUX_PANIC = 9
};

/* The writer copies a JSON value during this callback. Call it once on success.
   The request, writer and destination expire on return. Do not unwind through C. */
typedef uint32_t (*FauxWrite)(void *destination, FauxSpan value);
typedef uint32_t (*FauxCallback)(void *context, FauxSpan request, FauxWrite write, void *destination);

/* Return NULL for unknown symbols. New generated tables also advertise the
   identity check on first open. Older tables work with the original release. */
#define FAUX_LINKED_IDENTITY "faux_linked_identity_v1"
typedef void *(*FauxResolve)(FauxSpan symbol);

enum FauxProfile { FAUX_PLATFORM = 0, FAUX_JIT = 1, FAUX_INTERPRETER = 2 };

typedef struct {
    uint32_t version;
    size_t size;
    /* All spans are borrowed UTF-8 JSON and need no trailing NUL.
       Each output, including an error, must be released exactly once. */
    uint32_t (*open)(FauxSpan release, FauxHost **instance, FauxBuffer *out);
    /* Any thread can call. Concurrent or recursive entry reports FAUX_BLOCKED.
       Callback/context are optional and borrowed only for this call. */
    uint32_t (*call)(const FauxHost *instance, FauxSpan command, FauxCallback callback,
                     void *context, FauxBuffer *out);
    /* Call once after all callers have returned. Pending external effects may persist. */
    void (*close)(FauxHost *instance);
    void (*release)(FauxBuffer out);
    /* Native feature only. When absent the two functions below are NULL.
       Static-only targets expose open_linked and leave open_package NULL.
       Directory is a UTF-8 path to a trusted application package. */
    uint32_t (*open_package)(FauxSpan directory, uint32_t profile, FauxHost **instance, FauxBuffer *out);
    /* Supply release, catalog and symbols from one trusted build. To reopen a
       changed program, pass {"base": <trusted release>, "current": <export>}
       as release, the original catalog bytes and the generated resolver. This
       checks the base/catalog identity and replans the current definitions.
       The current release selects its exact source revision, even when the
       program version is unchanged. This starts with fresh state.
       Pass {"base": <trusted release>, "resume":
       <checkpoint result>} to restore a drained instance and its definitions.
       The resolver is borrowed during
       open. Its function addresses must remain valid for the process. */
    uint32_t (*open_linked)(FauxSpan release, FauxSpan catalog, FauxResolve resolver,
                            FauxHost **instance, FauxBuffer *out);
    /* Same contract as call. The callback request includes a concrete layout
       with params, result, and for nominal values a schema string. Preserve the
       entire layout for replay. Check size before using this field. */
    uint32_t (*call_typed)(const FauxHost *instance, FauxSpan command, FauxCallback callback,
                           void *context, FauxBuffer *out);
    /* Optional, like open_package. Check size and pointer. The checkpoint is
       the full JSON result of "checkpoint". No host-side handles are restored. */
    uint32_t (*resume_package)(FauxSpan directory, uint32_t profile, FauxSpan checkpoint,
                               FauxHost **instance, FauxBuffer *out);
} FauxHostApi;

/* The table lives for the duration of the process. Unsupported versions return NULL. */
const FauxHostApi *faux_host_api(uint32_t version);

#ifdef __cplusplus
}
#endif
#endif
