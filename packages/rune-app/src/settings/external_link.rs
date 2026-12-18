#[derive(Default)]
pub(crate) struct ExternalLink {
    pub(super) failed: bool,
    seq: u64,
}

impl ExternalLink {
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn clear(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.failed = false;
    }

    pub(crate) fn open<S: 'static>(
        &mut self,
        url: &str,
        tx: &mut rune::Tx,
        access: impl Fn(&mut S) -> Option<&mut Self> + 'static,
    ) {
        self.clear();
        let seq = self.seq;
        let launch = tx.open_url_then(url, move |s: &mut S, result, _| {
            if let Some(link) = access(s)
                && link.seq == seq
            {
                link.failed = result.is_err();
            }
        });
        if launch.is_err() {
            self.failed = true;
        }
    }
}

#[cfg(test)]
#[test]
fn external_link_reports_sync_validation_and_fences_stale_launches() {
    use rune::{Env, Runtime};
    let mut rt = Runtime::new(
        ExternalLink::default(),
        |_, _| rune::el(),
        (100.0, 100.0),
        Env::default(),
    );
    rt.frame(0.0);
    rt.update(|link, tx| link.open("javascript:alert(1)", tx, |l| Some(l)));
    assert!(rt.state.failed());
    assert!(rt.take_url_requests().is_empty());

    rt.update(|link, tx| {
        link.open(
            "https://codenomad.neuralnomadsai.org/en/settings.html",
            tx,
            |l| Some(l),
        )
    });
    assert!(!rt.state.failed());
    assert_eq!(
        rt.take_url_requests(),
        ["https://codenomad.neuralnomadsai.org/en/settings.html"]
    );
    rt.frame(0.02);
    assert!(!rt.state.failed());

    rt.update(|link, tx| {
        link.open(
            "https://codenomad.neuralnomadsai.org/en/sponsor.html",
            tx,
            |l| Some(l),
        );
        link.clear();
        link.failed = true;
    });
    rt.frame(0.02);
    assert!(
        rt.state.failed(),
        "stale launch completion after clear must not overwrite newer state"
    );
}
