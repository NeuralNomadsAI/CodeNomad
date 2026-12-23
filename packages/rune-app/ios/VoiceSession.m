#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#import <stdatomic.h>

// The audio session belongs to the whole app: every open microphone or speaker holds it, and the
// last one gives the sound back to the other apps.
static NSInteger holders = 0;
static BOOL recording = NO;
static atomic_bool interrupted = false;

bool codenomad_voice_session_begin(bool record);
void codenomad_voice_session_end(void);
bool codenomad_voice_session_interrupted(void);

static void watchInterruptions(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        [[NSNotificationCenter defaultCenter]
            addObserverForName:AVAudioSessionInterruptionNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *note) {
                        NSNumber *type = note.userInfo[AVAudioSessionInterruptionTypeKey];
                        if (type.unsignedIntegerValue == AVAudioSessionInterruptionTypeBegan) {
                            atomic_store(&interrupted, true);
                        }
                    }];
    });
}

bool codenomad_voice_session_begin(bool record) {
    @synchronized([AVAudioSession class]) {
        watchInterruptions();
        AVAudioSession *session = [AVAudioSession sharedInstance];
        if (holders == 0) {
            recording = NO;
            atomic_store(&interrupted, false);
        }
        if (holders == 0 || (record && !recording)) {
            BOOL set = record
                ? [session setCategory:AVAudioSessionCategoryPlayAndRecord
                                  mode:AVAudioSessionModeDefault
                               options:AVAudioSessionCategoryOptionDefaultToSpeaker |
                                       AVAudioSessionCategoryOptionAllowBluetooth
                                 error:nil]
                : [session setCategory:AVAudioSessionCategoryPlayback
                                  mode:AVAudioSessionModeSpokenAudio
                               options:0
                                 error:nil];
            if (!set || ![session setActive:YES error:nil]) {
                return false;
            }
            recording = record;
        }
        holders += 1;
        return true;
    }
}

void codenomad_voice_session_end(void) {
    @synchronized([AVAudioSession class]) {
        holders -= 1;
        if (holders == 0) {
            [[AVAudioSession sharedInstance]
                  setActive:NO
                withOptions:AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
                      error:nil];
        }
    }
}

/// Whether a phone call or another app took the audio over since the session began.
bool codenomad_voice_session_interrupted(void) {
    return atomic_load(&interrupted);
}
