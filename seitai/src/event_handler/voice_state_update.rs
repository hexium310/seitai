use anyhow::{Context as _, Result};
use chrono::Utc;
use database::voice_connection;
use ordered_float::NotNan;
use serenity::all::{ChannelId, ChannelType, Context, GuildId, UserId, VoiceState};
use songbird::input::Input;

use crate::{
    audio::{Audio, AudioRepository, cache::PredefinedUtterance},
    bot::Bot,
    event_handler::Handler,
    songbird_manager::SongbirdManager,
    speaker::Speaker,
    utils::to_expires_at,
};

#[allow(unused)]
struct VoiceStateUpdateHandler<'a, Repository> {
    event_handler: &'a Handler<Repository>,
    context: &'a Context,
    old_state: &'a Option<VoiceState>,
    new_state: &'a VoiceState,
    observer: VoiceStateObserver<'a>,
    change: VoiceStateChange<'a>,
}

#[derive(Clone)]
struct VoiceStateObserver<'a> {
    context: &'a Context,
    new_state: &'a VoiceState,
    songbird_manager: SongbirdManager<'a>,
}

struct VoiceStateChange<'a> {
    old_state: &'a Option<VoiceState>,
    new_state: &'a VoiceState,
    observer: VoiceStateObserver<'a>,
}

#[derive(Debug)]
enum VoiceStateKind {
    Joined(VoiceStateDispatcher),
    Left(VoiceStateDispatcher),
    Moved(VoiceStateDispatcher),
    Others,
}

#[derive(Debug)]
enum VoiceStateDispatcher {
    Me,
    User(UserId),
}

const SYSTEM_SPEAKER: &str = "1";

impl<'a, Repository> VoiceStateUpdateHandler<'a, Repository>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    fn new(event_handler: &'a Handler<Repository>, context: &'a Context, old_state: &'a Option<VoiceState>, new_state: &'a VoiceState) -> Self {
        let observer = VoiceStateObserver::new(context, new_state);
        let change = VoiceStateChange::new(old_state, new_state, observer.clone());

        Self { event_handler, context, old_state, new_state, observer, change }
    }

    async fn handle_user_joined(&self, user_id: UserId) -> Result<()> {
        let Some(guild_id) = self.observer.guild_id() else {
            return Ok(());
        };

        let user = user_id.to_user(&self.context.http).await?;
        let name = user
            .nick_in(&self.context.http, guild_id)
            .await
            .or(user.global_name)
            .unwrap_or(user.name);

        let utterance_user = format!("{name}さんが");
        let utterance_has_just_connected = PredefinedUtterance::Connected.to_string();

        for text in [utterance_user, utterance_has_just_connected] {
            let audio = Audio {
                text,
                speaker: SYSTEM_SPEAKER.to_string(),
                speed: NotNan::new(Speaker::default_speed()).unwrap(),
            };

            self.observer.enqueue(audio, &self.event_handler.audio_repository).await?;
        }

        let now = Utc::now();

        voice_connection::update(
            &self.event_handler.database,
            guild_id.into(),
            now,
            to_expires_at(now),
        ).await?;

        Ok(())
    }

    async fn handle_bot_joined(&self) -> Result<()> {
        let (Some(guild_id), Some(channel_id)) = (self.observer.guild_id(), self.observer.channel_id().await?) else {
            return Ok(());
        };

        let utterance_has_just_connected = PredefinedUtterance::Connected.to_string();

        let audio = Audio {
            text: utterance_has_just_connected,
            speaker: SYSTEM_SPEAKER.to_string(),
            speed: NotNan::new(Speaker::default_speed()).unwrap(),
        };

        self.observer.enqueue(audio, &self.event_handler.audio_repository).await?;

        let mut connections = self.event_handler.connections.lock().await;
        connections.insert(guild_id, channel_id);

        let now = Utc::now();

        voice_connection::update(
            &self.event_handler.database,
            guild_id.into(),
            now,
            to_expires_at(now),
        ).await?;

        Ok(())
    }

    async fn handle_bot_left(&self) -> Result<()> {
        let Some(guild_id) = self.new_state.guild_id else {
            return Ok(());
        };

        let mut connections = self.event_handler.connections.lock().await;
        connections.remove(&guild_id);

        voice_connection::delete_by_guild_ids(&self.event_handler.database, [guild_id.get()]).await?;

        Ok(())
    }

    async fn handle_left(&self) -> Result<()> {
        let Some(channel) = self.observer.channel().await? else {
            return Ok(());
        };

        if channel.kind != ChannelType::Voice {
            return Ok(());
        }

        let members = channel
            .members(&self.context.cache)
            .with_context(|| format!("failed to get members in channel {}", channel.id))?;
        let is_alone = members.iter().map(|v| v.user.id).eq([self.observer.id().await?]);

        if is_alone {
            let call = self.observer.call().await?;
            call.lock().await.leave().await.context("failed to leave when bot is alone in voice channel")?;
        }

        Ok(())
    }

    async fn handle(&self) -> Result<()> {
        match self.change.kind().await {
            VoiceStateKind::Joined(VoiceStateDispatcher::Me) => self.handle_bot_joined().await?,
            VoiceStateKind::Joined(VoiceStateDispatcher::User(user_id))=> self.handle_user_joined(user_id).await?,
            VoiceStateKind::Left(VoiceStateDispatcher::Me) => self.handle_bot_left().await?,
            VoiceStateKind::Left(VoiceStateDispatcher::User(_)) => self.handle_left().await?,
            VoiceStateKind::Moved(VoiceStateDispatcher::Me) => (),
            VoiceStateKind::Moved(VoiceStateDispatcher::User(_)) => (),
            VoiceStateKind::Others => (),
        }

        Ok(())
    }
}

impl<'a> VoiceStateChange<'a> {
    fn new(old_state: &'a Option<VoiceState>, new_state: &'a VoiceState, observer: VoiceStateObserver<'a>) -> Self {
        Self { old_state, new_state, observer }
    }

    #[tracing::instrument(
        level = "debug",
        ret,
        fields(
            user_id = ?self.new_state.user_id,
            guild_id = ?self.new_state.guild_id,
            channel_id = ?self.new_state.channel_id,
        ),
        skip_all,
    )]
    async fn kind(&self) -> VoiceStateKind {
        let target_user = if self.is_me().await {
            VoiceStateDispatcher::Me
        } else {
            VoiceStateDispatcher::User(self.new_state.user_id)
        };

        let is_observed = self.observer.is_observed(self.new_state.channel_id).await;

        match &self.old_state {
            Some(old_state) => {
                let was_observed = self.observer.is_observed(old_state.channel_id).await;
                match (old_state.channel_id, self.new_state.channel_id) {
                    (Some(old_channel_id), Some(new_channel_id)) if is_observed && old_channel_id != new_channel_id => VoiceStateKind::Moved(target_user),
                    // Reconnection
                    (Some(_), Some(_)) if is_observed && old_state.session_id != self.new_state.session_id => VoiceStateKind::Joined(target_user),
                    (Some(_), None) if was_observed => VoiceStateKind::Left(target_user),
                    _ => VoiceStateKind::Others,
                }
            },
            None => match self.new_state.channel_id {
                Some(_) if is_observed => VoiceStateKind::Joined(target_user),
                Some(_) => VoiceStateKind::Others,
                None => unreachable!(),
            },
        }
    }

    async fn is_me(&self) -> bool {
        self.observer.id().await.is_ok_and(|bot_id| bot_id == self.new_state.user_id)
    }
}

impl<'a> VoiceStateObserver<'a> {
    fn new(context: &'a Context, new_state: &'a VoiceState) -> Self {
        Self {
            context,
            new_state,
            songbird_manager: SongbirdManager::new(context),
        }
    }

    async fn is_observed(&self, channel_id: Option<ChannelId>) -> bool {
        self.channel_id().await.is_ok_and(|observed_channel_id| observed_channel_id == channel_id)
    }
}

impl<'a> Bot for VoiceStateObserver<'a> {
    fn context(&self) -> &Context {
        self.context
    }

    fn guild_id(&self) -> Option<GuildId> {
        self.new_state.guild_id
    }

    fn songbird_manager(&self) -> &SongbirdManager<'_> {
        &self.songbird_manager
    }
}

pub(crate) async fn handle<Repository>(event_handler: &Handler<Repository>, context: &Context, old_state: &Option<VoiceState>, new_state: &VoiceState) -> Result<()>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    let handle = VoiceStateUpdateHandler::new(event_handler, context, old_state, new_state);
    handle.handle().await
}
