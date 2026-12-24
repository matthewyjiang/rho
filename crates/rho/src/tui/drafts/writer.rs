//! The thread that owns the drafts file, so no key waits for the disk.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
};

use super::stacked;
use crate::drafts::{Draft, DraftAttachment, DraftError, DraftOwner, DraftStore};

enum Op {
    /// An empty draft drops the owner's.
    Save(DraftOwner, Draft),
    Leave(DraftOwner, Draft),
    Add(DraftOwner, Draft),
    Take(DraftOwner, Sender<Option<Draft>>),
    /// Tries once more to save those the file could not take, and answers
    /// whether it has every draft now.
    Flush(Sender<bool>),
}

/// Saves and reads drafts, in the order asked.
pub(super) struct DraftWriter {
    ops: Sender<Op>,
}

impl DraftWriter {
    /// Also returns where the first failure to save or read is said.
    pub(super) fn spawn(path: Option<PathBuf>) -> (Self, Receiver<String>) {
        let (ops, requests) = mpsc::channel();
        let (failed, errors) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("rho-drafts".into())
            .spawn(move || DraftFile::new(path, failed).run(&requests));
        (Self { ops }, errors)
    }

    pub(super) fn save(&self, owner: DraftOwner, draft: Draft) {
        let _ = self.ops.send(Op::Save(owner, draft));
    }

    /// Saves `draft` as one `owner` was left with, which waits for the next
    /// [`Self::take`], whatever another rho saves there meanwhile.
    pub(super) fn leave(&self, owner: DraftOwner, draft: Draft) {
        let _ = self.ops.send(Op::Leave(owner, draft));
    }

    /// Adds `draft` to what waits for the next [`Self::take`] of `owner`.
    pub(super) fn add(&self, owner: DraftOwner, draft: Draft) {
        let _ = self.ops.send(Op::Add(owner, draft));
    }

    /// `owner`'s draft for a message box that opens it, once every save asked
    /// for before is done.
    pub(super) fn take(&self, owner: &DraftOwner) -> Option<Draft> {
        let (reply, answer) = mpsc::channel();
        self.ops.send(Op::Take(owner.clone(), reply)).ok()?;
        answer.recv().ok()?
    }

    /// Waits until every save asked for is done. Returns whether the file has
    /// them all.
    pub(super) fn flush(&self) -> bool {
        let (reply, done) = mpsc::channel();
        self.ops.send(Op::Flush(reply)).is_ok() && done.recv().unwrap_or(false)
    }
}

struct DraftFile {
    path: Option<PathBuf>,
    store: Option<DraftStore>,
    /// The drafts the file does not have: all of them without a path, else
    /// those it could not take.
    unsaved: HashMap<DraftOwner, Draft>,
    /// The attachments last written for each owner, and the revision that
    /// names them in the file.
    attachments: HashMap<DraftOwner, (String, Arc<Vec<DraftAttachment>>)>,
    /// Dropped once it carried the first failure.
    failed: Option<Sender<String>>,
}

impl DraftFile {
    fn new(path: Option<PathBuf>, failed: Sender<String>) -> Self {
        Self {
            path,
            store: None,
            unsaved: HashMap::new(),
            attachments: HashMap::new(),
            failed: Some(failed),
        }
    }

    fn run(mut self, ops: &Receiver<Op>) {
        let mut next = ops.recv().ok();
        while let Some(op) = next {
            next = None;
            match op {
                Op::Save(owner, mut draft) => {
                    // Keys that came while the disk was busy are one write.
                    while let Ok(op) = ops.try_recv() {
                        match op {
                            Op::Save(same, newer) if same == owner => draft = newer,
                            op => {
                                next = Some(op);
                                break;
                            }
                        }
                    }
                    self.save(owner, draft);
                }
                Op::Leave(owner, draft) => self.leave(owner, draft),
                Op::Add(owner, draft) => self.add(owner, draft),
                Op::Take(owner, reply) => {
                    let _ = reply.send(self.take(&owner));
                }
                Op::Flush(reply) => {
                    for (owner, draft) in std::mem::take(&mut self.unsaved) {
                        self.save(owner, draft);
                    }
                    let _ = reply.send(self.unsaved.is_empty());
                }
            }
            if next.is_none() {
                next = ops.recv().ok();
            }
        }
    }

    fn save(&mut self, owner: DraftOwner, draft: Draft) {
        match self.write(&owner, &draft) {
            Ok(true) => {
                self.unsaved.remove(&owner);
            }
            Ok(false) => {
                self.unsaved.insert(owner, draft);
            }
            Err(error) => {
                self.report("save drafts; they last until you quit", &error);
                self.unsaved.insert(owner, draft);
            }
        }
    }

    /// Whether the file has `draft` now: not without a path.
    fn write(&mut self, owner: &DraftOwner, draft: &Draft) -> Result<bool, DraftError> {
        if draft.is_empty() {
            self.attachments.remove(owner);
            // No file is made to say there is nothing.
            if let Some(store) = self.existing()? {
                store.clear(owner)?;
            }
            return Ok(true);
        }
        let Some(path) = &self.path else {
            return Ok(false);
        };
        let store = open(&mut self.store, path)?;
        let written = self.attachments.get(owner);
        let revision = match written {
            Some((revision, same)) if Arc::ptr_eq(same, &draft.attachments) => revision.clone(),
            _ => uuid::Uuid::new_v4().to_string(),
        };
        store.save(owner, &draft.message, &revision, &draft.attachments)?;
        self.attachments
            .insert(owner.clone(), (revision, Arc::clone(&draft.attachments)));
        Ok(true)
    }

    fn leave(&mut self, owner: DraftOwner, draft: Draft) {
        if self.unsaved.contains_key(&owner) {
            // The file may still have an older one on screen.
            self.save(owner.clone(), draft.clone());
        }
        let (false, Some(store)) = (self.unsaved.contains_key(&owner), &self.store) else {
            // In memory alone, where no other rho writes.
            return;
        };
        match store.leave(&owner, &draft) {
            Ok(()) => {
                self.attachments.remove(&owner);
            }
            Err(error) => {
                self.report("save drafts; they last until you quit", &error);
                self.unsaved.insert(owner, draft);
            }
        }
    }

    /// Unlike [`Self::leave`], of a draft that was never on screen, so
    /// nothing saved it before.
    fn add(&mut self, owner: DraftOwner, draft: Draft) {
        if let Some(waiting) = self.unsaved.get(&owner) {
            // The whole draft is here, not in the file.
            let whole = stacked(waiting.clone(), draft);
            return self.save(owner, whole);
        }
        let Some(path) = &self.path else {
            self.unsaved.insert(owner, draft);
            return;
        };
        let added = open(&mut self.store, path).and_then(|store| store.leave(&owner, &draft));
        if let Err(error) = added {
            self.report("save drafts; they last until you quit", &error);
            self.unsaved.insert(owner, draft);
        }
    }

    fn take(&mut self, owner: &DraftOwner) -> Option<Draft> {
        if let Some(draft) = self.unsaved.get(owner) {
            return Some(draft.clone());
        }
        let taken = self
            .existing()
            .and_then(|store| store.map_or(Ok(None), |store| store.take(owner, stacked)));
        taken.unwrap_or_else(|error| {
            self.report("read the draft", &error);
            let store = self.store.as_ref()?;
            store.shown(owner).ok().flatten()
        })
    }

    fn existing(&mut self) -> Result<Option<&DraftStore>, DraftError> {
        if let (None, Some(path)) = (&self.store, &self.path) {
            self.store = DraftStore::open_existing(path)?;
        }
        Ok(self.store.as_ref())
    }

    fn report(&mut self, what: &str, error: &DraftError) {
        tracing::warn!(%error, "could not {what}");
        if let Some(failed) = self.failed.take() {
            let _ = failed.send(format!("could not {what}: {error}"));
        }
    }
}

/// The store at `path`, made if there is none yet.
fn open<'a>(
    store: &'a mut Option<DraftStore>,
    path: &Path,
) -> Result<&'a mut DraftStore, DraftError> {
    Ok(match store {
        Some(store) => store,
        empty @ None => empty.insert(DraftStore::open(path)?),
    })
}
