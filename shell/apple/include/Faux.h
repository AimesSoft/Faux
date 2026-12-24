#pragma once
char * _Nonnull faux_apple_request(const char * _Nonnull request, const char * _Nonnull mods,
                                   const char * _Nonnull data, const char * _Nonnull cache);
void faux_apple_free(char * _Nonnull reply);
