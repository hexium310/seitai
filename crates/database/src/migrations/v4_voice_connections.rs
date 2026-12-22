use futures::future::BoxFuture;
use sea_query::{ColumnDef, Expr, ExprTrait, PgFunc, PostgresQueryBuilder, Table};
use sqlx::{AssertSqlSafe, PgConnection, Postgres};
use sqlx_migrator::{operation::Operation, vec_box};

use crate::{migrations::v3_soundstickers_index_fix, voice_connection::DatabaseVoiceConnection};

pub struct CreateTableOperation;

pub(crate) struct V4Migration;

impl Operation<Postgres> for CreateTableOperation {
    fn up<'a, 'b, 'async_trait>(&'a self, connection: &'b mut PgConnection) -> BoxFuture<'async_trait, Result<(), sqlx_migrator::error::Error>>
    where
        Self: 'async_trait,
        'a: 'async_trait,
        'b: 'async_trait,
    {
        Box::pin(async {
            let sql = Table::create()
                .if_not_exists()
                .table(DatabaseVoiceConnection::Table)
                .col(ColumnDef::new(DatabaseVoiceConnection::Id).uuid().default(PgFunc::gen_random_uuid()).primary_key())
                .col(ColumnDef::new(DatabaseVoiceConnection::GuildId).big_integer().check(Expr::col(DatabaseVoiceConnection::GuildId).gt(0)).not_null().unique_key())
                .col(ColumnDef::new(DatabaseVoiceConnection::VoiceChannelId).big_integer().check(Expr::col(DatabaseVoiceConnection::VoiceChannelId).gt(0)).not_null())
                .col(ColumnDef::new(DatabaseVoiceConnection::TextChannelId).big_integer().check(Expr::col(DatabaseVoiceConnection::TextChannelId).gt(0)).not_null())
                .col(ColumnDef::new(DatabaseVoiceConnection::LastConnectedAt).timestamp_with_time_zone().not_null().default(Expr::current_timestamp()))
                .col(
                    ColumnDef::new(DatabaseVoiceConnection::ExpiresAt)
                        .timestamp_with_time_zone()
                        .not_null()
                        .default(Expr::current_timestamp().add(Expr::value("2 hours").cast_as("interval")))
                )
                .col(ColumnDef::new(DatabaseVoiceConnection::CreatedAt).timestamp_with_time_zone().not_null().default(Expr::current_timestamp()))
                .col(ColumnDef::new(DatabaseVoiceConnection::UpdatedAt).timestamp_with_time_zone().not_null().default(Expr::current_timestamp()))
                .build(PostgresQueryBuilder);

            sqlx::query(AssertSqlSafe(sql.as_str())).execute(&mut *connection).await?;

            Ok(())
        })
    }

    fn down<'a, 'b, 'async_trait>(&'a self, connection: &'b mut PgConnection) -> BoxFuture<'async_trait, Result<(), sqlx_migrator::error::Error>>
    where
        Self: 'async_trait,
        'a: 'async_trait,
        'b: 'async_trait,
    {
        Box::pin(async {
            let sql = Table::drop()
                .table(DatabaseVoiceConnection::Table)
                .build(PostgresQueryBuilder);

            sqlx::query(AssertSqlSafe(sql.as_str())).execute(&mut *connection).await?;

            Ok(())
        })
    }
}

sqlx_migrator::migration!(
    sqlx::Postgres,
    V4Migration,
    "seitai",
    "create voice_connection",
    vec_box![
        v3_soundstickers_index_fix::V3Migration,
    ],
    vec_box![
        CreateTableOperation,
    ]
);
