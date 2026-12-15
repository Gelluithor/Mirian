//! Alerts: rules checked against the node every half minute and delivered by
//! ntfy, e-mail or webhook.

pub mod channels;
pub mod engine;
pub mod handlers;
pub mod rules;
