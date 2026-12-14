use super::*;
use crate::layout;

#[test]
fn playbook_button_announces_the_visible_scenario() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                playbook_chip::<()>("Débogage", "Scénario", |_, _| {})
            })
        },
        (320.0, 100.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let button = rt
        .elements()
        .into_iter()
        .find(|e| e.role == "button")
        .unwrap();
    assert_eq!(button.label.as_deref(), Some("Débogage"));
}
