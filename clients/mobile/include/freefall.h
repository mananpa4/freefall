// The Freefall brain inside an app. The messages are JSON; the top of
// clients/mobile/src/lib.rs lists them.
#ifndef FREEFALL_H
#define FREEFALL_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct Phone FreefallPhone;

// Null on failure; then *error is a message (release it).
FreefallPhone *freefall_new(const char *settings, char **error);
bool freefall_send(const FreefallPhone *phone, const char *message);
bool freefall_frame(const FreefallPhone *phone, const uint8_t *jpeg, size_t len, const char *about);
// Waits up to timeout_ms. Null when there is nothing; release the text.
char *freefall_next(const FreefallPhone *phone, uint32_t timeout_ms);
void freefall_text_free(char *text);
// No other call may still be using the session.
void freefall_free(FreefallPhone *phone);

#endif
