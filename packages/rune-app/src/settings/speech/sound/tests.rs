use super::{super::Speech, Field, Form};
use crate::settings::preferences::Preferences;
use codenomad_client::settings::speech::{SoundKey, SoundProvider};
use rune::TextEdit;
use serde_json::json;

fn local() -> SoundProvider {
    SoundProvider {
        id: "local".into(),
        name: "Local".into(),
        key: SoundKey::Saved,
        stored: true,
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
fn signing_out_drops_the_typed_key_and_keeps_the_rest() {
    let mut speech = Speech {
        owner: Some("signed-in".into()),
        ..Default::default()
    };
    let mut form = Form::edit(&local());
    typed(&mut form, Field::Key, "sk-secret");
    typed(&mut form, Field::Name, "Renamed");
    speech.sound.form = Some(form);
    speech.sound.shown = true;
    speech.sound.open = true;
    let wake: rune::Waker = std::sync::Arc::new(|| {});
    speech.poll(&mut Preferences::default(), &wake, false);
    let form = speech
        .sound
        .form
        .expect("the form stays for the next sign-in");
    assert_eq!(form.value(Field::Key), "");
    assert_eq!(form.value(Field::Name), "Renamed");
}

#[test]
fn a_blanked_model_is_sent_blank() {
    let mut form = Form::edit(&local());
    typed(&mut form, Field::TtsModel, "");
    assert_eq!(
        form.patch(),
        Some(json!({"soundProviders": {"local": {"ttsModel": ""}}}))
    );
}
