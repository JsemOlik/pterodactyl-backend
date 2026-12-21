use laravel::http::NoContent;
use laravel::http::client;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::http::server_access::ClientServer;
use crate::permissions::Permission;
use crate::wings;

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct CommandInput {
    #[validate(required, max_length(2000))]
    command: String,
}

/// Type a command into the server's console.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/command", operation_id = "sendMyServerCommand",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = CommandInput,
    responses(
        (status = 204),
        (status = 403),
        (status = 404),
        (status = 409),
        (status = 502, description = "The server isn't running, or Wings couldn't be reached")
    )
)]
pub async fn store(access: ClientServer, input: ValidRequest<CommandInput>) -> laravel::Result<NoContent> {
    access.authorize(Permission::ControlConsole)?;

    send(&access, &input.command).await?;
    access
        .activity("server:console.command", input.request())
        .property("command", &input.command)
        .log()
        .await?;

    Ok(NoContent)
}

/// Types a command into the console, or says why it couldn't.
pub async fn send(access: &ClientServer, command: &str) -> laravel::Result<()> {
    wings::send_command(&access.node, &access.server, command)
        .await
        .map_err(|error| {
            let message = match &error {
                client::Error::Status(response) if response.status() == 502 => {
                    "The server has to be running to take commands.".to_owned()
                }
                // A server that was never started has no container, which Wings calls an unexpected error.
                client::Error::Status(response) if response.status() == 500 => {
                    tracing::warn!(server = access.server.id, %error, "Wings couldn't run the command");
                    "Wings couldn't run the command. Check that the server is running.".to_owned()
                }
                _ => {
                    tracing::warn!(server = access.server.id, %error, "Wings couldn't send the command");
                    format!("Couldn't reach Wings on {}.", access.node.name)
                }
            };
            laravel::abort_with(502, message)
        })
}
