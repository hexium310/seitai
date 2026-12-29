use std::sync::Arc;

use anyhow::{Context as _, Result};
use serenity::all::{ChannelId, Context, GuildChannel, GuildId, UserId};
use songbird::{Call, Songbird, input::Input};
use tokio::sync::Mutex;

use crate::{
    audio::{ Audio, AudioRepository },
    user_speaker::Speaker,
};

#[derive(Debug, Clone)]
pub(crate) struct BotVoice {
    pub(crate) client: Arc<Songbird>,
    pub(crate) guild_id: GuildId,
    pub(crate) channel_id: Option<ChannelId>,
    pub(crate) channel: Option<GuildChannel>,
    pub(crate) speaker: Speaker,
}

pub(crate) trait BotVoiceProcessor {
    fn inner_call(client: &Songbird, guild_id: GuildId) -> Arc<Mutex<Call>>;

    fn call(&self) -> Arc<Mutex<Call>>;

    async fn enqueue(&self, audio: Audio, audio_repository: &impl AudioRepository<Input = Input>) -> Result<()>;
}

impl BotVoice {
    pub(crate) async fn new(context: &Context, guild_id: GuildId, speaker: Speaker) -> Result<Self> {
        let client = songbird::get(context)
            .await
            .ok_or_else(|| anyhow::anyhow!("failed to get voice client"))?;

        let call = Self::inner_call(&client, guild_id);

        let channel_id = {
            call
                .lock()
                .await
                .current_channel()
                .map(|channel_id| ChannelId::from(channel_id.0))
        };

        let channel = match channel_id {
            Some(channel_id) => channel_id.to_channel(&context.http).await.map(|channel| channel.guild())?,
            None => None,
        };

        Ok(Self {
            client,
            guild_id,
            channel_id,
            channel,
            speaker,
        })
    }
}

impl BotVoiceProcessor for BotVoice {
    fn inner_call(client: &Songbird, guild_id: GuildId) -> Arc<Mutex<Call>> {
        client.get_or_insert(guild_id)
    }

    fn call(&self) -> Arc<Mutex<Call>> {
        Self::inner_call(&self.client, self.guild_id)
    }

    async fn enqueue(&self, audio: Audio, audio_repository: &impl AudioRepository<Input = Input>) -> Result<()> {
        let input = audio_repository
            .get(audio)
            .await
            .context("failed to get audio source")?;

        {
            self.call().lock().await.enqueue_input(input).await;
        }

        Ok(())
    }
}
