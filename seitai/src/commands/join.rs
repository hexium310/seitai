use anyhow::Result;
use chrono::Utc;
use database::{PgPool, voice_connection};
use hashbrown::HashMap;
use serenity::{
    all::{ChannelId, GuildId},
    builder::{CreateCommand, CreateEmbed, CreateInteractionResponseMessage},
    client::Context,
    model::{application::CommandInteraction, Colour},
};

use crate::utils::{self, get_guild, respond, to_expires_at}
;

pub(crate) async fn run(
    context: &Context,
    connections: &mut HashMap<GuildId, ChannelId>,
    interaction: &CommandInteraction,
    pool: &PgPool,
) -> Result<()>
{
    let guild = match get_guild(context, interaction) {
        Some(guild) => guild,
        None => {
            let message = CreateInteractionResponseMessage::new().embed(
                CreateEmbed::new()
                    .description("このコマンドは使えません。")
                    .colour(Colour::RED),
            );
            respond(context, interaction, &message).await?;
            return Ok(());
        },
    };
    let channel_id = guild
        .voice_states
        .get(&interaction.user.id)
        .and_then(|voice_state| voice_state.channel_id);

    let connect_to = match channel_id {
        Some(channel) => channel,
        None => {
            let message = CreateInteractionResponseMessage::new().embed(
                CreateEmbed::new()
                    .description("接続先のボイスチャンネルが見つかりません。")
                    .colour(Colour::RED),
            );
            respond(context, interaction, &message).await?;
            return Ok(());
        },
    };

    utils::join(context, guild.id, connect_to, interaction.channel_id, connections).await?;

    let now = Utc::now();

    voice_connection::create(
        pool,
        guild.id.into(),
        connect_to.into(),
        interaction.channel_id.into(),
        now,
        to_expires_at(now),
    ).await?;

    let message = CreateInteractionResponseMessage::new().embed(
        CreateEmbed::new()
            .description("ボイスチャンネルに接続しました。")
            .colour(Colour::FOOYOO),
    );
    respond(context, interaction, &message).await?;

    Ok(())
}

pub fn register() -> CreateCommand {
    CreateCommand::new("join").description("ボイスチャンネルに接続します。")
}
