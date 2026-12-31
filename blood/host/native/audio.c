// winmm capture and playback, and MCI for MP3 (../audio.blood). A driver that refuses to give a
// buffer back keeps it: leaking is the only safe answer. Elsewhere audio.blood runs the sound
// server's own programs, and these only satisfy the linker.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#ifdef _WIN32
#include <stdlib.h>
#include <string.h>
#include <windows.h>
#include <mmsystem.h>

#define BUFFERS 4

static bool done(const WAVEHDR *header) {
    if (!(*(volatile const DWORD *)&header->dwFlags & WHDR_DONE)) return false;
    MemoryBarrier();  // the driver's writes to the buffer are visible once the flag is
    return true;
}

static WAVEFORMATEX pcm16(uint32_t rate, uint32_t channels) {
    return (WAVEFORMATEX){.wFormatTag = WAVE_FORMAT_PCM, .nChannels = (WORD)channels, .nSamplesPerSec = rate,
                          .nAvgBytesPerSec = rate * channels * 2, .nBlockAlign = (WORD)(channels * 2), .wBitsPerSample = 16};
}

uint32_t cnh_audio_devices(bool input) { return input ? waveInGetNumDevs() : waveOutGetNumDevs(); }

typedef struct {
    HWAVEIN device;
    HANDLE event;
    WAVEHDR headers[BUFFERS];
    uint32_t bytes, prepared, next, queued;
    bool flushed;
} Recorder;

bool cnh_rec_close(uint64_t handle) {
    Recorder *r = (Recorder *)(uintptr_t)handle;
    bool released = true, ok = true;
    if (r->device) {
        waveInStop(r->device);
        ok = waveInReset(r->device) == MMSYSERR_NOERROR;
        for (uint32_t i = 0; i < r->prepared; i++)
            released &= waveInUnprepareHeader(r->device, &r->headers[i], sizeof(WAVEHDR)) == MMSYSERR_NOERROR;
        // A driver refusing both release and close may still write to the buffers and signal.
        if (waveInClose(r->device) != MMSYSERR_NOERROR) return false;
    }
    for (uint32_t i = 0; i < BUFFERS; i++)
        if (released) free(r->headers[i].lpData);
    CloseHandle(r->event);
    if (released) free(r);
    return ok && released;
}

// Mono 16-bit capture in `chunk_bytes` rolling buffers; started on return.
uint64_t cnh_rec_open(uint32_t rate, uint32_t chunk_bytes) {
    Recorder *r = calloc(1, sizeof *r);
    if (!r) return 0;
    r->bytes = chunk_bytes;
    WAVEFORMATEX format = pcm16(rate, 1);
    if (!(r->event = CreateEventW(NULL, FALSE, FALSE, NULL))) return free(r), 0;
    bool ok = waveInOpen(&r->device, WAVE_MAPPER, &format, (DWORD_PTR)r->event, 0, CALLBACK_EVENT) == MMSYSERR_NOERROR;
    if (!ok) r->device = NULL;
    for (uint32_t i = 0; ok && i < BUFFERS; i++) {
        WAVEHDR *h = &r->headers[i];
        h->lpData = malloc(chunk_bytes);
        h->dwBufferLength = chunk_bytes;
        ok = h->lpData && waveInPrepareHeader(r->device, h, sizeof *h) == MMSYSERR_NOERROR;
        if (!ok) break;
        r->prepared++;
        ok = waveInAddBuffer(r->device, h, sizeof *h) == MMSYSERR_NOERROR;
        r->queued += ok;
    }
    if (ok && waveInStart(r->device) == MMSYSERR_NOERROR) return (uint64_t)(uintptr_t)r;
    cnh_rec_close((uint64_t)(uintptr_t)r);
    return 0;
}

// The next filled buffer, strictly in submission order: its size, 0 if none within `wait_ms`, -1 on failure.
int64_t cnh_rec_read(uint64_t handle, uint8_t *out, size_t cap, uint32_t wait_ms) {
    Recorder *r = (Recorder *)(uintptr_t)handle;
    for (int waited = 0;; waited = 1) {
        while (r->queued) {
            WAVEHDR *h = &r->headers[r->next];
            if (!done(h)) break;
            size_t n = h->dwBytesRecorded < r->bytes ? h->dwBytesRecorded : r->bytes;
            n = (n < cap ? n : cap) & ~(size_t)1;
            memcpy(out, h->lpData, n);
            h->dwBytesRecorded = 0;
            r->next = (r->next + 1) % BUFFERS;
            r->queued--;
            if (!r->flushed) {
                if (waveInAddBuffer(r->device, h, sizeof *h) != MMSYSERR_NOERROR) return -1;
                r->queued++;
            }
            if (n) return (int64_t)n;
        }
        if (waited || r->flushed || !wait_ms) return 0;
        WaitForSingleObject(r->event, wait_ms);
    }
}

// Returns the partial buffers: reads drain them without queueing again.
bool cnh_rec_flush(uint64_t handle) {
    Recorder *r = (Recorder *)(uintptr_t)handle;
    r->flushed = true;
    return waveInReset(r->device) == MMSYSERR_NOERROR;
}

typedef struct Block {
    struct Block *next;
    WAVEHDR header;
    uint8_t data[];
} Block;

typedef struct {
    HWAVEOUT device;
    HANDLE event;
    Block *head, *tail;
} Player;

uint64_t cnh_play_open(uint32_t rate, uint32_t channels) {
    Player *p = calloc(1, sizeof *p);
    if (!p) return 0;
    WAVEFORMATEX format = pcm16(rate, channels);
    if (!(p->event = CreateEventW(NULL, FALSE, FALSE, NULL))) return free(p), 0;
    if (waveOutOpen(&p->device, WAVE_MAPPER, &format, (DWORD_PTR)p->event, 0, CALLBACK_EVENT) == MMSYSERR_NOERROR)
        return (uint64_t)(uintptr_t)p;
    CloseHandle(p->event);
    free(p);
    return 0;
}

bool cnh_play_write(uint64_t handle, const uint8_t *data, size_t len) {
    Player *p = (Player *)(uintptr_t)handle;
    Block *b = len && len <= MAXDWORD ? calloc(1, sizeof *b + len) : NULL;
    if (!b) return false;
    memcpy(b->data, data, len);
    b->header.lpData = (LPSTR)b->data;
    b->header.dwBufferLength = (DWORD)len;
    if (waveOutPrepareHeader(p->device, &b->header, sizeof b->header) != MMSYSERR_NOERROR) return free(b), false;
    *(p->tail ? &p->tail->next : &p->head) = b;
    p->tail = b;
    return waveOutWrite(p->device, &b->header, sizeof b->header) == MMSYSERR_NOERROR;
}

// Frees finished buffers, or all of them after a reset; returns the bytes of those the driver played.
static uint64_t reclaim(Player *p, bool reset) {
    uint64_t played = 0;
    while (p->head && (reset || done(&p->head->header))) {
        Block *b = p->head;
        if (waveOutUnprepareHeader(p->device, &b->header, sizeof b->header) != MMSYSERR_NOERROR) break;
        played += b->header.dwBufferLength;
        p->head = b->next;
        if (!p->head) p->tail = NULL;
        free(b);
    }
    return played;
}

// Bytes the driver finished since the last call, waiting up to `wait_ms` for a first one.
uint64_t cnh_play_poll(uint64_t handle, uint32_t wait_ms) {
    Player *p = (Player *)(uintptr_t)handle;
    uint64_t played = reclaim(p, false);
    if (!played && p->head && wait_ms) {
        WaitForSingleObject(p->event, wait_ms);
        played = reclaim(p, false);
    }
    return played;
}

bool cnh_play_pending(uint64_t handle) { return ((Player *)(uintptr_t)handle)->head != NULL; }

// Silences at once. Returns the bytes that had already played.
uint64_t cnh_play_flush(uint64_t handle) {
    Player *p = (Player *)(uintptr_t)handle;
    uint64_t played = reclaim(p, false);
    if (waveOutReset(p->device) == MMSYSERR_NOERROR) reclaim(p, true);
    return played;
}

bool cnh_play_close(uint64_t handle) {
    Player *p = (Player *)(uintptr_t)handle;
    cnh_play_flush(handle);
    if (waveOutClose(p->device) != MMSYSERR_NOERROR) return false;  // keep the callback target alive
    CloseHandle(p->event);
    bool clean = !p->head;
    if (clean) free(p);
    return clean;
}

// Sends one MCI command; the reply, when asked for, is UTF-8.
bool cnh_mci(const uint8_t *command, size_t len, uint8_t *reply, size_t cap, uint32_t *reply_len) {
    wchar_t wide[1024], answer[64] = {0};
    int n = len ? MultiByteToWideChar(CP_UTF8, 0, (const char *)command, (int)len, wide, 1023) : 0;
    wide[n] = 0;
    *reply_len = 0;
    if (!n || mciSendStringW(wide, answer, 64, NULL)) return false;
    int out = WideCharToMultiByte(CP_UTF8, 0, answer, (int)wcsnlen(answer, 63), (char *)reply, (int)cap, NULL, NULL);
    *reply_len = out > 0 ? (uint32_t)out : 0;
    return true;
}

#else
uint32_t cnh_audio_devices(bool input) { return (void)input, 0; }
uint64_t cnh_rec_open(uint32_t rate, uint32_t chunk_bytes) { return (void)rate, (void)chunk_bytes, 0; }
int64_t cnh_rec_read(uint64_t handle, uint8_t *out, size_t cap, uint32_t wait_ms) {
    return (void)handle, (void)out, (void)cap, (void)wait_ms, -1;
}
bool cnh_rec_flush(uint64_t handle) { return (void)handle, false; }
bool cnh_rec_close(uint64_t handle) { return (void)handle, false; }
uint64_t cnh_play_open(uint32_t rate, uint32_t channels) { return (void)rate, (void)channels, 0; }
bool cnh_play_write(uint64_t handle, const uint8_t *data, size_t len) { return (void)handle, (void)data, (void)len, false; }
uint64_t cnh_play_poll(uint64_t handle, uint32_t wait_ms) { return (void)handle, (void)wait_ms, 0; }
bool cnh_play_pending(uint64_t handle) { return (void)handle, false; }
uint64_t cnh_play_flush(uint64_t handle) { return (void)handle, 0; }
bool cnh_play_close(uint64_t handle) { return (void)handle, false; }
bool cnh_mci(const uint8_t *command, size_t len, uint8_t *reply, size_t cap, uint32_t *reply_len) {
    (void)command, (void)len, (void)reply, (void)cap;
    *reply_len = 0;
    return false;
}
#endif
