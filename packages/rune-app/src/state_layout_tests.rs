use super::State;

#[test]
fn state_stays_compact_for_windows_debug_stack() {
    let size = std::mem::size_of::<State>();
    assert!(
        size <= 5 * 1024,
        "State grew to {size} bytes (agent={}, files={}, workspace={}, reader={}, draft={}, rejected_edit={}, screen={}, documents={}, reads={}); keep large sub-states boxed to stay within Windows's 2 MiB debug stack",
        std::mem::size_of::<Option<crate::agent::Ui>>(),
        std::mem::size_of::<Option<crate::files::Ui>>(),
        std::mem::size_of::<Option<crate::workspace::Ui>>(),
        std::mem::size_of::<Option<crate::chat::reader::Reader>>(),
        std::mem::size_of::<rune::edit::TextEdit>(),
        std::mem::size_of::<rune::edit::TextEdit>(),
        std::mem::size_of::<crate::Screen>(),
        std::mem::size_of::<crate::files::document::store::Store>(),
        std::mem::size_of::<crate::platform::reads::Reads>(),
    );
}
