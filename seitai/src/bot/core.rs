use anyhow::{Context as _, Result};
use serenity::all::{Context, UserId};

pub(crate) trait BotCore {
    async fn id(context: &Context) -> Result<UserId> {
        Ok(context.http.get_current_user().await.context("failed to get bot user")?.id)
    }
}
