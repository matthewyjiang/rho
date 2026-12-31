//! The thread that owns the drafts file, so no key waits for the disk.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
};

use super::stacked;
use rho_sessions::drafts::{
    Draft, DraftAttachment, DraftError, DraftOwner, DraftStore, InputChanges, InputPlace,
    SurfaceInput,
};

enum Op {
    /// An empty draft drops the owner's.
    Save(DraftOwner, Draft),
    Leave(DraftOwner, Draft),
    Add(DraftOwner, Draft),
    Take(DraftOwner, Sender<Option<Draft>>),
    Enter(DraftOwner, InputChanges),
    Entered(DraftOwner, Sender<BTreeMap<InputPlace, SurfaceInput>>),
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

    /// Saves what changed of what is entered on `owner`'s surfaces.
    pub(super) fn enter(&self, owner: DraftOwner, changes: InputChanges) {
        let _ = self.ops.send(Op::Enter(owner, changes));
    }

    /// What was entered on `owner`'s surfaces and not sent, once every change
    /// asked for before is saved.
    pub(super) fn entered(&self, owner: DraftOwner) -> BTreeMap<InputPlace, SurfaceInput> {
        let (reply, answer) = mpsc::channel();
        let _ = self.ops.send(Op::Entered(owner, reply));
        answer.recv().unwrap_or_default()
    }

    /// Waits until every save asked for is done. Returns whether the file has
    /// every draft.
    pub(super) fn flush(&self) -> bool {
        let (reply, done) = mpsc::channel();
        self.ops.send(Op::Flush(reply)).is_ok() && done.recv().unwrap_or(false)
    }
}

struct DraftFile {
    path: Option<PathBuf>,
    store: Option<DraftStore>,
    /// The drafts on screen that the file does not have: all of them without
    /// a path, else those it could not take.
    unsaved: HashMap<DraftOwner, Draft>,
    /// Drafts to leave beside the one on screen that the file could not take,
    /// oldest first. Not in `unsaved`, whose retry writes over that one.
    unleft: HashMap<DraftOwner, Vec<Draft>>,
    /// Whose draft on screen the file may have, though it could not be read:
    /// it is set aside before another is written there, unless it is one of
    /// these, which memory had.
    unread: HashMap<DraftOwner, Vec<Draft>>,
    /// What changed on surfaces that the file does not have: all of it
    /// without a path, else what it could not take.
    unentered: HashMap<DraftOwner, InputChanges>,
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
            unleft: HashMap::new(),
            unread: HashMap::new(),
            unentered: HashMap::new(),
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
                Op::Enter(owner, changes) => self.enter(owner, changes),
                Op::Entered(owner, reply) => {
                    let _ = reply.send(self.entered(&owner));
                }
                Op::Flush(reply) => {
                    for owner in self.unentered.keys().cloned().collect::<Vec<_>>() {
                        self.enter(owner, InputChanges::new());
                    }
                    let waiting = self.unsaved.keys().chain(self.unleft.keys());
                    for owner in waiting.cloned().collect::<HashSet<_>>() {
                        self.retry(&owner);
                    }
                    let _ = reply.send(self.unsaved.is_empty() && self.unleft.is_empty());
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
        let Some(path) = &self.path else {
            return Ok(draft.is_empty());
        };
        if draft.is_empty() {
            // No file is made to say there is nothing.
            self.existing()?;
        } else {
            open(&mut self.store, path)?;
        }
        let Some(store) = &self.store else {
            return Ok(true);
        };
        if let Some(known) = self.unread.get(owner) {
            store.set_aside(owner, known)?;
            self.unread.remove(owner);
        }
        if draft.is_empty() {
            self.attachments.remove(owner);
            store.clear(owner)?;
            return Ok(true);
        }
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
        // The file may still have an older one on screen: that goes first.
        if let Some(unsaved) = self.unsaved.get_mut(&owner) {
            *unsaved = draft.clone();
        }
        self.add(owner, draft);
    }

    fn add(&mut self, owner: DraftOwner, draft: Draft) {
        self.unleft.entry(owner.clone()).or_default().push(draft);
        self.retry(&owner);
    }

    /// Saves what waits of `owner`'s, up to the first the file cannot take:
    /// each try may wait for a lock. Returns whether the file has it all.
    fn retry(&mut self, owner: &DraftOwner) -> bool {
        if let Some(draft) = self.unsaved.remove(owner) {
            self.save(owner.clone(), draft);
        }
        let mut unleft = self.unleft.remove(owner).unwrap_or_default();
        if !self.unsaved.contains_key(owner) {
            let left = unleft
                .iter()
                .take_while(|draft| self.write_left(owner, draft))
                .count();
            unleft.drain(..left);
        }
        if !unleft.is_empty() {
            self.unleft.insert(owner.clone(), unleft);
        }
        !self.unsaved.contains_key(owner) && !self.unleft.contains_key(owner)
    }

    /// Whether the file has `draft` now as one `owner` was left with.
    fn write_left(&mut self, owner: &DraftOwner, draft: &Draft) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        match open(&mut self.store, path).and_then(|store| store.leave(owner, draft)) {
            Ok(()) => {
                self.attachments.remove(owner);
                true
            }
            Err(error) => {
                self.report("save drafts; they last until you quit", &error);
                false
            }
        }
    }

    fn take(&mut self, owner: &DraftOwner) -> Option<Draft> {
        let in_file = self.retry(owner);
        if in_file {
            let taken = self
                .existing()
                .and_then(|store| store.map_or(Ok(None), |store| store.take(owner, stacked)));
            match taken {
                Ok(draft) => {
                    self.unread.remove(owner);
                    return draft;
                }
                Err(error) => self.report("read the draft", &error),
            }
        }
        let mut left = self.unleft.remove(owner).unwrap_or_default();
        let unsaved = self.unsaved.remove(owner);
        let shown = unsaved.or_else(|| self.shown(owner, &left));
        // One it was left with may also be there as the one on screen.
        left.retain(|left| shown.as_ref() != Some(left));
        let whole = left.into_iter().chain(shown).reduce(stacked)?;
        if !in_file {
            // On screen from here on, as one.
            self.unsaved.insert(owner.clone(), whole.clone());
        }
        Some(whole)
    }

    /// `owner`'s draft on screen last, as the file has it. `owner` is `unread`
    /// when the file cannot say, though that one may be among those `left`.
    fn shown(&mut self, owner: &DraftOwner, left: &[Draft]) -> Option<Draft> {
        match self.store.as_ref().map(|store| store.shown(owner)) {
            Some(Ok(shown)) => {
                self.unread.remove(owner);
                shown
            }
            Some(Err(_)) | None => {
                let known = self.unread.entry(owner.clone()).or_default();
                known.extend_from_slice(left);
                None
            }
        }
    }

    /// Saves `changes` after those that wait of `owner`'s.
    fn enter(&mut self, owner: DraftOwner, changes: InputChanges) {
        let mut waiting = self.unentered.remove(&owner).unwrap_or_default();
        waiting.extend(changes);
        match self.write_inputs(&owner, &waiting) {
            Ok(true) => {}
            Ok(false) => {
                self.unentered.insert(owner, waiting);
            }
            Err(error) => {
                self.report("save what you entered; it lasts until you quit", &error);
                self.unentered.insert(owner, waiting);
            }
        }
    }

    /// Whether the file has `changes` now: not without a path.
    fn write_inputs(
        &mut self,
        owner: &DraftOwner,
        changes: &InputChanges,
    ) -> Result<bool, DraftError> {
        let Some(path) = &self.path else {
            return Ok(false);
        };
        if changes.values().any(Option::is_some) {
            open(&mut self.store, path)?;
        }
        // No file is made to say there is nothing.
        if let Some(store) = self.existing()? {
            store.save_inputs(owner, changes)?;
        }
        Ok(true)
    }

    fn entered(&mut self, owner: &DraftOwner) -> BTreeMap<InputPlace, SurfaceInput> {
        let saved = self
            .existing()
            .and_then(|store| store.map_or(Ok(BTreeMap::new()), |store| store.inputs(owner)));
        let mut inputs = saved.unwrap_or_else(|error| {
            self.report("read what you entered before", &error);
            BTreeMap::new()
        });
        for (place, input) in self.unentered.get(owner).into_iter().flatten() {
            match input {
                Some(input) => inputs.insert(place.clone(), input.clone()),
                None => inputs.remove(place),
            };
        }
        inputs
    }

    fn existing(&mut self) -> Result<Option<&DraftStore>, DraftError> {
        if let (None, Some(path)) = (&self.store, &self.path) {
            self.store = DraftStore::open_existing(path)?;
        }
        Ok(self.store.as_ref())
    }

    fn report(&mut self, what: &str, error: &DraftError) {
        tracing::warn!(target: "rho_coding_agent::tui::drafts::writer", %error, "could not {what}");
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
