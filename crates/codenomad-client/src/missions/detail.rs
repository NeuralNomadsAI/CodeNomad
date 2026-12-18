mod header;
mod queries;
mod tasks;
#[cfg(test)]
mod tests;

pub use header::{EditConfiguration, Header, MapHeader};
pub use tasks::{Report, ReportOutcome, Task, TaskPage, TaskStatus, TaskWindow};

use super::{
    BodyDescriptor,
    directory::{PageRead, Verified, digest_id},
};
use crate::history::Result;
use std::collections::HashMap;

const SAFE: u64 = (1 << 53) - 1;

pub struct DetailRead<T> {
    pub(super) read: PageRead,
    pub(super) decode: Box<dyn Fn(Verified) -> Result<T> + Send>,
}

impl<T> DetailRead<T> {
    pub async fn read_next(&mut self) -> Result<Option<T>> {
        let page = self.read.read_next().await?.map(&self.decode).transpose()?;
        self.read.live(page)
    }

    #[cfg(test)]
    pub(super) fn accept(&mut self, value: serde_json::Value) -> Result<Option<T>> {
        self.read.accept(value)?.map(&self.decode).transpose()
    }
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn valid_bodies(bodies: &HashMap<String, BodyDescriptor>) -> bool {
    bodies.len() <= 64
        && bodies.iter().all(|(key, body)| {
            (1..=64).contains(&units(key)) && body.characters <= SAFE && digest_id(&body.digest)
        })
}

fn invalid<T>() -> Result<T> {
    Err("invalid Mission detail".into())
}
