//! Sections to the job pool, meshes back.

use std::cell::RefCell;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, bounded};
use outcrop_content::Content;
use outcrop_jobs::{JobId, JobKind, JobPool};
use outcrop_mesh::{FaceLinks, Neighbourhood, Scratch, SectionMesh, mesh_section};
use outcrop_render::Terrain;
use outcrop_types::SectionPos;

/// Takes finished meshes: the terrain renderer, or a stand-in in tests.
pub trait MeshSink {
    /// Shows a section with these quads, instead of those it had. May be called with none.
    fn upload(&mut self, pos: SectionPos, mesh: &SectionMesh);
    /// What was just uploaded for this section goes before everything else that waits.
    fn hurry(&mut self, _pos: SectionPos) {}
    /// Which faces see each other through a section that has nothing to show. One that nothing
    /// was said of is open.
    fn set_links(&mut self, pos: SectionPos, links: FaceLinks);
    /// Forgets the section.
    fn remove(&mut self, pos: SectionPos);
}

impl MeshSink for Terrain {
    fn upload(&mut self, pos: SectionPos, mesh: &SectionMesh) {
        self.upload(pos, mesh);
    }

    fn hurry(&mut self, pos: SectionPos) {
        self.hurry(pos);
    }

    fn set_links(&mut self, pos: SectionPos, links: FaceLinks) {
        self.set_links(pos, links);
    }

    fn remove(&mut self, pos: SectionPos) {
        self.remove(pos);
    }
}

/// Jobs handed out at once, per worker. Enough to keep them busy for a frame of 8 ms, and few
/// enough that the order can still follow the player.
const JOBS_PER_WORKER: usize = 16;

/// Jobs on top of that for sections that the player has edited. As many as one block touches.
const EDIT_JOBS: usize = 8;

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::default();
}

/// Has sections meshed by the job pool. Knows nothing about which ones, or whether the answers
/// are still wanted.
pub(crate) struct Mesher {
    jobs: Arc<JobPool>,
    kind: JobKind,
    content: Arc<Content>,
    limit: usize,
    /// Jobs whose answer has not been taken.
    out: usize,
    /// Counts requests, so that old answers can be told from new ones.
    requests: u64,
    /// Has room for `limit` answers, so no worker ever waits.
    answers: (Sender<Answer>, Receiver<Answer>),
    /// For the next jobs, so that their memory is used again.
    spare: Vec<SectionMesh>,
}

/// Comes exactly once per request, whatever happens to the job.
pub(crate) struct Answer {
    pub pos: SectionPos,
    pub request: u64,
    /// False if the job was cancelled or panicked. Then the mesh means nothing.
    pub done: bool,
    pub mesh: SectionMesh,
}

/// Owned by a job. Answers when dropped.
struct Reply {
    answer: Option<Answer>,
    sender: Sender<Answer>,
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(answer) = self.answer.take() {
            // Fails when the client is gone. Then nobody waits for it.
            let _ = self.sender.try_send(answer);
        }
    }
}

impl Mesher {
    pub fn new(content: Arc<Content>, jobs: Arc<JobPool>) -> Self {
        // One worker stays free for other kinds of job.
        let workers = jobs.threads().saturating_sub(1).max(1);
        let limit = workers * JOBS_PER_WORKER + EDIT_JOBS;
        Self {
            kind: jobs.kind("mesh", workers),
            jobs,
            content,
            limit,
            out: 0,
            requests: 0,
            answers: bounded(limit),
            spare: Vec::with_capacity(limit),
        }
    }

    /// How many more jobs may be handed out now, if the first `edited` of them are for what the
    /// player has edited.
    pub fn room(&self, edited: usize) -> usize {
        let left = self.limit - self.out;
        left.saturating_sub(EDIT_JOBS).max(left.min(edited))
    }

    /// Jobs whose answer has not been taken.
    pub fn out(&self) -> usize {
        self.out
    }

    /// Starts a job. Only while there is [`Self::room`].
    pub fn request(&mut self, around: Neighbourhood, rank: i64) -> (u64, JobId) {
        debug_assert!(self.out < self.limit);
        self.requests += 1;
        self.out += 1;
        let request = self.requests;
        let mut reply = Reply {
            answer: Some(Answer {
                pos: around.pos(),
                request,
                done: false,
                mesh: self.spare.pop().unwrap_or_default(),
            }),
            sender: self.answers.0.clone(),
        };
        let content = Arc::clone(&self.content);
        let job = self.jobs.spawn(self.kind, rank, move |token| {
            if token.is_cancelled() {
                return;
            }
            if let Some(answer) = &mut reply.answer {
                SCRATCH.with_borrow_mut(|scratch| {
                    mesh_section(&around, &content.blocks, scratch, &mut answer.mesh);
                });
                answer.done = true;
            }
            // Before the answer, so that no worker still holds a section once all have come.
            drop(around);
        });
        (request, job)
    }

    pub fn cancel(&self, job: JobId) {
        self.jobs.cancel(job);
    }

    /// An answer, if one has come. Give its mesh back with [`Self::recycle`].
    pub fn answer(&mut self) -> Option<Answer> {
        let answer = self.answers.1.try_recv().ok()?;
        self.out -= 1;
        Some(answer)
    }

    /// Waits until all jobs have answered, and appends the answers in the order of the requests.
    pub fn wait(&mut self, answers: &mut Vec<Answer>) {
        // Every job answers, so this ends.
        while self.out > 0
            && let Ok(answer) = self.answers.1.recv()
        {
            self.out -= 1;
            answers.push(answer);
        }
        answers.sort_unstable_by_key(|answer| answer.request);
    }

    pub fn recycle(&mut self, mesh: SectionMesh) {
        self.spare.push(mesh);
    }
}
