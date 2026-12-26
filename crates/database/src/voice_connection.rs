use std::fmt::Debug;

use anyhow::Result;
use chrono::{DateTime, Utc};
use sea_query::{Expr, ExprTrait, Iden, OnConflict, PostgresQueryBuilder, Query};
use sea_query_sqlx::SqlxBinder;
use sqlx::{AssertSqlSafe, PgPool, FromRow};
use uuid::Uuid;

#[derive(Iden)]
pub(crate) enum DatabaseVoiceConnection {
    #[iden = "voice_connections"]
    Table,
    Id,
    GuildId,
    VoiceChannelId,
    TextChannelId,
    LastActiveAt,
    ExpiresAt,
    CreatedAt,
    UpdatedAt,
    IsExpired,
}

#[derive(Debug, Default, FromRow)]
pub(crate) struct  DatabaseVoiceConnectionRow {
    id: Uuid,
    guild_id: i64,
    voice_channel_id: i64,
    text_channel_id: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_active_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Default, FromRow)]
pub(crate) struct  DatabaseVoiceConnectionWithIsExpiredRow {
    id: Uuid,
    guild_id: i64,
    voice_channel_id: i64,
    text_channel_id: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_active_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    is_expired: Option<bool>,
}

#[derive(Debug, Default)]
pub struct VoiceConnection {
    pub id: Uuid,
    pub guild_id: u64,
    pub voice_channel_id: u64,
    pub text_channel_id: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_active_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub is_expired: Option<bool>,
}

impl From<DatabaseVoiceConnectionRow> for VoiceConnection {
    fn from(value: DatabaseVoiceConnectionRow) -> Self {
        Self {
            id: value.id,
            guild_id: value.guild_id as u64,
            voice_channel_id: value.voice_channel_id as u64,
            text_channel_id: value.text_channel_id as u64,
            created_at: value.created_at,
            updated_at: value.updated_at,
            last_active_at: value.last_active_at,
            expires_at: value.expires_at,
            is_expired: None,
        }
    }
}

impl From<DatabaseVoiceConnectionWithIsExpiredRow> for VoiceConnection {
    fn from(value: DatabaseVoiceConnectionWithIsExpiredRow) -> Self {
        Self {
            id: value.id,
            guild_id: value.guild_id as u64,
            voice_channel_id: value.voice_channel_id as u64,
            text_channel_id: value.text_channel_id as u64,
            created_at: value.created_at,
            updated_at: value.updated_at,
            last_active_at: value.last_active_at,
            expires_at: value.expires_at,
            is_expired: value.is_expired,
        }
    }
}

#[tracing::instrument(skip(pool))]
pub async fn create(
    pool: &PgPool,
    guild_id: u64,
    voice_channel_id: u64,
    text_channel_id: u64,
    last_active_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<VoiceConnection> {
    let mut tx = pool.begin().await?;

    let (sql, values) = Query::insert()
        .into_table(DatabaseVoiceConnection::Table)
        .columns([
            DatabaseVoiceConnection::GuildId,
            DatabaseVoiceConnection::VoiceChannelId,
            DatabaseVoiceConnection::TextChannelId,
            DatabaseVoiceConnection::LastActiveAt,
            DatabaseVoiceConnection::ExpiresAt,
            DatabaseVoiceConnection::UpdatedAt,
        ])
        .values_panic([
            guild_id.into(),
            voice_channel_id.into(),
            text_channel_id.into(),
            last_active_at.into(),
            expires_at.into(),
            Expr::current_timestamp(),
        ])
        .on_conflict(
            OnConflict::column(DatabaseVoiceConnection::GuildId)
                .update_columns([
                    DatabaseVoiceConnection::VoiceChannelId,
                    DatabaseVoiceConnection::TextChannelId,
                    DatabaseVoiceConnection::LastActiveAt,
                    DatabaseVoiceConnection::ExpiresAt,
                    DatabaseVoiceConnection::UpdatedAt,
                ])
                .to_owned(),
        )
        .returning(
            Query::returning()
                .columns([
                    DatabaseVoiceConnection::Id,
                    DatabaseVoiceConnection::GuildId,
                    DatabaseVoiceConnection::VoiceChannelId,
                    DatabaseVoiceConnection::TextChannelId,
                    DatabaseVoiceConnection::LastActiveAt,
                    DatabaseVoiceConnection::ExpiresAt,
                    DatabaseVoiceConnection::CreatedAt,
                    DatabaseVoiceConnection::UpdatedAt,
                ]),
        )
        .build_sqlx(PostgresQueryBuilder);

    let voice_connection = match sqlx::query_as_with::<_, DatabaseVoiceConnectionRow, _>(AssertSqlSafe(sql.as_str()), values)
        .fetch_one(&mut *tx)
        .await
    {
        Ok(row) => row.into(),
        Err(err) => {
            tracing::error!("failed to insert record to voice_connection\nError: {err:?}");
            return Err(err.into())
        },
    };

    tx.commit().await?;

    Ok(voice_connection)
}

#[tracing::instrument(skip(pool))]
pub async fn update(
    pool: &PgPool,
    guild_id: u64,
    last_active_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<VoiceConnection> {
    let mut tx = pool.begin().await?;

    let (sql, values) = Query::update()
        .table(DatabaseVoiceConnection::Table)
        .values([
            (DatabaseVoiceConnection::GuildId, guild_id.into()),
            (DatabaseVoiceConnection::LastActiveAt, last_active_at.into()),
            (DatabaseVoiceConnection::ExpiresAt, expires_at.into()),
            (DatabaseVoiceConnection::UpdatedAt, Expr::current_timestamp()),
        ])
        .and_where(Expr::col(DatabaseVoiceConnection::GuildId).eq(guild_id))
        .returning(
            Query::returning()
                .columns([
                    DatabaseVoiceConnection::Id,
                    DatabaseVoiceConnection::GuildId,
                    DatabaseVoiceConnection::VoiceChannelId,
                    DatabaseVoiceConnection::TextChannelId,
                    DatabaseVoiceConnection::LastActiveAt,
                    DatabaseVoiceConnection::ExpiresAt,
                    DatabaseVoiceConnection::CreatedAt,
                    DatabaseVoiceConnection::UpdatedAt,
                ]),
        )
        .build_sqlx(PostgresQueryBuilder);

    let voice_connection = match sqlx::query_as_with::<_, DatabaseVoiceConnectionRow, _>(AssertSqlSafe(sql.as_str()), values)
        .fetch_one(&mut *tx)
        .await
    {
        Ok(row) => row.into(),
        Err(err) => {
            tracing::error!("failed to insert record to voice_connection\nError: {err:?}");
            return Err(err.into())
        },
    };

    tx.commit().await?;

    Ok(voice_connection)
}

#[tracing::instrument(skip(pool))]
pub async fn fetch_by_guild_id(pool: &PgPool, guild_id: u64) -> Result<VoiceConnection> {
    let mut tx = pool.begin().await?;

    let (sql, values) = Query::select()
        .from(DatabaseVoiceConnection::Table)
        .columns([
            DatabaseVoiceConnection::Id,
            DatabaseVoiceConnection::GuildId,
            DatabaseVoiceConnection::VoiceChannelId,
            DatabaseVoiceConnection::TextChannelId,
            DatabaseVoiceConnection::LastActiveAt,
            DatabaseVoiceConnection::ExpiresAt,
            DatabaseVoiceConnection::CreatedAt,
            DatabaseVoiceConnection::UpdatedAt,
        ])
        .and_where(Expr::col(DatabaseVoiceConnection::GuildId).eq(Expr::val(guild_id)))
        .build_sqlx(PostgresQueryBuilder);

    let voice_connections = match sqlx::query_as_with::<_, DatabaseVoiceConnectionRow, _>(AssertSqlSafe(sql.as_str()), values)
        .fetch_one(&mut *tx)
        .await
    {

        Ok(row) => row.into(),
        Err(err) => {
            tracing::error!("failed to get voice_connection\nError: {err:?}");
            return Err(err.into());
        },
    };

    tx.commit().await?;

    Ok(voice_connections)
}

#[tracing::instrument(skip(pool))]
pub async fn fetch_all(pool: &PgPool, now: Option<DateTime<Utc>>) -> Result<Vec<VoiceConnection>> {
    let mut tx = pool.begin().await?;

    let now = now.map(Expr::val).unwrap_or_else(Expr::current_timestamp);

    let (sql, values) = Query::select()
        .from(DatabaseVoiceConnection::Table)
        .columns([
            DatabaseVoiceConnection::Id,
            DatabaseVoiceConnection::GuildId,
            DatabaseVoiceConnection::VoiceChannelId,
            DatabaseVoiceConnection::TextChannelId,
            DatabaseVoiceConnection::LastActiveAt,
            DatabaseVoiceConnection::ExpiresAt,
            DatabaseVoiceConnection::CreatedAt,
            DatabaseVoiceConnection::UpdatedAt,
        ])
        .expr_as(Expr::col(DatabaseVoiceConnection::ExpiresAt).lte(now), DatabaseVoiceConnection::IsExpired)
        .build_sqlx(PostgresQueryBuilder);

    let voice_connections = match sqlx::query_as_with::<_, DatabaseVoiceConnectionWithIsExpiredRow, _>(AssertSqlSafe(sql.as_str()), values)
        .fetch_all(&mut *tx)
        .await
    {

        Ok(rows) => rows.into_iter().map(Into::into).collect(),
        Err(err) => {
            tracing::error!("failed to get voice_connection\nError: {err:?}");
            return Err(err.into());
        },
    };

    tx.commit().await?;

    Ok(voice_connections)
}

#[tracing::instrument(skip(pool))]
pub async fn delete_by_guild_ids<T>(pool: &PgPool, guild_ids: T) -> Result<Vec<VoiceConnection>>
where
    T: IntoIterator<Item = u64> + Debug + Send + Sync + 'static,
{
    let mut tx = pool.begin().await?;

    let (sql, values) = Query::delete()
        .from_table(DatabaseVoiceConnection::Table)
        .and_where(Expr::col(DatabaseVoiceConnection::GuildId).is_in(guild_ids.into_iter()))
        .returning(
            Query::returning()
                .columns([
                    DatabaseVoiceConnection::Id,
                    DatabaseVoiceConnection::GuildId,
                    DatabaseVoiceConnection::VoiceChannelId,
                    DatabaseVoiceConnection::TextChannelId,
                    DatabaseVoiceConnection::LastActiveAt,
                    DatabaseVoiceConnection::ExpiresAt,
                    DatabaseVoiceConnection::CreatedAt,
                    DatabaseVoiceConnection::UpdatedAt,
                ]),
        )
        .build_sqlx(PostgresQueryBuilder);

    let voice_connections = match sqlx::query_as_with::<_, DatabaseVoiceConnectionRow, _>(AssertSqlSafe(sql.as_str()), values)
        .fetch_all(&mut *tx)
        .await
    {

        Ok(rows) => rows.into_iter().map(Into::into).collect(),
        Err(err) => {
            tracing::error!("failed to get voice_connection\nError: {err:?}");
            return Err(err.into());
        },
    };

    tx.commit().await?;

    Ok(voice_connections)
}

#[tracing::instrument(skip(pool))]
pub async fn delete_all(pool: &PgPool) -> Result<Vec<VoiceConnection>> {
    let mut tx = pool.begin().await?;

    let (sql, values) = Query::delete()
        .from_table(DatabaseVoiceConnection::Table)
        .returning(
            Query::returning()
                .columns([
                    DatabaseVoiceConnection::Id,
                    DatabaseVoiceConnection::GuildId,
                    DatabaseVoiceConnection::VoiceChannelId,
                    DatabaseVoiceConnection::TextChannelId,
                    DatabaseVoiceConnection::LastActiveAt,
                    DatabaseVoiceConnection::ExpiresAt,
                    DatabaseVoiceConnection::CreatedAt,
                    DatabaseVoiceConnection::UpdatedAt,
                ]),
        )
        .build_sqlx(PostgresQueryBuilder);

    let voice_connections = match sqlx::query_as_with::<_, DatabaseVoiceConnectionRow, _>(AssertSqlSafe(sql.as_str()), values)
        .fetch_all(&mut *tx)
        .await
    {

        Ok(rows) => rows.into_iter().map(Into::into).collect(),
        Err(err) => {
            tracing::error!("failed to get voice_connection\nError: {err:?}");
            return Err(err.into());
        },
    };

    tx.commit().await?;

    Ok(voice_connections)
}
