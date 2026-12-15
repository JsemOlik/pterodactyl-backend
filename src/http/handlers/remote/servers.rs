use laravel::prelude::*;
use serde::Serialize;

use crate::models::Node;

#[laravel::query]
pub struct ServerPage {
    /// Wings asks for page 0 first, and means page 1.
    #[default = 1]
    page: u64,
    #[default = 50]
    #[validate(min_value(1), max_value(500))]
    per_page: u64,
}

/// A server as Wings boots it.
#[derive(Serialize)]
pub struct RawServer {
    pub uuid: String,
    pub settings: serde_json::Value,
    pub process_configuration: serde_json::Value,
}

/// Laravel's old pagination `meta`, which Wings reads to fetch the remaining pages.
#[derive(Debug, PartialEq, Serialize)]
pub struct Meta {
    pub current_page: u64,
    pub from: Option<u64>,
    pub last_page: u64,
    pub per_page: u64,
    pub to: Option<u64>,
    pub total: u64,
}

impl Meta {
    pub fn new(page: u64, per_page: u64, total: u64, count: u64) -> Self {
        let first = (page - 1) * per_page + 1;
        Self {
            current_page: page,
            from: (count > 0).then_some(first),
            last_page: total.div_ceil(per_page).max(1),
            per_page,
            to: (count > 0).then(|| first + count - 1),
            total,
        }
    }
}

#[derive(Serialize)]
pub struct ServerList {
    pub data: Vec<RawServer>,
    pub meta: Meta,
}

/// The servers on the calling node, which Wings fetches when it boots.
pub async fn index(Authenticated(_node): Authenticated<Node>, Query(query): Query<ServerPage>) -> Json<ServerList> {
    let page = query.page.max(1);
    // Servers arrive in Phase 3; until then every node is empty.
    let data: Vec<RawServer> = Vec::new();

    Json(ServerList {
        meta: Meta::new(page, query.per_page, 0, data.len() as u64),
        data,
    })
}

/// One server's configuration, which Wings fetches before starting it.
pub async fn show(Authenticated(_node): Authenticated<Node>) -> laravel::Result<Json<RawServer>> {
    Err(laravel::abort_with(404, "The server doesn't exist on this node."))
}

#[cfg(test)]
mod tests {
    use super::Meta;

    #[test]
    fn meta_matches_laravel_pagination() {
        assert_eq!(
            Meta::new(1, 50, 0, 0),
            Meta {
                current_page: 1,
                from: None,
                last_page: 1,
                per_page: 50,
                to: None,
                total: 0
            }
        );
        assert_eq!(
            Meta::new(2, 50, 120, 50),
            Meta {
                current_page: 2,
                from: Some(51),
                last_page: 3,
                per_page: 50,
                to: Some(100),
                total: 120
            }
        );
        assert_eq!(Meta::new(3, 50, 120, 20).to, Some(120));
    }
}
