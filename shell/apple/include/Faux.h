#pragma once
/* Request and paths are borrowed UTF-8 C strings. Keep a session on one calling
   thread. Release each JSON reply exactly once, including error replies. */
char * _Nonnull faux_apple_request(const char * _Nonnull request, const char * _Nonnull mods,
                                   const char * _Nonnull data, const char * _Nonnull cache);
void faux_apple_free(char * _Nonnull reply);
