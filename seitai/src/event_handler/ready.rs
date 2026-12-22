use anyhow::{Context as _, Result};
use chrono::Utc;
use database::voice_connection;
use futures::future;
use serenity::all::{Context, CreateCommand, Ready};
use songbird::input::Input;

use crate::{audio::AudioRepository, commands, event_handler::Handler, utils};

#[allow(unused)]
struct ReadyHandler<'a, Repository> {
    event_handler: &'a Handler<Repository>,
    context: &'a Context,
    ready: &'a Ready,
}

impl<'a, Repository> ReadyHandler<'a, Repository>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    fn new(event_handler: &'a Handler<Repository>, context: &'a Context, ready: &'a Ready) -> Self {
        Self { event_handler, context, ready }
    }

    async fn set_commands(&self, commands: &[CreateCommand]) -> Result<()> {
        for guild in &self.ready.guilds {
            guild
                .id
                .set_commands(&self.context.http, commands.to_vec())
            .await
            .context("failed to register slash commands")?;
        }

        Ok(())
    }

    async fn reconnect_or_discard_old_connection(&self) -> Result<()> {
        let now = Utc::now();
        let connections = voice_connection::fetch_all(&self.event_handler.database, Some(now)).await?;
        let (expired_connections, valid_connections) = connections
            .into_iter()
            .partition::<Vec<_>, _>(|connection| connection.is_expired.unwrap_or(false));

        let expired_connection_guild_ids = expired_connections.into_iter().map(|connection| connection.guild_id);
        voice_connection::delete_by_guild_ids(&self.event_handler.database, expired_connection_guild_ids).await?;

        // TOOD: If there is no one in the voice channnel, it aborts reconnnection
        let reconnections = valid_connections
            .into_iter()
            .map(async |connection| {
                utils::join(
                    self.context,
                    connection.guild_id.into(),
                    connection.voice_channel_id.into(),
                    connection.text_channel_id.into(),
                    &mut *self.event_handler.connections.lock().await,
                ).await?;

                let now = Utc::now();

                voice_connection::create(
                    &self.event_handler.database,
                    connection.guild_id,
                    connection.voice_channel_id,
                    connection.text_channel_id,
                    now,
                    utils::to_expires_at(now),
                ).await
            });

        future::try_join_all(reconnections).await?;

        Ok(())
    }

    async fn handle(&self) -> Result<()> {
        tracing::info!("{} is ready", self.ready.user.name);

        let commands = &[
            commands::dictionary::register(),
            commands::help::register(),
            commands::join::register(),
            commands::leave::register(),
            commands::voice::register(),
            commands::soundsticker::register(),
        ];

        self.set_commands(commands).await?;
        self.reconnect_or_discard_old_connection().await?;

        Ok(())
    }
}

pub(crate) async fn handle<Repository>(event_handler: &Handler<Repository>, context: &Context, ready: &Ready) -> Result<()>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    let handler = ReadyHandler::new(event_handler, context, ready);
    handler.handle().await
}
