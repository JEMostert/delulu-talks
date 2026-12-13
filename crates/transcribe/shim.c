// A small, stable C surface over transcribe.cpp's versioned parameter structs, so
// the Rust side never mirrors their layout. One model and one session per handle.
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <transcribe.h>

typedef struct delulu_transcribe {
    struct transcribe_model *   model;
    struct transcribe_session * session;
} delulu_transcribe;

static void set_error(char * err, size_t len, const char * what, int status) {
    if (err && len) {
        snprintf(err, len, "%s: %s", what, transcribe_status_string(status));
    }
}

// Registers the compiled-in backends once; later calls are no-ops in transcribe.cpp.
int delulu_transcribe_load(const char * path, const char * arch, bool gpu, int threads,
                           delulu_transcribe ** out, char * err, size_t len) {
    *out = NULL;
    int st = transcribe_init_backends_default();
    if (st != TRANSCRIBE_OK) {
        set_error(err, len, "backends", st);
        return st;
    }
    struct transcribe_model_load_params lp;
    transcribe_model_load_params_init(&lp);
#ifdef __APPLE__
    lp.backend = gpu ? TRANSCRIBE_BACKEND_METAL : TRANSCRIBE_BACKEND_CPU;
#else
    lp.backend = gpu ? TRANSCRIBE_BACKEND_VULKAN : TRANSCRIBE_BACKEND_CPU;
#endif
    struct transcribe_model * model = NULL;
    st = transcribe_model_load_file(path, &lp, &model);
    if (st != TRANSCRIBE_OK) {
        set_error(err, len, "load", st);
        return st;
    }
    if (strcmp(transcribe_model_arch_string(model), arch) != 0) {
        transcribe_model_free(model);
        set_error(err, len, "load", TRANSCRIBE_ERR_UNSUPPORTED_ARCH);
        return TRANSCRIBE_ERR_UNSUPPORTED_ARCH;
    }
    struct transcribe_session_params sp;
    transcribe_session_params_init(&sp);
    sp.n_threads = threads;
    struct transcribe_session * session = NULL;
    st = transcribe_session_init(model, &sp, &session);
    if (st != TRANSCRIBE_OK) {
        transcribe_model_free(model);
        set_error(err, len, "session", st);
        return st;
    }
    delulu_transcribe * h = malloc(sizeof *h);
    if (!h) {
        transcribe_session_free(session);
        transcribe_model_free(model);
        set_error(err, len, "memory", TRANSCRIBE_ERR_OOM);
        return TRANSCRIBE_ERR_OOM;
    }
    h->model   = model;
    h->session = session;
    *out       = h;
    return TRANSCRIBE_OK;
}

// The text stays owned by the session until the next run or free.
int delulu_transcribe_run(delulu_transcribe * h, const float * samples, int n, const char * language,
                          const char * const * vocabulary, int32_t n_vocabulary, transcribe_abort_callback abort,
                          void * user, const char ** text, char * err, size_t len) {
    *text = NULL;
    transcribe_set_abort_callback(h->session, abort, user);
    struct transcribe_run_params rp;
    transcribe_run_params_init(&rp);
    rp.language = language;
    rp.vocabulary = vocabulary;
    rp.n_vocabulary = n_vocabulary;
    rp.timestamps = TRANSCRIBE_TIMESTAMPS_NONE;
    int st = transcribe_run(h->session, samples, n, &rp);
    transcribe_set_abort_callback(h->session, NULL, NULL);
    if (st != TRANSCRIBE_OK) {
        set_error(err, len, "transcribe", st);
        return st;
    }
    const char * t = transcribe_full_text(h->session);
    *text = t ? t : "";
    return TRANSCRIBE_OK;
}

const char * delulu_transcribe_backend(const delulu_transcribe * h) {
    const char * b = transcribe_model_backend(h->model);
    return b ? b : "";
}

void delulu_transcribe_free(delulu_transcribe * h) {
    if (h) {
        transcribe_session_free(h->session);
        transcribe_model_free(h->model);
        free(h);
    }
}
