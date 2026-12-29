use anyhow::{Context as _, Result};
use chrono::Utc;
use database::voice_connection;
use serenity::all::{ChannelId, Context, GuildId, UserId, VoiceState};
use songbird::input::Input;

use crate::{
    audio::{Audio, AudioRepository, cache::PredefinedUtterance},
    bot::{
        core::BotCore,
        voice::{BotVoice, BotVoiceProcessor},
    },
    event_handler::{
        Handler,
        disposition::{EventDisposition, HandledEvent},
    },
    user_speaker::Speaker,
    utils::to_expires_at,
};

#[allow(unused)]
#[derive(Debug, Clone)]
struct VoiceStateUpdateHandler<'a, Repository> {
    event_handler: &'a Handler<Repository>,
    context: &'a Context,
    old_state: &'a Option<VoiceState>,
    new_state: &'a VoiceState,
    observer: VoiceStateUpdateObserver,
}

#[derive(Debug, Clone)]
struct VoiceStateUpdateObserver {
    id: UserId,
    guild_id: GuildId,
    voice: BotVoice,
}

#[derive(Debug, Clone)]
struct VoiceStateUpdateDisposer<'a, Repository> {
    event_handler: &'a Handler<Repository>,
    context: &'a Context,
    old_state: &'a Option<VoiceState>,
    new_state: &'a VoiceState,
    observer: &'a VoiceStateUpdateObserver,
}

#[derive(Debug, Clone)]
enum VoiceStateUpdateEventType {
    Joined(VoiceStateDispatcher),
    Left(VoiceStateDispatcher),
    Moved(VoiceStateDispatcher),
}

#[derive(Debug, Clone)]
enum VoiceStateDispatcher {
    Me,
    User(UserId),
}

impl<'a, Repository> VoiceStateUpdateHandler<'a, Repository>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    async fn new(
        event_handler: &'a Handler<Repository>,
        context: &'a Context,
        old_state: &'a Option<VoiceState>,
        new_state: &'a VoiceState,
    ) -> Result<Self> {
        let observer = VoiceStateUpdateObserver::new(context, new_state).await?;

        Ok(Self {
            event_handler,
            context,
            old_state,
            new_state,
            observer,
        })
    }

    async fn handle_user_joined(&self, user_id: UserId) -> Result<()> {
        let user = user_id.to_user(&self.context.http).await?;
        let name = user
            .nick_in(&self.context.http, self.observer.guild_id)
            .await
            .or(user.global_name)
            .unwrap_or(user.name);

        let utterance_user = format!("{name}さんが");
        let utterance_has_just_connected = PredefinedUtterance::Connected.to_string();

        for text in [utterance_user, utterance_has_just_connected] {
            let audio = Audio {
                text,
                speaker: self.observer.voice.speaker.speaker.clone(),
                speed: self.observer.voice.speaker.speed,
            };

            self.observer.voice.enqueue(audio, &self.event_handler.audio_repository).await?;
        }

        let now = Utc::now();

        voice_connection::update(
            &self.event_handler.database,
            self.observer.guild_id.into(),
            now,
            to_expires_at(now),
        )
            .await?;

        Ok(())
    }

    async fn handle_bot_joined(&self) -> Result<()> {
        let utterance_has_just_connected = PredefinedUtterance::Connected.to_string();

        let audio = Audio {
            text: utterance_has_just_connected,
            speaker: self.observer.voice.speaker.speaker.clone(),
            speed: self.observer.voice.speaker.speed,
        };

        self.observer.voice.enqueue(audio, &self.event_handler.audio_repository).await?;

        let now = Utc::now();

        voice_connection::update(
            &self.event_handler.database,
            self.observer.guild_id.into(),
            now,
            to_expires_at(now),
        )
            .await?;

        Ok(())
    }

    async fn handle_user_left(&self) -> Result<()> {
        {
            self
                .observer
                .voice
                .call()
                .lock()
                .await
                .leave()
                .await
                .context("failed to leave when bot is alone in voice channel")?;
        }

        Ok(())
    }

    async fn handle_bot_left(&self) -> Result<()> {
        voice_connection::delete_by_guild_ids(&self.event_handler.database, [self.observer.guild_id.get()]).await?;

        Ok(())
    }

    async fn handle(&self) -> Result<()> {
        let disposer = VoiceStateUpdateDisposer::new(
            self.event_handler,
            self.context,
            self.old_state,
            self.new_state,
            &self.observer,
        )
            .await?;

        match disposer.dispose().await {
            EventDisposition::Ignore => (),
            EventDisposition::Handle(event_type) => match event_type {
                VoiceStateUpdateEventType::Joined(VoiceStateDispatcher::Me) => self.handle_bot_joined().await?,
                VoiceStateUpdateEventType::Joined(VoiceStateDispatcher::User(user_id)) => self.handle_user_joined(user_id).await?,
                VoiceStateUpdateEventType::Left(VoiceStateDispatcher::Me) => self.handle_bot_left().await?,
                VoiceStateUpdateEventType::Left(VoiceStateDispatcher::User(_)) => self.handle_user_left().await?,
                VoiceStateUpdateEventType::Moved(VoiceStateDispatcher::Me) => (),
                VoiceStateUpdateEventType::Moved(VoiceStateDispatcher::User(_)) => (),
            },
        }

        Ok(())
    }
}

impl VoiceStateUpdateObserver {
    async fn new(context: &Context, new_state: &VoiceState) -> Result<Self> {
        let id = Self::id(context).await?;
        let guild_id = new_state.guild_id.ok_or(anyhow::anyhow!("bot is not in a guild"))?;
        let speaker = Speaker::default();
        let voice = BotVoice::new(context, guild_id, speaker).await?;

        Ok(Self { id, guild_id, voice })
    }
}

impl BotCore for VoiceStateUpdateObserver {}

impl<'a, Repository> VoiceStateUpdateDisposer<'a, Repository> {
    async fn new(
        event_handler: &'a Handler<Repository>,
        context: &'a Context,
        old_state: &'a Option<VoiceState>,
        new_state: &'a VoiceState,
        observer: &'a VoiceStateUpdateObserver,
    ) -> Result<Self> {
        Ok(Self {
            event_handler,
            context,
            old_state,
            new_state,
            observer,
        })
    }

    fn is_observed(&self) -> bool {
        let channel_id = self.new_state.channel_id;
        channel_id.is_some() && channel_id == self.observer.voice.channel_id
    }

    async fn was_observed(&self) -> bool {
        let channel_id = self.old_state.as_ref().and_then(|state| state.channel_id);

        let observed_channel_id = voice_connection::fetch_by_guild_id(&self.event_handler.database, self.observer.guild_id.get())
            .await
            .map(|connection| ChannelId::new(connection.voice_channel_id));

        channel_id.is_some() && channel_id == observed_channel_id.ok()
    }

    fn is_me(&self) -> bool {
        self.observer.id == self.new_state.user_id
    }

    fn is_alone(&self) -> bool {
        self
            .observer
            .voice
            .channel
            .as_ref()
            .is_some_and(|channel| match channel.members(&self.context.cache) {
                Ok(members) => members.iter().map(|member| member.user.id).eq([self.observer.id]),
                Err(err) => {
                    tracing::error!(
                        guild = self.observer.guild_id.get(),
                        channel = channel.id.get(),
                        err = ?err,
                        "faield to get members in channel"
                    );

                    false
                },
            })
    }

    async fn dispose(&self) -> EventDisposition<VoiceStateUpdateEventType> {
        let target_user = if self.is_me() {
            VoiceStateDispatcher::Me
        } else {
            VoiceStateDispatcher::User(self.new_state.user_id)
        };

        let is_observed = self.is_observed();

        match &self.old_state {
            Some(old_state) => match (old_state.channel_id, self.new_state.channel_id) {
                // On moved
                (Some(old_channel_id), Some(new_channel_id)) if is_observed && old_channel_id != new_channel_id => {
                    EventDisposition::Handle(VoiceStateUpdateEventType::Moved(target_user))
                },
                // On reconnected
                (Some(_), Some(_)) if is_observed && old_state.session_id != self.new_state.session_id => {
                    EventDisposition::Handle(VoiceStateUpdateEventType::Joined(target_user))
                },
                // On I left
                // On an user left, therefore only I remains in the voice channel
                (Some(_), None) if self.was_observed().await && (self.is_me() || self.is_alone()) => {
                    EventDisposition::Handle(VoiceStateUpdateEventType::Left(target_user))
                },
                _ => EventDisposition::Ignore,
            },
            None => match self.new_state.channel_id {
                // On joined
                Some(_) if is_observed => EventDisposition::Handle(VoiceStateUpdateEventType::Joined(target_user)),
                Some(_) => EventDisposition::Ignore,
                None => EventDisposition::Ignore,
            },
        }
    }
}

impl HandledEvent for VoiceStateUpdateEventType {}

pub(crate) async fn handle<Repository>(
    event_handler: &Handler<Repository>,
    context: &Context,
    old_state: &Option<VoiceState>,
    new_state: &VoiceState,
) -> Result<()>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    let handle = VoiceStateUpdateHandler::new(event_handler, context, old_state, new_state).await?;
    handle.handle().await
}
