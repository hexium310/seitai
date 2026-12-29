use std::{borrow::Cow, error::Error, time::Duration};

use anyhow::{Context as _, Result, bail};
use chrono::Utc;
use database::voice_connection;
use enumflags2::{BitFlag, BitFlags};
use futures::{StreamExt, TryFutureExt, future, stream};
use hashbrown::{HashMap, HashSet};
use http_body_util::{BodyExt, Empty};
use hyper::{
    Request,
    StatusCode,
    body::{Body, Buf, Bytes},
};
use hyper_util::rt::TokioIo;
use regex_lite::{Captures, Regex};
use serde::{Deserialize, de::DeserializeOwned};
use serenity::all::{ChannelId, Context, GuildId, Message};
use songbird::input::Input;
use soundboard::sound::SoundId;
use tokio::net::TcpStream;
use url::Url;
use voicevox::dictionary::response::GetUserDictResult;

use crate::{
    audio::{Audio, AudioRepository, cache::PredefinedUtterance},
    bot::{
        core::BotCore,
        voice::{BotVoice, BotVoiceProcessor},
    },
    character_converter,
    event_handler::{
        Handler,
        disposition::{EventDisposition, HandledEvent},
    },
    regex,
    user_speaker::Speaker,
    utils,
};

struct MessageHandler<'a, Repository> {
    event_handler: &'a Handler<Repository>,
    context: &'a Context,
    message: &'a Message,
    observer: MessageObserver,
}

struct MessageObserver {
    guild_id: GuildId,
    channel_id: ChannelId,
    voice: BotVoice,
}

struct MessageDisposer<'a, Repository> {
    event_handler: &'a Handler<Repository>,
    context: &'a Context,
    message: &'a Message,
    observer: &'a MessageObserver,
}

#[derive(Deserialize)]
pub(crate) struct Arpabet {
    word: String,
    pronunciation: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct Katakana {
    pronunciation: String,
}

enum Replacement {
    General(&'static Regex, &'static str),
    Katakana(&'static Regex),
}

#[enumflags2::bitflags]
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq)]
enum MessageEventType {
    Text = 1 << 0,
    Sticker = 1 << 1,
    Attachment = 1 << 2,
}

impl<'a, Repository> MessageHandler<'a, Repository>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    async fn new(event_handler: &'a Handler<Repository>, context: &'a Context, message: &'a Message) -> Result<Self> {
        let observer = MessageObserver::new(event_handler, context, message).await?;

        Ok(Self {
            event_handler,
            context,
            message,
            observer,
        })
    }

    async fn handle_sticker(&self) -> Result<()> {
        let channel_id = self
            .observer
            .voice
            .channel_id
            .expect("channel_id should exists because its exsistence is checked in dispose()");
        let sticker_ids = self.message.sticker_items.clone().into_iter().map(|v| v.id.get());
        let soundstickers = database::soundsticker::fetch_by_ids(&self.event_handler.database, sticker_ids.clone())
            .await
            .with_context(|| {
                format!(
                    "failed to fetch soundstickers by ids {:?}",
                    sticker_ids.collect::<Vec<_>>()
                )
            })?;

        for soundsticker in soundstickers {
            let sound_id = SoundId::new(soundsticker.sound_id);
            let sound_guild_id = soundsticker.sound_guild_id.map(GuildId::new);

            let mut last_sent = self.event_handler.time_keeper.lock().await;
            // guild_id in params of last_sent is where bot sent sound, not where sound is registered.
            let key = (self.observer.guild_id, sound_id);
            if !last_sent.elapsed(&key, Duration::from_secs(10)) {
                last_sent.record(key);
                continue;
            }

            sound_id
                .send(&self.context.http, channel_id, sound_guild_id)
                .await
                .with_context(|| format!("failed to send soundboard sound {sound_id:?}"))?;
            last_sent.record(key);
        }

        Ok(())
    }

    async fn handle_text(&self) -> Result<()> {
        let voicevox = utils::get_voicevox(self.context)
            .await
            .context("failed to get voicevox client for /dictionary command")
            .unwrap();
        let dictionary = &voicevox.lock().await.dictionary;
        let dictionary_words = dictionary
            .list()
            .await
            .map(|GetUserDictResult::Ok(list)| {
                list.values()
                    .map(|item| character_converter::to_half_width(&item.surface).into_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let message = replace_message(
            self.context,
            self.message,
            &self.event_handler.kanatrans_host,
            self.event_handler.kanatrans_port,
            &dictionary_words,
        )
            .await;
        let lines = message
            .lines()
            .filter_map(|v| {
                let text = v.trim();
                (!text.is_empty()).then_some(text)
            });

        for text in lines {
            let audio = Audio {
                text: text.to_string(),
                speaker: self.observer.voice.speaker.speaker.clone(),
                speed: self.observer.voice.speaker.speed,
            };

            self.observer.voice.enqueue(audio, &self.event_handler.audio_repository).await?;

            let now = Utc::now();
            voice_connection::update(
                &self.event_handler.database,
                self.observer.guild_id.into(),
                now,
                utils::to_expires_at(now),
            )
                .await?;
        }

        Ok(())
    }

    async fn handle_attachment(&self) -> Result<()> {
        let audio = Audio {
            text: PredefinedUtterance::Attachment.as_ref().to_string(),
            speaker: self.observer.voice.speaker.speaker.clone(),
            speed: self.observer.voice.speaker.speed,
        };

        self.observer.voice.enqueue(audio, &self.event_handler.audio_repository).await?;

        Ok(())
    }

    async fn handle(&self) -> Result<()> {
        let disposer = MessageDisposer::new(
            self.event_handler,
            self.context,
            self.message,
            &self.observer,
        ).await?;

        match disposer.dispose().await {
            EventDisposition::Ignore => (),
            EventDisposition::Handle(event_type) => {
                if event_type.contains(MessageEventType::Sticker) {
                    self.handle_sticker().await?;
                }

                if event_type.contains(MessageEventType::Text) {
                    self.handle_text().await?;
                }

                if event_type.contains(MessageEventType::Attachment) {
                    self.handle_attachment().await?;
                }
            },
        };

        Ok(())
    }
}

impl MessageObserver {
    async fn new<Repository>(event_handler: &Handler<Repository>, context: &Context, message: &Message) -> Result<Self> {
        let guild_id = message.guild_id.ok_or(anyhow::anyhow!("bot is not in a guild"))?;
        let channel_id = message.channel_id;
        let speaker = Speaker::new(&event_handler.database, message.author.id.into()).await?;
        let voice = BotVoice::new(context, guild_id, speaker).await?;

        Ok(Self {
            guild_id,
            channel_id,
            voice,
        })
    }
}

impl BotCore for MessageObserver {}

impl<'a, Repository> MessageDisposer<'a, Repository>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    async fn new(
        event_handler: &'a Handler<Repository>,
        context: &'a Context,
        message: &'a Message,
        observer: &'a MessageObserver,
    ) -> Result<Self> {
        Ok(Self {
            event_handler,
            context,
            message,
            observer,
        })
    }

    fn is_authored_by_bot(&self) -> bool {
        self.message.author.bot
    }

    async fn has_current_connection(&self) -> bool {
        self.observer.voice.call().lock().await.current_connection().is_some()
    }

    async fn is_bot_in_suitable_voice_channel_and_observeing_text_channel(&self) -> bool {
        let stored_connection = voice_connection::fetch_by_guild_id(&self.event_handler.database, self.observer.guild_id.into()).await;
        let stored_connection = match stored_connection {
            Ok(connection) => connection,
            Err(err) => {
                tracing::error!(
                    guild = self.observer.guild_id.get(),
                    err = ?err,
                    "faield to fetch voice_connection"
                );
                return false;
            },
        };
        let stored_voice_channel_id_bot_is_in = stored_connection.voice_channel_id;
        let stored_text_channel_id_bot_observes = stored_connection.text_channel_id;

        let is_bot_connected = self.observer.voice.channel_id.is_some_and(|channel_id| channel_id == stored_voice_channel_id_bot_is_in);
        let is_bot_observing = stored_text_channel_id_bot_observes == self.observer.channel_id.get();

        is_bot_connected && is_bot_observing
    }

    fn is_authored_by_voice_channel_member(&self) -> bool {
        self
            .observer
            .voice
            .channel
            .as_ref()
            .is_some_and(|channel| match channel.members(&self.context.cache) {
                Ok(members) => members.into_iter().any(|member| member.user == self.message.author),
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

    async fn ignore(&self) -> Option<EventDisposition<BitFlags<MessageEventType>>> {
        if self.is_authored_by_bot()
            || !self.has_current_connection().await
            || !self.is_bot_in_suitable_voice_channel_and_observeing_text_channel().await
            || !self.is_authored_by_voice_channel_member()
        {
            Some(EventDisposition::Ignore)
        } else {
            None
        }
    }

    async fn dispose(&self) -> EventDisposition<BitFlags<MessageEventType>> {
        match self.ignore().await {
            Some(ignore) => ignore,
            None => {
                let mut event_type = MessageEventType::empty();

                if !self.message.content.is_empty() {
                    event_type.insert(MessageEventType::Text);
                }

                if !self.message.sticker_items.is_empty() {
                    event_type.insert(MessageEventType::Sticker);
                }

                if !self.message.attachments.is_empty() {
                    event_type.insert(MessageEventType::Attachment);
                }

                EventDisposition::Handle(event_type)
            },
        }
    }

}

impl HandledEvent for BitFlags<MessageEventType> {}

pub(crate) async fn handle<Repository>(
    event_handler: &Handler<Repository>,
    context: &Context,
    message: &Message,
) -> Result<()>
where
    Repository: AudioRepository<Input = Input> + Send + Sync,
{
    let handler = MessageHandler::new(event_handler, context, message).await?;
    handler.handle().await
}

async fn replace_message<'a>(
    context: &Context,
    message: &'a Message,
    kanatrans_host: &str,
    kanatrans_port: u16,
    dictionary_words: &[String],
) -> Cow<'a, str> {
    let Some(guild_id) = message.guild_id else {
        return Cow::Borrowed(&message.content);
    };

    let replacements = [
        Replacement::General(&regex::CODE, "\nコード省略\n"),
        Replacement::General(&regex::URL, "\nURL\n"),
        Replacement::General(&regex::WW, "$1ワラワラ$2"),
        Replacement::General(&regex::W, "$1ワラ$2"),
        Replacement::General(&regex::IDEOGRAPHIC_FULL_STOP, "。\n"),
        Replacement::General(&regex::EMOJI, ":$1:"),
        Replacement::Katakana(&regex::WORD),
    ];

    let text = utils::normalize(context, &guild_id, &message.mentions, &message.content);
    stream::iter(replacements)
        .fold(text, |accumulator, replacement| async move {
            match replacement {
                Replacement::General(regex, replacer) => match regex.replace_all(&accumulator, replacer) {
                    Cow::Borrowed(borrowed) if borrowed.len() == accumulator.len() => accumulator,
                    Cow::Borrowed(borrowed) => Cow::Owned(borrowed.to_owned()),
                    Cow::Owned(owned) => Cow::Owned(owned),
                },
                Replacement::Katakana(regex) => {
                    let accumulator = &accumulator;

                    let conversion_map = stream::iter(
                        regex
                            .find_iter(accumulator)
                            .map(|word| word.as_str())
                            .collect::<HashSet<_>>(),
                    )
                    .map(|word| async move {
                        if word.chars().all(char::is_uppercase)
                            || dictionary_words.iter().any(|dictionary_word| dictionary_word == word)
                        {
                            return None;
                        }

                        match get_arpabet(kanatrans_host, kanatrans_port, word)
                            .and_then(async |arpabet| {
                                get_katakana(
                                    kanatrans_host,
                                    kanatrans_port,
                                    Some(&arpabet.word),
                                    &arpabet.pronunciation,
                                )
                                .await
                            })
                            .await
                        {
                            Ok(katakana) => Some((word, katakana.pronunciation)),
                            Err(err) => {
                                tracing::error!("failed to get katakana\nError: {err:?}");
                                None
                            },
                        }
                    })
                    .collect::<Vec<_>>()
                    .await;

                    let conversion_map = future::join_all(conversion_map)
                        .await
                        .into_iter()
                        .flatten()
                        .collect::<HashMap<_, _>>();

                    if conversion_map.is_empty() {
                        return accumulator.clone();
                    }

                    let replaced = regex.replace_all(accumulator, |captures: &Captures| {
                        let word = &captures[0];
                        match conversion_map.get(word) {
                            Some(pronunciation) => pronunciation.to_owned(),
                            None => word.to_owned(),
                        }
                    });

                    match replaced {
                        Cow::Borrowed(borrowed) if borrowed.len() == accumulator.len() => accumulator.clone(),
                        Cow::Borrowed(borrowed) => Cow::Owned(borrowed.to_owned()),
                        Cow::Owned(owned) => Cow::Owned(owned),
                    }
                },
            }
        })
        .await
}

async fn request<RequestBody, Response>(url: Url, request: Request<RequestBody>) -> Result<(StatusCode, Response)>
where
    RequestBody: Body + Send + Unpin + 'static,
    RequestBody::Data: Send,
    RequestBody::Error: Into<Box<dyn Error + Send + Sync>>,
    Response: DeserializeOwned,
{
    let address = url.socket_addrs(|| None)?;
    let stream = TcpStream::connect(&*address).await?;
    let io = TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await?;

    tokio::task::spawn(async move {
        if let Err(error) = connection.await {
            tracing::error!("connection failed\nError: {error:?}");
        }
    });

    let response = sender.send_request(request).await?;
    let status = response.status();
    let body = response.collect().await?.aggregate();
    let json = serde_json::from_reader(body.reader())?;

    Ok((status, json))
}

async fn get_arpabet(host: &str, port: u16, word: &str) -> Result<Arpabet> {
    let url = Url::parse(&format!("http://{host}:{port}/arpabet/{word}"))?;
    let req = Request::get(url.path())
        .header(hyper::header::HOST, url.authority())
        .body(Empty::<Bytes>::new())
        .with_context(|| format!("failed to request with GET {url}"))?;
    let (status, arpabet) = request(url, req).await?;

    match status {
        StatusCode::OK => Ok(arpabet),
        StatusCode::UNPROCESSABLE_ENTITY => bail!("cannot convert {word} to ARPAbet"),
        code => bail!("received unexpected {code} from GET /arpabet/{word}"),
    }
}

async fn get_katakana(host: &str, port: u16, word: Option<&str>, pronunciation: &[String]) -> Result<Katakana> {
    let pronunciation = pronunciation.join(" ");
    let mut params = HashMap::new();
    params.insert("pronunciation", pronunciation.as_str());
    if let Some(word) = word {
        params.insert("word", word);
    }
    let url = Url::parse_with_params(&format!("http://{host}:{port}/katakana"), params)?;
    let uri = format!("{}?{}", url.path(), url.query().unwrap_or_default());
    let req = Request::get(uri)
        .header(hyper::header::HOST, url.authority())
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(Empty::<Bytes>::new())
        .with_context(|| format!("failed to request with GET {url}"))?;
    let (status, katakana) = request(url.clone(), req).await?;

    match status {
        StatusCode::OK => Ok(katakana),
        code => bail!(
            "received unexpected {code} from GET /katakana with {}",
            url.query().unwrap_or_default()
        ),
    }
}
