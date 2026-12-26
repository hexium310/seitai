use anyhow::{Context as _, Result};
use chrono::Utc;
use database::voice_connection::{self, VoiceConnection};
use futures::future;
use serenity::all::{Context, CreateCommand, GuildChannel, GuildId, Member, PartialGuild, Ready, UserId};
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

        future::try_join(
            self.process_expired_connections(expired_connections),
            self.proceed_valid_connections(valid_connections)
        ).await?;

        Ok(())
    }

    async fn process_expired_connections(&self, connections: Vec<VoiceConnection>) -> Result<Vec<VoiceConnection>> {
        let expired_connection_guild_ids = connections.into_iter().map(|connection| connection.guild_id);
        voice_connection::delete_by_guild_ids(&self.event_handler.database, expired_connection_guild_ids).await
    }

    async fn proceed_valid_connection(&self, connection: VoiceConnection, user_id: &UserId) -> Result<Option<VoiceConnection>> {
        let guild = GuildId::new(connection.guild_id).to_partial_guild(&self.context.http).await?;
        let channels = guild.channels(&self.context.http).await?;
        let Some(voice_channel) = channels.get(&connection.voice_channel_id.into()) else {
            return Ok(None);
        };
        let members = voice_channel.members(&self.context.cache)?;
        let me = members.iter().find(|member| member.user.id == *user_id);

        if members.is_empty() {
            // When there is no one in a voice channel.
            tracing::info!("reconnection to {} skipped.", guild.id);
            Ok(None)
        } else if let Some(me) = me && members.len() == 1 {
            // When there is only me with an old session in a voice channel.
            tracing::info!("disconnecting from {} because I am alone in it.", guild.id);
            self.disconnect(&connection, &guild, voice_channel, me).await
        } else {
            tracing::info!("reconnecting to {}.", guild.id);
            self.reconnect(&connection).await
        }
    }

    async fn proceed_valid_connections(&self, connections: Vec<VoiceConnection>) -> Result<Vec<Option<VoiceConnection>>> {
        let user_id = self.ready.user.id;

        let reconnections = connections
            .into_iter()
            .map(|connection| self.proceed_valid_connection(connection, &user_id));

        future::try_join_all(reconnections).await
    }

    async fn reconnect(&self, connection: &VoiceConnection) -> Result<Option<VoiceConnection>> {
        utils::join(
            self.context,
            connection.guild_id.into(),
            connection.voice_channel_id.into(),
            connection.text_channel_id.into(),
            &mut *self.event_handler.connections.lock().await,
        ).await?;

        let now = Utc::now();

        let voice_connection = voice_connection::create(
            &self.event_handler.database,
            connection.guild_id,
            connection.voice_channel_id,
            connection.text_channel_id,
            now,
            utils::to_expires_at(now),
        ).await?;

        Ok(Some(voice_connection))
    }

    async fn disconnect(
        &self,
        connection: &VoiceConnection,
        guild: &PartialGuild,
        voice_channel: &GuildChannel,
        me: &Member,
    ) -> Result<Option<VoiceConnection>> {
        if guild.user_permissions_in(voice_channel, me).move_members() {
            me.disconnect_from_voice(&self.context.http).await?;
        } else {
            utils::join(
                self.context,
                connection.guild_id.into(),
                connection.voice_channel_id.into(),
                connection.text_channel_id.into(),
                &mut *self.event_handler.connections.lock().await,
            ).await?;

            utils::leave(self.context, connection.guild_id.into()).await?;
        }

        Ok(None)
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

        future::try_join(self.set_commands(commands), self.reconnect_or_discard_old_connection()).await?;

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
