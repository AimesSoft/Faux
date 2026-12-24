char * _Nonnull faux_surface(void * _Nullable layer, const char * _Nonnull request);
void faux_surface_free(char * _Nonnull value);
// 音频线程调用：填满左右各 frames 个 48 kHz 样本。
void faux_sound_render(float * _Nonnull left, float * _Nonnull right, unsigned int frames);
void faux_sound_open(_Bool open);
