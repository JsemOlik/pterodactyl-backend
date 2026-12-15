use std::path::PathBuf;

use laravel::console::{Console, command};

/// Write the `/api/v1` OpenAPI document, for generating the SPA's API client without a running server.
#[command("p:openapi")]
async fn openapi(
    /// Where to write the document. Prints it when omitted.
    #[arg(long)]
    output: Option<PathBuf>,
    console: &mut Console,
) -> laravel::Result<()> {
    let json = crate::openapi::document().to_pretty_json()?;

    match output {
        Some(path) => {
            tokio::fs::write(&path, json).await?;
            console.info(format!("Wrote the OpenAPI document to `{}`.", path.display()));
        }
        None => console.line(json),
    }

    Ok(())
}
