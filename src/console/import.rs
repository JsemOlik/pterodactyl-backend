use laravel::config::database::ConnectionConfig;
use laravel::console::{Console, command};
use laravel::db;

use crate::import::{self, Source};

/// Copy a Pterodactyl Panel 1.11 or 2.x database into this panel, which must be empty. Wings keeps working.
#[command("p:import")]
async fn import_panel(
    /// The old panel's database, such as `mysql://pterodactyl:password@127.0.0.1:3306/panel`.
    #[arg(long)]
    from: Option<String>,
    /// The old panel's `APP_KEY`, from its `.env`. Prefer the prompt: a key passed here ends up in your shell history.
    #[arg(long)]
    key: Option<String>,
    /// Don't ask before copying.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let from = match from {
        Some(from) => from,
        None => {
            console
                .ask("The old panel's database URL (mysql://user:password@host:3306/database)")
                .required(true)
                .await?
        }
    };
    let key = match key {
        Some(key) => key,
        None => console.password("The old panel's APP_KEY").required(true).await?,
    };

    let connection = db::manager().connect(ConnectionConfig::new(from).max_connections(2))?;
    let source = match Source::open(connection, &key).await {
        Ok(source) => source,
        Err(error) => {
            console.error(error.to_string());
            return Ok(1);
        }
    };
    console.info(format!("Found a Pterodactyl Panel {} database.", source.version()));
    if !force
        && !console
            .confirm("Copy it into this panel? Nothing is changed on the old panel.")
            .default(true)
            .await?
    {
        return Ok(1);
    }

    let report = match import::run(&source).await {
        Ok(report) => report,
        Err(error) => {
            console.error(format!("Nothing was copied: {error}"));
            return Ok(1);
        }
    };

    console.table(
        ["Copied", "Rows"],
        report
            .counts
            .iter()
            .map(|(what, count)| [what.to_string(), count.to_string()]),
    );
    for note in &report.notes {
        console.warn(note);
    }
    console.success(
        "Done. Point this panel's URL where the old one was: Wings and its nodes keep their tokens, \
         so they connect as before.",
    );

    Ok(0)
}
