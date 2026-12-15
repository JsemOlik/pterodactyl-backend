use laravel::config::Section;
use url::Url;

/// Where the SPA is served. Links in emails point here.
#[derive(Debug, Clone, Section)]
pub struct Frontend {
    /// Defaults to `APP_URL`, for the usual setup where the panel serves the SPA or one proxy fronts both.
    #[env("FRONTEND_URL")]
    pub url: Option<String>,
}

/// An absolute URL to a page of the SPA.
pub fn frontend_url(path: &str, query: &[(&str, &str)]) -> laravel::Result<String> {
    let config = laravel::config();
    let base = config
        .section::<Frontend>()
        .url
        .clone()
        .unwrap_or_else(|| config.app.url.clone());

    let mut url = Url::parse(&base)?.join(path)?;
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }

    Ok(url.into())
}
