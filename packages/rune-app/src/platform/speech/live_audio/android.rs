/// Stands in for the desktop's canceller: the phone has already removed the echo.
#[derive(Clone)]
pub(super) struct Echo;

impl Echo {
    pub(super) fn new(_: u32, _: u32) -> Self {
        Self
    }

    pub(super) fn play(&self, _: &[u8]) {}

    pub(super) fn flush(&self) {}

    pub(super) fn hear(&self, pcm: &[u8], _: bool) -> Vec<u8> {
        pcm.to_vec()
    }
}
