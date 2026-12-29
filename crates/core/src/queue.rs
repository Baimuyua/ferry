use crate::{Kind, Location, Site, Stamp, join, new_id, parent};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Queued,
    Running,
    Pausing,
    Paused,
    Failed(String),
    Done,
}

impl State {
    pub fn busy(&self) -> bool {
        matches!(self, Self::Running | Self::Pausing)
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Queued => "等待中",
            Self::Running => "传输中",
            Self::Pausing => "暂停中",
            Self::Paused => "已暂停",
            Self::Failed(_) => "失败",
            Self::Done => "已完成",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub from: Location,
    pub to: Location,
    /// Canonical destination root selected by the user.
    pub root: String,
    pub source: Stamp,
    pub previous: Option<Stamp>,
    pub state: State,
    pub bytes: u64,
    #[serde(skip)]
    pub speed: u64,
}
impl Job {
    pub fn new(
        from: Location,
        to: Location,
        root: String,
        source: Stamp,
        previous: Option<Stamp>,
    ) -> Self {
        Self {
            id: new_id(),
            from,
            to,
            root,
            source,
            previous,
            state: State::Queued,
            bytes: 0,
            speed: 0,
        }
    }
    pub fn total(&self) -> u64 {
        if self.source.kind == Kind::Dir {
            0
        } else {
            self.source.size
        }
    }
    pub fn partial(&self) -> Result<String> {
        join(&parent(&self.to.path), &format!(".ferry-{}.part", self.id))
    }
    pub fn involves(&self, site: &Site) -> bool {
        self.from.site == *site || self.to.site == *site
    }
    pub fn pause(&mut self) {
        self.state = match self.state {
            State::Queued => State::Paused,
            State::Running => State::Pausing,
            _ => return,
        };
    }
    pub fn retry(&mut self) {
        if matches!(self.state, State::Paused | State::Failed(_)) {
            self.state = State::Queued;
        }
    }
    pub fn finish(&mut self, outcome: Result<bool, String>) {
        self.speed = 0;
        self.state = match outcome {
            Ok(true) => {
                self.bytes = self.total();
                State::Done
            }
            Ok(false) => State::Paused,
            Err(e) => State::Failed(e),
        };
    }
}

pub const PARALLEL: usize = 3;
#[derive(Default)]
pub struct Queue {
    pub jobs: Vec<Job>,
}
impl Queue {
    /// A reused SSH alias may now point at a different asset.
    pub fn pause_waiting_for(&mut self, site: &Site) -> usize {
        let mut paused = 0;
        for job in &mut self.jobs {
            if job.state == State::Queued && job.involves(site) {
                job.pause();
                paused += 1;
            }
        }
        paused
    }
    pub fn recover(mut jobs: Vec<Job>) -> Self {
        for job in &mut jobs {
            if job.state.busy() || job.state == State::Queued {
                job.state = State::Paused;
            }
            job.speed = 0;
        }
        Self { jobs }
    }
    pub fn add(&mut self, jobs: Vec<Job>) -> Result<()> {
        let mut targets: std::collections::HashSet<_> = self
            .jobs
            .iter()
            .filter(|j| j.state != State::Done)
            .map(|j| &j.to)
            .collect();
        for j in &jobs {
            ensure!(j.from != j.to, "源和目标相同");
            ensure!(
                targets.insert(&j.to),
                "目标已在队列中，请先处理旧任务：{}",
                j.to.path
            );
        }
        self.jobs.extend(jobs);
        Ok(())
    }
    pub fn start_ready(&mut self, online: impl Fn(&Site) -> bool) -> Vec<Job> {
        let free = PARALLEL.saturating_sub(self.jobs.iter().filter(|j| j.state.busy()).count());
        self.jobs
            .iter_mut()
            .filter(|j| j.state == State::Queued && online(&j.from.site) && online(&j.to.site))
            .take(free)
            .map(|j| {
                j.state = State::Running;
                j.clone()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job(i: u32) -> Job {
        let stat = Stamp {
            kind: Kind::File,
            size: 20,
            modified: None,
            mode: None,
        };
        Job::new(
            Location {
                site: Site::Local,
                path: "/x".into(),
            },
            Location {
                site: Site::Server("b".into()),
                path: format!("/{i}"),
            },
            "/".into(),
            stat,
            None,
        )
    }
    #[test]
    fn parallel_limit_includes_pausing() {
        let mut q = Queue::default();
        q.add((0..5).map(job).collect()).unwrap();
        assert_eq!(q.start_ready(|_| true).len(), 3);
        q.jobs[0].pause();
        assert!(q.start_ready(|_| true).is_empty());
        q.jobs[0].finish(Ok(false));
        assert_eq!(q.start_ready(|_| true).len(), 1);
    }
    #[test]
    fn duplicates_reject_entire_batch() {
        let mut q = Queue::default();
        assert!(q.add(vec![job(1), job(1)]).is_err());
        assert!(q.jobs.is_empty());
    }
    #[test]
    fn reconnect_pauses_only_the_affected_waiting_transfers() {
        let asset = Site::Server("b".into());
        let mut q = Queue::default();
        q.add((0..4).map(job).collect()).unwrap();
        q.jobs[0].state = State::Running;
        q.jobs[1].to.site = Site::Server("c".into());
        q.jobs[2].from.site = asset.clone();
        q.jobs[2].to.site = Site::Local;
        assert_eq!(q.pause_waiting_for(&asset), 2);
        assert_eq!(q.start_ready(|_| true).len(), 1);
        assert_eq!(q.jobs[0].state, State::Running);
        assert_eq!(q.jobs[1].state, State::Running);
        assert_eq!(q.jobs[2].state, State::Paused);
        assert_eq!(q.jobs[3].state, State::Paused);
    }
    #[test]
    fn offline_jobs_wait() {
        let mut q = Queue::default();
        q.add(vec![job(1)]).unwrap();
        assert!(q.start_ready(|s| *s == Site::Local).is_empty());
        assert_eq!(q.jobs[0].state, State::Queued);
    }
    #[test]
    fn restart_does_not_start_network() {
        let mut j = job(2);
        j.state = State::Running;
        j.bytes = 10;
        let mut q = Queue::recover(vec![j]);
        assert!(q.start_ready(|_| true).is_empty());
        assert_eq!(q.jobs[0].bytes, 10);
    }
    #[test]
    fn retry_keeps_identity_and_progress() {
        let mut j = job(1);
        let path = j.partial().unwrap();
        j.bytes = 10;
        j.finish(Err("timeout".into()));
        j.retry();
        assert_eq!(j.partial().unwrap(), path);
        assert_eq!(j.bytes, 10);
        j.finish(Ok(true));
        j.retry();
        assert_eq!(j.state, State::Done);
        assert_eq!(j.bytes, 20);
    }
}
