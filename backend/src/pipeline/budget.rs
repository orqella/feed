use std::time::{Duration, Instant};

use super::{PipelineError, schema::Limits};

/// Per-fetch request/time/byte budget. The runner creates one budget for a
/// pipeline fetch and asks it before every request and after every response.
#[derive(Debug, Clone)]
pub struct Budget {
    max_requests: usize,
    max_total_bytes: usize,
    deadline: Instant,
    requests: usize,
    bytes: usize,
}

impl Budget {
    pub fn new(limits: &Limits) -> Self {
        Self {
            max_requests: limits.max_requests,
            max_total_bytes: limits.max_total_bytes,
            deadline: Instant::now() + Duration::from_millis(limits.max_duration_ms),
            requests: 0,
            bytes: 0,
        }
    }

    pub fn begin_request(&mut self) -> Result<(), PipelineError> {
        if self.requests >= self.max_requests {
            return Err(PipelineError::Invalid(format!(
                "pipeline exceeded its {} request budget",
                self.max_requests
            )));
        }
        if Instant::now() >= self.deadline {
            return Err(PipelineError::Invalid(
                "pipeline exceeded its time budget".to_string(),
            ));
        }
        self.requests += 1;
        Ok(())
    }

    pub fn add_bytes(&mut self, bytes: usize) -> Result<(), PipelineError> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > self.max_total_bytes {
            return Err(PipelineError::Invalid(format!(
                "pipeline exceeded its {} byte budget",
                self.max_total_bytes
            )));
        }
        Ok(())
    }

    pub fn requests(&self) -> usize {
        self.requests
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn remaining_requests(&self) -> usize {
        self.max_requests.saturating_sub(self.requests)
    }

    pub fn remaining_bytes(&self) -> usize {
        self.max_total_bytes.saturating_sub(self.bytes)
    }

    pub fn remaining_duration(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            max_requests: 3,
            max_total_bytes: 10,
            max_duration_ms: 60_000,
            ..Limits::default()
        }
    }

    #[test]
    fn enforces_request_and_byte_budgets() {
        let mut budget = Budget::new(&limits());
        assert_eq!(budget.remaining_requests(), 3);
        budget.begin_request().expect("first request");
        budget.begin_request().expect("second request");
        budget.begin_request().expect("third request");
        assert!(budget.begin_request().is_err());
        assert_eq!(budget.requests(), 3);
        assert_eq!(budget.remaining_requests(), 0);

        budget.add_bytes(6).expect("six bytes");
        assert_eq!(budget.remaining_bytes(), 4);
        assert!(budget.add_bytes(5).is_err());
        assert_eq!(budget.bytes(), 11);
    }

    #[test]
    fn reports_remaining_time() {
        let budget = Budget::new(&limits());
        assert!(budget.remaining_duration() > Duration::ZERO);
    }
}
