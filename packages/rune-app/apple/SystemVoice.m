#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#include <math.h>
#include <stdint.h>

// Text to mono PCM16 by macOS' and iOS' installed voices, without playing it. The synthesizer is
// driven from the main queue, whose run loop the application runs; the native side polls from its
// own thread (`platform/speech/system_voice/apple.rs`).

typedef NS_ENUM(int32_t, CodeNomadSpeechState) {
    CodeNomadSpeaking = 0,
    CodeNomadDone = 1,
    CodeNomadFailed = 2,
};

/// A synthesizer that sends nothing for this long is given up.
static const NSTimeInterval kSilence = 30;
/// How long audio may still arrive after the delegate reported the end.
static const NSTimeInterval kTail = 0.5;

bool codenomad_speech_available(void);
void *codenomad_speech_start(const uint8_t *text, size_t length, const char *language);
int32_t codenomad_speech_state(void *handle);
const uint8_t *codenomad_speech_audio(void *handle, uint32_t *rate, size_t *length);
void codenomad_speech_close(void *handle);

static NSTimeInterval now(void) {
    return [NSProcessInfo processInfo].systemUptime;
}

/// The default voice of `language`, such as `fr` or `pt-BR`; nil, the system's own, when `language`
/// is empty or has no installed voice.
static AVSpeechSynthesisVoice *voiceFor(NSString *language) {
    if (language.length == 0) {
        return nil;
    }
    NSDictionary<NSString *, NSString *> *regions = @{
        @"de" : @"de-DE", @"en" : @"en-US", @"es" : @"es-ES", @"fr" : @"fr-FR",
        @"he" : @"he-IL", @"ja" : @"ja-JP", @"ne" : @"ne-NP", @"ru" : @"ru-RU",
        @"tr" : @"tr-TR", @"zh-Hans" : @"zh-CN",
    };
    // The user's own region of the language first, such as `fr-CA`.
    NSString *current = [AVSpeechSynthesisVoice currentLanguageCode];
    NSString *tag = [current hasPrefix:[language stringByAppendingString:@"-"]]
                        ? current
                        : (regions[language] ?: language);
    AVSpeechSynthesisVoice *voice = [AVSpeechSynthesisVoice voiceWithLanguage:tag];
    if (voice) return voice;
    NSString *prefix = [[[tag componentsSeparatedByString:@"-"] firstObject] stringByAppendingString:@"-"];
    for (AVSpeechSynthesisVoice *installed in [AVSpeechSynthesisVoice speechVoices]) {
        if ([installed.language hasPrefix:prefix]) return installed;
    }
    return nil;
}

/// One text. Its mutable state is guarded by itself; `synthesizer` belongs to the main queue.
@interface CodeNomadSpeech : NSObject <AVSpeechSynthesizerDelegate> {
  @public
    AVSpeechSynthesizer *synthesizer;
    NSMutableData *pcm;
    uint32_t rate;
    CodeNomadSpeechState state;
    BOOL finished;
    NSTimeInterval heard;
}
@end

@implementation CodeNomadSpeech

- (instancetype)init {
    if ((self = [super init])) {
        pcm = [NSMutableData data];
        heard = now();
    }
    return self;
}

- (void)begin:(NSString *)text language:(NSString *)language {
    @synchronized(self) {
        if (state != CodeNomadSpeaking) {
            return;
        }
        heard = now();
    }
    synthesizer = [[AVSpeechSynthesizer alloc] init];
    synthesizer.delegate = self;
    AVSpeechUtterance *utterance = [[AVSpeechUtterance alloc] initWithString:text];
    utterance.voice = voiceFor(language);
    // The synthesizer keeps this block, which keeps the session, until `end`.
    [synthesizer writeUtterance:utterance
               toBufferCallback:^(AVAudioBuffer *buffer) {
                 [self receive:buffer];
               }];
}

/// An empty buffer ends the text.
- (void)receive:(AVAudioBuffer *)buffer {
    @synchronized(self) {
        if (state != CodeNomadSpeaking) {
            return;
        }
        heard = now();
        if (![buffer isKindOfClass:[AVAudioPCMBuffer class]]) {
            state = CodeNomadFailed;
            return;
        }
        AVAudioPCMBuffer *audio = (AVAudioPCMBuffer *)buffer;
        NSUInteger frames = audio.frameLength;
        if (frames == 0) {
            state = CodeNomadDone;
            return;
        }
        uint32_t sampleRate = (uint32_t)audio.format.sampleRate;
        float *const *floats = audio.floatChannelData;
        int16_t *const *shorts = audio.int16ChannelData;
        int32_t *const *ints = audio.int32ChannelData;
        if ((rate != 0 && rate != sampleRate) || (!floats && !shorts && !ints)) {
            state = CodeNomadFailed;
            return;
        }
        rate = sampleRate;
        NSUInteger start = pcm.length;
        [pcm increaseLengthBy:frames * sizeof(int16_t)];
        int16_t *out = (int16_t *)((uint8_t *)pcm.mutableBytes + start);
        // The first channel is enough for a voice.
        NSUInteger stride = audio.stride;
        for (NSUInteger i = 0; i < frames; i++) {
            if (floats) {
                out[i] = (int16_t)(fmaxf(-1, fminf(1, floats[0][i * stride])) * INT16_MAX);
            } else if (shorts) {
                out[i] = shorts[0][i * stride];
            } else {
                out[i] = (int16_t)(ints[0][i * stride] >> 16);
            }
        }
    }
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)sender
    didFinishSpeechUtterance:(AVSpeechUtterance *)utterance {
    (void)sender;
    (void)utterance;
    @synchronized(self) {
        finished = YES;
        heard = now();
    }
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)sender
    didCancelSpeechUtterance:(AVSpeechUtterance *)utterance {
    (void)sender;
    (void)utterance;
    @synchronized(self) {
        if (state == CodeNomadSpeaking) {
            state = CodeNomadFailed;
        }
    }
}

- (void)end {
    synthesizer.delegate = nil;
    [synthesizer stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
    synthesizer = nil;
}

@end

bool codenomad_speech_available(void) {
    @autoreleasepool {
        return [AVSpeechSynthesisVoice speechVoices].count > 0;
    }
}

/// Copies `text` and `language`. The session is released by `codenomad_speech_close`.
void *codenomad_speech_start(const uint8_t *text, size_t length, const char *language) {
    @autoreleasepool {
        NSString *string = [[NSString alloc] initWithBytes:text
                                                    length:length
                                                  encoding:NSUTF8StringEncoding];
        NSString *tag = [NSString stringWithUTF8String:language];
        if (!string || !tag) {
            return NULL;
        }
        CodeNomadSpeech *session = [[CodeNomadSpeech alloc] init];
        dispatch_async(dispatch_get_main_queue(), ^{
          [session begin:string language:tag];
        });
        return (__bridge_retained void *)session;
    }
}

int32_t codenomad_speech_state(void *handle) {
    CodeNomadSpeech *session = (__bridge CodeNomadSpeech *)handle;
    @synchronized(session) {
        if (session->state == CodeNomadSpeaking) {
            NSTimeInterval quiet = now() - session->heard;
            if (session->finished && quiet > kTail) {
                session->state = session->pcm.length ? CodeNomadDone : CodeNomadFailed;
            } else if (quiet > kSilence) {
                session->state = CodeNomadFailed;
            }
        }
        return session->state;
    }
}

/// The audio of a done session, which no longer changes; valid until the session is closed.
const uint8_t *codenomad_speech_audio(void *handle, uint32_t *rate, size_t *length) {
    CodeNomadSpeech *session = (__bridge CodeNomadSpeech *)handle;
    @synchronized(session) {
        if (session->state != CodeNomadDone) {
            return NULL;
        }
        *rate = session->rate;
        *length = session->pcm.length;
        return session->pcm.bytes;
    }
}

/// Stops an unfinished synthesis; audio that still arrives is dropped.
void codenomad_speech_close(void *handle) {
    CodeNomadSpeech *session = (__bridge_transfer CodeNomadSpeech *)handle;
    @synchronized(session) {
        if (session->state == CodeNomadSpeaking) {
            session->state = CodeNomadFailed;
        }
    }
    // After `begin`, which the same queue runs first.
    dispatch_async(dispatch_get_main_queue(), ^{
      [session end];
    });
}
