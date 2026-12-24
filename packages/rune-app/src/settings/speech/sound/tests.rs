use super::{super::Speech, Field, Form, Removal};
use crate::settings::preferences::Preferences;
use codenomad_client::settings::speech::{SUGGESTED_OPENAI_LIVE_MODEL, SoundKey, SoundProvider};
use rune::TextEdit;
use serde_json::json;

fn local() -> SoundProvider {
    SoundProvider {
        id: "local".into(),
        name: "Local".into(),
        key: SoundKey::Saved,
        base_url: Some("https://a.test/v1".into()),
        stt_model: Some("whisper".into()),
        tts_model: Some("kokoro".into()),
        ..Default::default()
    }
}

fn typed(form: &mut Form, field: Field, text: &str) {
    form.fields[field as usize] = TextEdit::new(text);
}

#[test]
fn a_typed_key_names_the_url_shown_beside_it_and_a_new_url_keeps_no_key() {
    let mut form = Form::edit(&local());
    assert_eq!(form.patch(), None);
    typed(&mut form, Field::Key, "sk-for-a");
    assert_eq!(
        form.patch(),
        Some(
            json!({"soundProviders": {"local": {"apiKey": "sk-for-a", "baseUrl": "https://a.test/v1"}}})
        )
    );

    let mut slashed = Form::edit(&local());
    typed(&mut slashed, Field::BaseUrl, "https://a.test/v1/");
    assert!(slashed.keeps_key());

    // Without a key the server drops the stored one, and the form stops saying it is kept.
    let mut moved = Form::edit(&local());
    typed(&mut moved, Field::BaseUrl, "https://b.test/v1");
    assert!(!moved.keeps_key());
    assert_eq!(
        moved.patch(),
        Some(json!({"soundProviders": {"local": {"baseUrl": "https://b.test/v1"}}}))
    );
}

#[test]
fn signing_out_closes_the_dialog_and_disarms_a_removal() {
    let mut speech = Speech {
        owner: Some("signed-in".into()),
        ..Default::default()
    };
    speech.sound.form = Some(Form::edit(&local()));
    speech.sound.confirm = Some(("local".into(), Removal::Provider));
    speech.sound.shown = true;
    speech.sound.open = true;
    let wake: rune::Waker = std::sync::Arc::new(|| {});
    speech.poll(&mut Preferences::default(), &wake, false);
    assert!(speech.sound.form.is_none() && speech.sound.confirm.is_none());
}

#[test]
fn connecting_a_service_saves_nothing_without_a_key_then_the_suggested_model_with_it() {
    let mut form = Form::connect(&SoundProvider {
        id: "gemini".into(),
        name: "Gemini".into(),
        ..Default::default()
    });
    assert_eq!(form.patch(), None);
    typed(&mut form, Field::Key, "key");
    assert_eq!(
        form.patch(),
        Some(
            json!({"soundProviders": {"gemini": {"apiKey": "key", "liveModel": "gemini-live-1"}}})
        )
    );
}

#[test]
fn a_key_without_a_conversation_model_is_offered_the_suggested_one() {
    for key in [SoundKey::Saved, SoundKey::Environment] {
        let form = Form::edit(&SoundProvider {
            id: "openai".into(),
            name: "OpenAI".into(),
            key,
            ..Default::default()
        });
        let entry = json!({"openai": {"liveModel": SUGGESTED_OPENAI_LIVE_MODEL}});
        assert_eq!(form.patch(), Some(json!({"soundProviders": entry})));
    }
}

#[test]
fn a_blanked_model_is_removed() {
    let mut form = Form::edit(&local());
    typed(&mut form, Field::TtsModel, "");
    assert_eq!(
        form.patch(),
        Some(json!({"soundProviders": {"local": {"ttsModel": null}}}))
    );
}
