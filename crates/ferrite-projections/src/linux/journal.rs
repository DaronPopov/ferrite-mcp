use std::{
    collections::VecDeque,
    fs::File,
    io::Read,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::{json, Value};

const RETAINED: usize = 256;
const PAGE: usize = 64;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    ProjectionRegistered,
    ProjectionRemoved,
    SourceChanged,
    ProjectionInvalidated,
    ExtractionQueued,
    ExtractionStarted,
    ExtractionCompleted,
    ExtractionFailed,
    GenerationPublished,
    ViewerSynchronized,
    ViewerSynchronizationFailed,
    CanvasSelectionChanged,
    AnnotationCreated,
    AnnotationUpdated,
    AnnotationRemoved,
    AgentOperationStarted,
    AgentOperationCompleted,
}

#[derive(Serialize)]
struct Event {
    version: u8,
    epoch: String,
    sequence: u64,
    timestamp_ms: u64,
    kind: Kind,
    id: String,
    generation: Option<u64>,
    attempt: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<crate::Activity>,
}

pub(super) struct Journal {
    epoch: String,
    sequence: u64,
    events: VecDeque<Event>,
}

impl Journal {
    pub fn new() -> anyhow::Result<Self> {
        let mut bytes = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let epoch = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            epoch,
            sequence: 0,
            events: VecDeque::new(),
        })
    }

    pub fn push(&mut self, kind: Kind, id: &str, generation: Option<u64>, attempt: Option<u64>) {
        self.append(kind, id.to_owned(), generation, attempt, None);
    }

    pub fn activity(&mut self, activity: crate::Activity) -> anyhow::Result<()> {
        let valid = |s: &str, max: usize| {
            !s.is_empty()
                && s.len() <= max
                && s.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        };
        anyhow::ensure!(
            valid(&activity.tool, 64)
                && valid(&activity.operation_id, 64)
                && activity.projection.as_deref().is_none_or(
                    |id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                )
                && activity.outcome.is_some() == activity.duration_micros.is_some(),
            "Invalid activity metadata"
        );
        let kind = if activity.outcome.is_some() {
            Kind::AgentOperationCompleted
        } else {
            Kind::AgentOperationStarted
        };
        self.append(
            kind,
            activity.projection.clone().unwrap_or_default(),
            None,
            None,
            Some(activity),
        );
        Ok(())
    }

    fn append(
        &mut self,
        kind: Kind,
        id: String,
        generation: Option<u64>,
        attempt: Option<u64>,
        activity: Option<crate::Activity>,
    ) {
        self.sequence += 1;
        if self.events.len() == RETAINED {
            self.events.pop_front();
        }
        self.events.push_back(Event {
            version: 1,
            epoch: self.epoch.clone(),
            sequence: self.sequence,
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            kind,
            id,
            generation,
            attempt,
            activity,
        });
    }

    pub fn read(&self, epoch: Option<&str>, after: Option<u64>) -> Value {
        let earliest = self
            .events
            .front()
            .map_or(self.sequence + 1, |event| event.sequence);
        let cursor = after.unwrap_or(earliest - 1);
        let gap = epoch.is_some_and(|epoch| epoch != self.epoch)
            || after.is_some() && epoch.is_none()
            || cursor < earliest - 1
            || cursor > self.sequence;
        let events: Vec<_> = if gap {
            Vec::new()
        } else {
            self.events
                .iter()
                .filter(|event| event.sequence > cursor)
                .take(PAGE)
                .collect()
        };
        let next = events
            .last()
            .map_or(if gap { self.sequence } else { cursor }, |event| {
                event.sequence
            });
        json!({"epoch": self.epoch, "gap": gap, "earliest": earliest, "latest": self.sequence, "next": next, "events": events})
    }
}
