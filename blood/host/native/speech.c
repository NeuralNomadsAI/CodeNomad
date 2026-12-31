// Windows' installed voices (../system_voice.blood). Elsewhere these only satisfy the linker.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#define COBJMACROS
#include <stdlib.h>
#include <string.h>
#include <windows.h>
#include <asyncinfo.h>
#include <roapi.h>
#include <winstring.h>
#include <windows.media.speechsynthesis.h>
#include <windows.storage.streams.h>

typedef __x_ABI_CWindows_CMedia_CSpeechSynthesis_CIInstalledVoicesStatic Voices;
typedef __x_ABI_CWindows_CMedia_CSpeechSynthesis_CIVoiceInformation Voice;
typedef __x_ABI_CWindows_CMedia_CSpeechSynthesis_CISpeechSynthesizer Synthesizer;
typedef __FIVectorView_1_Windows__CMedia__CSpeechSynthesis__CVoiceInformation VoiceList;
typedef __FIAsyncOperation_1_Windows__CMedia__CSpeechSynthesis__CSpeechSynthesisStream Speaking;
typedef __x_ABI_CWindows_CStorage_CStreams_CIDataReaderFactory ReaderFactory;
typedef __x_ABI_CWindows_CStorage_CStreams_CIDataReader Reader;
typedef __x_ABI_CWindows_CStorage_CStreams_CIInputStream Input;
typedef __x_ABI_CWindows_CStorage_CStreams_CIRandomAccessStream Random;

static const GUID iid_voices = {0x7d526ecc, 0x7533, 0x4c3f, {0x85, 0xbe, 0x88, 0x8c, 0x2b, 0xae, 0xeb, 0xdc}};
static const GUID iid_synthesizer = {0xce9f7c76, 0x97f4, 0x4ced, {0xad, 0x68, 0xd5, 0x1c, 0x45, 0x8e, 0x45, 0xc6}};
static const GUID iid_reader_factory = {0xd7527847, 0x57da, 0x4e15, {0x91, 0x4c, 0x06, 0x80, 0x66, 0x99, 0xa0, 0x98}};
static const GUID iid_input = {0x905a0fe2, 0xbc53, 0x11df, {0x8c, 0x49, 0x00, 0x1e, 0x4f, 0xc6, 0x86, 0xda}};
static const GUID iid_random = {0x905a0fe1, 0xbc53, 0x11df, {0x8c, 0x49, 0x00, 0x1e, 0x4f, 0xc6, 0x86, 0xda}};
static const GUID iid_async = {0x00000036, 0x0000, 0x0000, {0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46}};

static bool enter(void) {
    HRESULT hr = RoInitialize(RO_INIT_MULTITHREADED);
    if (hr == RPC_E_CHANGED_MODE) hr = RoInitialize(RO_INIT_SINGLETHREADED);
    return SUCCEEDED(hr);
}

static HSTRING string(const wchar_t *value) {
    HSTRING out = NULL;
    return SUCCEEDED(WindowsCreateString(value, (UINT32)wcslen(value), &out)) ? out : NULL;
}

static void release(void *object) {
    if (object) IUnknown_Release((IUnknown *)object);
}

static void *factory(const wchar_t *class_name, const GUID *iid) {
    HSTRING name = string(class_name);
    void *out = NULL;
    if (FAILED(RoGetActivationFactory(name, iid, &out))) out = NULL;
    WindowsDeleteString(name);
    return out;
}

// The tag of `voice` compared with `language`: 2 exact, 1 same primary language, 0 another.
static int match(Voice *voice, const wchar_t *language) {
    HSTRING tag = NULL;
    if (!voice || FAILED(voice->lpVtbl->get_Language(voice, &tag))) return 0;
    const wchar_t *own = WindowsGetStringRawBuffer(tag, NULL);
    size_t n = wcscspn(language, L"-");
    int score = !_wcsicmp(own, language) ? 2 : wcscspn(own, L"-") == n && !_wcsnicmp(own, language, n) ? 1 : 0;
    WindowsDeleteString(tag);
    return score;
}

// The installed voice of the language: the exact tag first, then the system's default.
static Voice *voice_for(Voices *voices, const wchar_t *language) {
    Voice *best = NULL, *next = NULL;
    VoiceList *list = NULL;
    int best_score = 0;
    if (SUCCEEDED(voices->lpVtbl->get_DefaultVoice(voices, &next)) && (best_score = match(next, language))) best = next;
    else release(next);
    UINT32 count = 0;
    if (SUCCEEDED(voices->lpVtbl->get_AllVoices(voices, &list))) list->lpVtbl->get_Size(list, &count);
    for (UINT32 i = 0; i < count && best_score < 2; i++) {
        next = NULL;
        if (FAILED(list->lpVtbl->GetAt(list, i, &next))) continue;
        int score = match(next, language);
        if (score > best_score) {
            release(best);
            best = next;
            best_score = score;
        } else {
            release(next);
        }
    }
    release(list);
    return best;
}

bool cnh_speech_available(void) {
    if (!enter()) return false;
    Voices *voices = factory(L"Windows.Media.SpeechSynthesis.SpeechSynthesizer", &iid_voices);
    VoiceList *list = NULL;
    UINT32 count = 0;
    if (voices && SUCCEEDED(voices->lpVtbl->get_AllVoices(voices, &list))) list->lpVtbl->get_Size(list, &count);
    release(list);
    release(voices);
    RoUninitialize();
    return count > 0;
}

typedef struct {
    Speaking *speaking;
    Reader *reader;
    UINT32 size;
} Speech;

// 0 while pending, 1 done, -1 failed.
static int32_t status(void *operation) {
    IAsyncInfo *info = NULL;
    AsyncStatus state = Error;
    if (SUCCEEDED(IUnknown_QueryInterface((IUnknown *)operation, &iid_async, (void **)&info))) info->lpVtbl->get_Status(info, &state);
    release(info);
    return state == Started ? 0 : state == Completed ? 1 : -1;
}

// Starts synthesizing `text`; 0 on failure. Poll, load, read and close on the same thread.
uint64_t cnh_speech_start(const uint8_t *text, size_t len, const uint8_t *language, size_t language_len) {
    wchar_t tag[64] = {0};
    if (!len || len > 1 << 20 || !enter()) return 0;
    Speech *speech = calloc(1, sizeof *speech);
    wchar_t *wide = malloc(len * sizeof *wide);
    int n = wide ? MultiByteToWideChar(CP_UTF8, 0, (const char *)text, (int)len, wide, (int)len) : 0;
    HSTRING input = NULL, name = string(L"Windows.Media.SpeechSynthesis.SpeechSynthesizer");
    if (n > 0 && FAILED(WindowsCreateString(wide, (UINT32)n, &input))) input = NULL;
    free(wide);
    IInspectable *object = NULL;
    Synthesizer *synthesizer = NULL;
    if (speech && input && SUCCEEDED(RoActivateInstance(name, &object)) &&
        SUCCEEDED(IInspectable_QueryInterface(object, &iid_synthesizer, (void **)&synthesizer))) {
        // Without a voice of that language, the system's own reads.
        if (language_len && language_len < 64 &&
            MultiByteToWideChar(CP_UTF8, 0, (const char *)language, (int)language_len, tag, 63)) {
            Voices *voices = factory(L"Windows.Media.SpeechSynthesis.SpeechSynthesizer", &iid_voices);
            Voice *voice = voices ? voice_for(voices, tag) : NULL;
            if (voice) synthesizer->lpVtbl->put_Voice(synthesizer, voice);
            release(voice);
            release(voices);
        }
        if (FAILED(synthesizer->lpVtbl->SynthesizeTextToStreamAsync(synthesizer, input, &speech->speaking)))
            speech->speaking = NULL;
    }
    release(synthesizer);
    release(object);
    WindowsDeleteString(input);
    WindowsDeleteString(name);
    if (speech && speech->speaking) return (uint64_t)(uintptr_t)speech;
    free(speech);
    RoUninitialize();
    return 0;
}

int32_t cnh_speech_poll(uint64_t handle) { return status(((Speech *)(uintptr_t)handle)->speaking); }

// Loads a finished synthesis: the size of its WAV file, 0 on failure. Once: Windows hands the
// stream out a single time.
size_t cnh_speech_load(uint64_t handle) {
    Speech *speech = (Speech *)(uintptr_t)handle;
    IInspectable *stream = NULL;
    Random *random = NULL;
    Input *input = NULL;
    ReaderFactory *readers = factory(L"Windows.Storage.Streams.DataReader", &iid_reader_factory);
    __FIAsyncOperation_1_UINT32 *loading = NULL;
    UINT64 size = 0;
    if (!speech->reader && readers && SUCCEEDED(speech->speaking->lpVtbl->GetResults(speech->speaking, (void *)&stream)) &&
        SUCCEEDED(IInspectable_QueryInterface(stream, &iid_random, (void **)&random)) &&
        SUCCEEDED(random->lpVtbl->get_Size(random, &size)) && size <= UINT32_MAX &&
        SUCCEEDED(IInspectable_QueryInterface(stream, &iid_input, (void **)&input)) &&
        SUCCEEDED(readers->lpVtbl->CreateDataReader(readers, input, &speech->reader)) &&
        SUCCEEDED(speech->reader->lpVtbl->LoadAsync(speech->reader, (UINT32)size, (void *)&loading))) {
        int32_t state;
        for (int i = 0; !(state = status(loading)) && i < 500; i++) Sleep(10);
        if (state != 1 || FAILED(loading->lpVtbl->GetResults(loading, &speech->size))) speech->size = 0;
    }
    release(loading);
    release(input);
    release(random);
    release(stream);
    release(readers);
    return speech->size;
}

bool cnh_speech_read(uint64_t handle, uint8_t *out, size_t cap) {
    Speech *speech = (Speech *)(uintptr_t)handle;
    return speech->reader && speech->size && cap >= speech->size &&
           SUCCEEDED(speech->reader->lpVtbl->ReadBytes(speech->reader, speech->size, out));
}

void cnh_speech_close(uint64_t handle) {
    Speech *speech = (Speech *)(uintptr_t)handle;
    IAsyncInfo *info = NULL;
    if (SUCCEEDED(IUnknown_QueryInterface((IUnknown *)speech->speaking, &iid_async, (void **)&info)))
        info->lpVtbl->Cancel(info);
    release(info);
    release(speech->reader);
    release(speech->speaking);
    free(speech);
    RoUninitialize();
}
#else
bool cnh_speech_available(void) { return false; }
uint64_t cnh_speech_start(const uint8_t *text, size_t len, const uint8_t *language, size_t language_len) {
    return (void)text, (void)len, (void)language, (void)language_len, 0;
}
int32_t cnh_speech_poll(uint64_t handle) { return (void)handle, -1; }
size_t cnh_speech_load(uint64_t handle) { return (void)handle, 0; }
bool cnh_speech_read(uint64_t handle, uint8_t *out, size_t cap) { return (void)handle, (void)out, (void)cap, false; }
void cnh_speech_close(uint64_t handle) { (void)handle; }
#endif
