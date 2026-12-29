use std::str::FromStr;

use anyhow::{Context as _, Result};
use database::PgPool;
use ordered_float::NotNan;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) struct Speaker {
    pub(crate) uuid: Option<Uuid>,
    pub(crate) speaker: String,
    pub(crate) speed: NotNan<f32>,
}

impl Speaker {
    pub(crate) async fn new(pool: &PgPool, id: i64) -> Result<Self> {
        let speaker = match database::user::fetch_with_speaker_by_ids(pool, &[id])
            .await
            .context("failed to fetch speakers")?
            .first()
        {
            Some(user_speaker) => {
                let speed = user_speaker.speed.map(NotNan::new).transpose()?;

                Self {
                    uuid: None,
                    speaker: user_speaker.speaker_id.to_string(),
                    speed: speed.unwrap_or(Self::default().speed),
                }
            },
            None => Self::default(),
        };

        Ok(speaker)
    }
}

// ずんだもん ノーマル
impl Default for Speaker {
    fn default() -> Self {
        Self {
            uuid: Some(Uuid::from_str("388f246b-8c41-4ac1-8e2d-5d79f3ff56d9").expect("failed to parse ずんだもん uuid")),
            speaker: "1".to_string(),
            speed: NotNan::new(1.2f32).expect("1.2f32 should be NotNan"),
        }
    }
}
