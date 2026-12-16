//! Overlap Git startup with diff, but request objects only from the validated raw record.
use super::super::{
    GitPhaseTimer, SLOTS, TWO_MIB, bad, command, current_git_timing, log_git_debug, path_text,
    preview::{RawChange, Side},
    run_on_slot, sha,
};
use crate::{Error, shared::read_capped};
use std::{io, path::Path, process::Stdio, sync::atomic::Ordering, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Child,
    sync::SemaphorePermit,
};

const ARGS: &[&str] = &["cat-file", "--batch"];

pub(super) struct Batch {
    child: Child,
    _slot: SemaphorePermit<'static>,
    timer: GitPhaseTimer,
}

pub(super) fn regular(raw: &RawChange<'_>) -> bool {
    [raw.old_mode, raw.new_mode].iter().all(|&mode| matches!(mode, "000000" | "100644" | "100755"))
}

pub(super) async fn metadata(dir: &Path, args: &[&str], prestart: bool) -> Result<(String, Option<Batch>), Error> {
    let mut batch = None;
    // Reserve diff's slot first. A busy server can always use individual reads after diff releases it.
    let output = run_on_slot(&SLOTS, "run", dir, args, TWO_MIB, || {
        if prestart {
            batch = Batch::try_start(dir);
        }
    })
    .await?;
    Ok((path_text(output.ok()?.bytes)?, batch))
}

impl Batch {
    fn try_start(dir: &Path) -> Option<Self> {
        let slot = SLOTS.try_acquire().ok()?;
        let timing = current_git_timing();
        if let Some(t) = &timing {
            t.calls.fetch_add(1, Ordering::Relaxed);
        }
        let timer = GitPhaseTimer::new(timing.as_ref(), false);
        let child = crate::bench::spawn(command(dir, ARGS).stdin(Stdio::piped())).ok()?;
        Some(Self { child, _slot: slot, timer })
    }

    pub(super) async fn read(
        mut self,
        raw: &RawChange<'_>,
        staged: bool,
        max: usize,
    ) -> Result<(Option<Side>, Option<Side>), Error> {
        let old = (raw.old_mode != "000000").then_some(raw.old_oid);
        let new = (staged && raw.new_mode != "000000").then_some(raw.new_oid);
        let mut request = String::new();
        for oid in [old, new.filter(|_| old != new)].into_iter().flatten() {
            if !sha(oid) || oid.bytes().all(|b| b == b'0') {
                return Err(bad("Commit file is unavailable"));
            }
            request.push_str(oid);
            request.push('\n');
        }
        let mut input = self.child.stdin.take().unwrap();
        let mut out = BufReader::new(self.child.stdout.take().unwrap());
        let err = self.child.stderr.take().unwrap();
        let exchange = async {
            input.write_all(request.as_bytes()).await?;
            drop(input);
            let before = blob(&mut out, old, max).await?;
            let after = if old == new { before.clone() } else { blob(&mut out, new, max).await? };
            if !out.fill_buf().await?.is_empty() {
                return Err(io::Error::other("Unexpected Git output"));
            }
            Ok((before, after))
        };
        let deadline = self.timer.started + Duration::from_secs(15);
        let (sides, _, status) = tokio::time::timeout_at(deadline.into(), async {
            tokio::try_join!(exchange, read_capped(err, 32 * 1024), self.child.wait())
        })
        .await
        .map_err(|_| bad("Git operation timed out"))?
        .map_err(|_| bad("Git output unavailable or too large"))?;
        let code = status.code().unwrap_or(-1);
        log_git_debug("batch", ARGS, Duration::ZERO, self.timer.finish(), &format!("exit_{code}"));
        if !status.success() {
            return Err(bad("Git read failed"));
        }
        Ok(sides)
    }
}

async fn blob(out: &mut (impl AsyncBufRead + Unpin), oid: Option<&str>, max: usize) -> io::Result<Option<Side>> {
    let Some(oid) = oid else { return Ok(None) };
    // Bound the header independently and reject an oversized side before allocating its payload.
    let mut line = String::new();
    (&mut *out).take(96).read_line(&mut line).await?;
    let size = line
        .strip_prefix(oid)
        .and_then(|s| s.strip_prefix(" blob "))
        .and_then(|s| s.strip_suffix('\n'))
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n <= max)
        .ok_or_else(|| io::Error::other("Invalid Git blob header"))?;
    let mut bytes = vec![0; size];
    out.read_exact(&mut bytes).await?;
    if out.read_u8().await? != b'\n' {
        return Err(io::Error::other("Invalid Git blob terminator"));
    }
    Ok(Some(Side { bytes, special: false }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn batch_frames_pin_identity_and_limit_each_side_before_reading_it() {
        let oid = "a".repeat(64);
        let data = format!("{oid} blob 3\nx\0\n\n{oid} blob 4\n");
        let mut out = data.as_bytes();
        let side = blob(&mut out, Some(&oid), 3).await.unwrap().unwrap();
        assert_eq!(side.bytes, b"x\0\n");
        let err = blob(&mut out, Some(&oid), 3).await.err().unwrap();
        assert_ne!(err.kind(), io::ErrorKind::UnexpectedEof);
        for frame in [
            format!("{} blob 0\n\n", "b".repeat(64)),
            format!("{oid} tree 0\n\n"),
            format!("{oid} missing\n"),
            format!("{oid} blob 1\nx!"),
        ] {
            assert!(blob(&mut frame.as_bytes(), Some(&oid), 3).await.is_err());
        }
    }
}
