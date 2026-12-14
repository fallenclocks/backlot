use serde::{Deserialize, Serialize};

/// Maximum number of simultaneous or queued UI toast notifications retained.
pub const MAX_TOAST_QUEUE: usize = 16;

/// Default display lifetime (seconds) for newly queued toasts when non-positive is given.
pub const DEFAULT_TOAST_TTL_SEC: f32 = 6.0;

/// Severity badge styling for in-game HUD toasts and banners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToastSeverity {
    Info,
    Success,
    Warning,
    Error,
}

/// Bounded in-game notification card rendered cleanly in the overlay HUD.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToastMessage {
    pub id: u64,
    pub severity: ToastSeverity,
    pub title: String,
    pub body: String,
    pub remaining_sec: f32,
    pub total_sec: f32,
}

/// Fixed-capacity FIFO + TTL notification queue for self-healing alerts and mod feedback.
#[derive(Debug, Clone, Default)]
pub struct ToastQueue {
    next_id: u64,
    items: Vec<ToastMessage>,
}

impl ToastQueue {
    pub fn new() -> Self {
        Self {
            next_id: 0,
            items: Vec::with_capacity(MAX_TOAST_QUEUE),
        }
    }

    pub fn push(
        &mut self,
        severity: ToastSeverity,
        title: impl Into<String>,
        body: impl Into<String>,
        duration_sec: f32,
    ) -> u64 {
        let ttl = if duration_sec.is_finite() && duration_sec > 0.0 {
            duration_sec
        } else {
            DEFAULT_TOAST_TTL_SEC
        };
        if self.items.len() >= MAX_TOAST_QUEUE {
            self.items.remove(0);
        }
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.items.push(ToastMessage {
            id,
            severity,
            title: title.into(),
            body: body.into(),
            remaining_sec: ttl,
            total_sec: ttl,
        });
        id
    }

    /// Push a toast unless an active toast already shares `(severity, title, body)`,
    /// in which case refresh its remaining TTL cleanly in-place.
    pub fn push_dedup(
        &mut self,
        severity: ToastSeverity,
        title: impl Into<String>,
        body: impl Into<String>,
        duration_sec: f32,
    ) -> u64 {
        let title_s = title.into();
        let body_s = body.into();
        let ttl = if duration_sec.is_finite() && duration_sec > 0.0 {
            duration_sec
        } else {
            DEFAULT_TOAST_TTL_SEC
        };
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|t| t.severity == severity && t.title == title_s && t.body == body_s)
        {
            existing.remaining_sec = existing.remaining_sec.max(ttl);
            existing.total_sec = existing.total_sec.max(ttl);
            return existing.id;
        }
        self.push(severity, title_s, body_s, ttl)
    }

    pub fn tick(&mut self, dt_sec: f32) {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return;
        }
        for item in &mut self.items {
            item.remaining_sec -= dt_sec;
        }
        self.items.retain(|item| item.remaining_sec > 0.0);
    }

    pub fn active(&self) -> &[ToastMessage] {
        &self.items
    }

    pub fn dismiss_oldest(&mut self) -> Option<ToastMessage> {
        if self.items.is_empty() {
            None
        } else {
            Some(self.items.remove(0))
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_expires_and_queue_stays_bounded() {
        let mut q = ToastQueue::new();
        for i in 0..(MAX_TOAST_QUEUE + 4) {
            q.push(ToastSeverity::Info, format!("T{i}"), "msg", 2.0);
        }
        assert_eq!(q.len(), MAX_TOAST_QUEUE);
        assert_eq!(q.active()[0].title, "T4");

        q.tick(1.0);
        assert_eq!(q.len(), MAX_TOAST_QUEUE);
        q.tick(1.2);
        assert!(q.is_empty());
    }

    #[test]
    fn push_dedup_refreshes_existing_toast() {
        let mut q = ToastQueue::new();
        let id1 = q.push_dedup(ToastSeverity::Warning, "Quarantine", "bad.pack", 3.0);
        q.tick(2.5);
        assert!((q.active()[0].remaining_sec - 0.5).abs() < 1e-4);

        let id2 = q.push_dedup(ToastSeverity::Warning, "Quarantine", "bad.pack", 5.0);
        assert_eq!(id1, id2);
        assert_eq!(q.len(), 1);
        assert!(q.active()[0].remaining_sec >= 4.99);
    }
}
