use laravel::http::NoContent;
use laravel::prelude::*;

use crate::models::Node;

/// Wings calls this once it has booted, with a `null` body, so servers left installing or restoring when it stopped
/// can be marked as done.
pub async fn store(Authenticated(_node): Authenticated<Node>) -> NoContent {
    // Servers, and so their install and restore states, arrive in Phase 3.
    NoContent
}
