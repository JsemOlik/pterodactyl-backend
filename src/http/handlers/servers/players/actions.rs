use laravel::http::NoContent;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, invalid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::supported;
use crate::http::handlers::servers::command;
use crate::http::server_access::ClientServer;
use crate::minecraft::is_player_name;
use crate::permissions::Permission;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlayerAction {
    Kick,
    Ban,
    Unban,
    Op,
    Deop,
    WhitelistAdd,
    WhitelistRemove,
    /// Only let whitelisted players join. Takes no player.
    WhitelistOn,
    /// Let everyone join. Takes no player.
    WhitelistOff,
}

impl PlayerAction {
    /// The console command, which every version of the game has, and the event it's logged as.
    fn command(self) -> (&'static str, &'static str) {
        match self {
            Self::Kick => ("kick", "server:player.kick"),
            Self::Ban => ("ban", "server:player.ban"),
            Self::Unban => ("pardon", "server:player.unban"),
            Self::Op => ("op", "server:player.op"),
            Self::Deop => ("deop", "server:player.deop"),
            Self::WhitelistAdd => ("whitelist add", "server:player.whitelist-add"),
            Self::WhitelistRemove => ("whitelist remove", "server:player.whitelist-remove"),
            Self::WhitelistOn => ("whitelist on", "server:player.whitelist-on"),
            Self::WhitelistOff => ("whitelist off", "server:player.whitelist-off"),
        }
    }

    fn takes_player(self) -> bool {
        !matches!(self, Self::WhitelistOn | Self::WhitelistOff)
    }

    fn takes_reason(self) -> bool {
        matches!(self, Self::Kick | Self::Ban)
    }
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct PlayerActionInput {
    #[validate(required)]
    action: PlayerAction,
    /// The player's name. Everything but turning the whitelist on or off needs one.
    #[validate(max_length(32))]
    player: Option<String>,
    /// Shown to the player when they're kicked or banned.
    #[validate(max_length(200))]
    reason: Option<String>,
}

/// Kick, ban, op or whitelist a player, or undo it. The panel types the command into the console, so the server has to
/// be running, and what comes of it shows up there and a moment later in the lists.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/players/actions", operation_id = "managePlayerOnMyServer",
    tag = "servers",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = PlayerActionInput,
    responses(
        (status = 204),
        (status = 403),
        (status = 404, description = "No such server, or it doesn't run Minecraft: Java Edition"),
        (status = 409),
        (status = 422),
        (status = 502, description = "The server isn't running, or Wings couldn't be reached")
    )
)]
pub async fn store(access: ClientServer, input: ValidRequest<PlayerActionInput>) -> laravel::Result<NoContent> {
    access.authorize(Permission::ControlConsole)?;
    supported(&access)?;

    let action = input.action;
    let (verb, event) = action.command();
    let mut line = verb.to_owned();
    let player = input.player.as_deref().map(str::trim).filter(|_| action.takes_player());
    if action.takes_player() {
        match player {
            Some(player) if is_player_name(player) => {
                line.push(' ');
                line.push_str(player);
            }
            _ => invalid!(player => "Enter a player's name, without spaces."),
        }
    }
    // Every line typed into the console is a command of its own, so a reason has to stay on this one.
    let reason = input
        .reason
        .as_deref()
        .filter(|_| action.takes_reason())
        .map(|reason| {
            reason
                .split(|c: char| c.is_control() || c.is_whitespace())
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|reason| !reason.is_empty());
    if let Some(reason) = &reason {
        line.push(' ');
        line.push_str(reason);
    }

    command::send(&access, &line).await?;

    let mut activity = access.activity(event, input.request());
    if let Some(player) = player {
        activity = activity.property("player", player);
    }
    if let Some(reason) = reason {
        activity = activity.property("reason", reason);
    }
    activity.log().await?;

    Ok(NoContent)
}
