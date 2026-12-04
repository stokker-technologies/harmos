/* ***
 *
 * Harmos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Follow Immutable Storage Or A Local Path With Explicit Identity Changes.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io;

// Third Party Imports

// Local Imports
use crate::sources::{Change, Cursor, follow_local};
use crate::{ByteRange, Error, FileBatch, FileCompletion, FileRead, FileReadEvent, FileReader, Result, StorageManager};
use harmos_domain::model::storage::files::{FileEvent, FileSource, FollowStart};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Clone, Debug)]
pub struct FileFollow {
    pub source: FileSource,
    pub start: crate::FollowStart,
}

pub struct FileFollower {
    context: crate::execution::Context,
    storage: StorageManager,
    source: Source,

    delivered: u64,
    finished: bool,
}

/// A Local Path Followed by the Host Transport's Change Detector.
struct Local {
    path: String,
    cursor: Cursor,
    missing: bool,
    pending: Option<FileBatch>,
}

/* === Enums === */

enum Source {
    Stored(FileReader),
    Local(Local),
}

enum Step {
    Data(FileBatch),
    Signal(FileEvent),
    Wait,
    Done,
}

/* === Traits === */

/* === Implementations === */

impl StorageManager {
    #[tracing::instrument(name = "storage.file_follow.follow_file", level = "debug", skip_all)]
    pub async fn follow_file(&self, request: FileFollow) -> Result<FileFollower> {
        self.open_follower(request).await
    }

    pub(crate) async fn open_follower(&self, request: FileFollow) -> Result<FileFollower> {
        let context = crate::execution::Context::current();
        let span = context.sync(|| tracing::debug_span!("storage.file.follow_file", outcome = "cancelled"));
        context
            .result(span, async {
                let source = match request.source {
                    FileSource::Stored(file) => {
                        let offset = start(request.start, file.length);
                        let reader = self
                            .open_file(FileRead {
                                source: FileSource::Stored(file),
                                range: ByteRange { offset, limit: None },
                            })
                            .await?;
                        Source::Stored(reader)
                    }
                    FileSource::Local(path) => {
                        let absolute =
                            std::path::absolute(&path).map_err(|error| crate::local::io_error("resolve followed path", &path, error))?;
                        let path = absolute.to_str().map(str::to_owned).ok_or(Error::InvalidInput {
                            field: "local file",
                            reason: "path cannot be represented as UTF-8",
                        })?;
                        let missing = || crate::local::io_error("open source", &absolute, io::ErrorKind::NotFound.into());
                        let (chunk, length) = follow_local(self, &path, None, 0).await?.ok_or_else(missing)?;
                        let offset = start(request.start, length);
                        if offset > length {
                            return Err(Error::InvalidInput {
                                field: "file offset",
                                reason: "offset exceeds file length",
                            });
                        }
                        Source::Local(Local {
                            path,
                            cursor: Cursor { offset, ..chunk.cursor },
                            missing: false,
                            pending: None,
                        })
                    }
                };
                Ok(FileFollower {
                    context: crate::execution::Context::current(),
                    storage: self.clone(),
                    source,

                    delivered: 0,
                    finished: false,
                })
            })
            .await
    }
}

impl FileFollower {
    pub async fn next(&mut self) -> Result<Option<FileReadEvent>> {
        let context = self.context.clone();
        let span = context.sync(|| tracing::trace_span!("storage.reader.page", outcome = "cancelled"));
        let future = async {
            loop {
                if self.finished {
                    return Ok(None);
                }
                let inner = &self.storage.inner;
                if inner.state.lock().unwrap().status.closing {
                    return Err(Error::Closing { domain: "file follower" });
                }
                let step = match &mut self.source {
                    Source::Stored(reader) => match reader.next_raw(true).await? {
                        Some(batch) => Step::Data(batch),
                        None => Step::Done,
                    },
                    Source::Local(local) => local.next(&self.storage).await?,
                };
                match step {
                    Step::Data(batch) => {
                        self.delivered += batch.bytes.len() as u64;
                        return Ok(Some(FileReadEvent::new(FileEvent::Data(batch))));
                    }
                    Step::Signal(event) => {
                        return Ok(Some(FileReadEvent::new(event)));
                    }
                    Step::Done => {
                        self.finished = true;
                        return Ok(None);
                    }
                    Step::Wait => {
                        let mut changed = inner.changed.subscribe();
                        tokio::select! {
                            _ = inner.execution.sleep(inner.settings.filesystem.poll_interval) => {},
                            _ = changed.changed() => {},
                        }
                    }
                }
            }
        };
        context.result(span, future).await
    }

    pub fn completion(&self) -> Result<FileCompletion> {
        if !self.finished {
            return Err(Error::NotReady { domain: "file follow completion" });
        }
        Ok(FileCompletion { bytes: self.delivered })
    }
}

impl Local {
    /// A Vanished Path Signals One Replacement; Its Return Reads From Offset 0 Without Another.
    async fn next(&mut self, storage: &StorageManager) -> Result<Step> {
        if let Some(batch) = self.pending.take() {
            return Ok(Step::Data(batch));
        }
        let limit = crate::file_batch::batch_limit(storage.inner.settings.response.batch_bytes.get(), self.cursor.offset, u64::MAX, true)?;
        let Some((chunk, length)) = follow_local(storage, &self.path, Some(&self.cursor), limit.get() as u64).await? else {
            return Ok(if std::mem::replace(&mut self.missing, true) { Step::Wait } else { Step::Signal(FileEvent::Replaced) });
        };
        let offset = chunk.cursor.offset - chunk.data.len() as u64;
        self.cursor = chunk.cursor;
        let batch = (!chunk.data.is_empty()).then(|| FileBatch { offset, bytes: chunk.data.into() });
        let returned = std::mem::replace(&mut self.missing, false);
        let signal = match chunk.change {
            Some(Change::Replaced) if !returned => FileEvent::Replaced,
            Some(Change::Truncated) => FileEvent::Truncated { length },
            _ => return Ok(batch.map_or(Step::Wait, Step::Data)),
        };
        self.pending = batch;
        Ok(Step::Signal(signal))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn start(start: FollowStart, length: u64) -> u64 {
    match start {
        FollowStart::Beginning => 0,
        FollowStart::End => length,
        FollowStart::At(offset) => offset,
    }
}

/* === Tests === */
