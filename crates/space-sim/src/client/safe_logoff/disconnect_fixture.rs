//! Test-only transport completion for retained-hull player flows.
//! Exercises the safeLogoffTimer.py completion consumer and original supervisor;
//! uses the live client resources, with no additional storage or test flags.
use super::{Client, Registration, Value};

impl Client {
    pub(crate) async fn finish_safe_logoff_for_test(&mut self, registration: &Registration, generation: i64) {
        assert!(self.accept_safe_logoff(registration, &[Value::Int(generation)]).await);
        self.finish(registration, Ok(())).await.unwrap();
    }
}
