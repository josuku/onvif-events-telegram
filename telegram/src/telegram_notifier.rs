use anyhow::{bail, Context};
use app_core::{traits::notifier::Notifier, CameraId, ChatId, MessageId};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use repository::memory_repository::MemoryRepository;
use std::{path::Path, sync::Arc, time::Duration};
use teloxide::{
    payloads::{SendMessageSetters, SendPhotoSetters, SendVideoSetters},
    prelude::Requester,
    types::{InlineKeyboardButton, InlineKeyboardMarkup, InputFile, ReplyParameters},
    Bot,
};
use tracing::{debug, error};

const TELEGRAM_MAX_TEXT_UTF16: usize = 4096;

/// Splits a plain-text message into chunks whose UTF-16 length does not exceed `max_utf16_units`,
/// preferring newline and whitespace boundaries so long daily reports never hit Telegram's 4096 limit.
pub fn split_telegram_text(message: &str, max_utf16_units: usize) -> Vec<String> {
    if message.is_empty() || max_utf16_units == 0 {
        return Vec::new();
    }
    if message.encode_utf16().count() <= max_utf16_units {
        return vec![message.to_string()];
    }

    let mut chunks = Vec::new();
    let mut rest = message;

    while !rest.is_empty() {
        let mut units = 0usize;
        let mut split_idx = 0usize;
        let mut last_newline = None;
        let mut last_space = None;

        for (idx, ch) in rest.char_indices() {
            let ch_units = ch.len_utf16();
            if units + ch_units > max_utf16_units {
                break;
            }
            units += ch_units;
            let end = idx + ch.len_utf8();
            split_idx = end;
            if ch == '\n' {
                last_newline = Some(end);
            } else if ch.is_whitespace() {
                last_space = Some(end);
            }
        }

        if split_idx < rest.len() {
            if let Some(nl) = last_newline.filter(|&nl| nl > 0) {
                split_idx = nl;
            } else if let Some(sp) = last_space.filter(|&sp| sp > 0) {
                split_idx = sp;
            }
        }

        if split_idx == 0 {
            if let Some(ch) = rest.chars().next() {
                split_idx = ch.len_utf8();
            }
        }

        chunks.push(rest[..split_idx].to_string());
        rest = &rest[split_idx..];
    }

    chunks
}

#[derive(Clone)]
pub struct TelegramNotifier {
    client: Bot,
    repository: Arc<MemoryRepository>,
}

impl TelegramNotifier {
    pub fn new(bot_token: String, repository: Arc<MemoryRepository>) -> Self {
        Self {
            client: Bot::new(bot_token),
            repository,
        }
    }
}

#[async_trait]
impl Notifier for TelegramNotifier {
    async fn send_text_message(&self, message: String, chat_ids: Vec<ChatId>) {
        let _ = self.send_text_message_checked(message, chat_ids).await;
    }

    async fn send_text_message_checked(
        &self,
        message: String,
        chat_ids: Vec<ChatId>,
    ) -> anyhow::Result<()> {
        if chat_ids.is_empty() {
            return Ok(());
        }
        let chunks = split_telegram_text(&message, TELEGRAM_MAX_TEXT_UTF16);
        let mut delivered_count = 0usize;
        let mut last_err: Option<String> = None;

        for chat_id in &chat_ids {
            let mut chat_ok = true;
            for chunk in &chunks {
                if let Err(err) = self
                    .client
                    .send_message(teloxide::prelude::ChatId(*chat_id), chunk.clone())
                    .await
                {
                    error!(
                        "Failed sending Telegram text message to chat {}: {:?}",
                        chat_id, err
                    );
                    last_err = Some(format!("{err:?}"));
                    chat_ok = false;
                    break;
                }
            }
            if chat_ok {
                delivered_count += 1;
            }
        }

        if delivered_count == 0 {
            bail!(
                "failed delivering Telegram text message to all {} chat(s): {}",
                chat_ids.len(),
                last_err.unwrap_or_else(|| "unknown error".to_string())
            );
        }
        Ok(())
    }

    async fn send_picture_message(
        &self,
        message: &str,
        picture: Vec<u8>,
        chat_id: ChatId,
        camera_id: CameraId,
        time: &DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let file = InputFile::memory(picture.clone()).file_name("new_file.jpg");

        let go_to_recording = InlineKeyboardMarkup::new([[InlineKeyboardButton::callback(
            "📹 Get Recording",
            format!("recording|{}|{}", camera_id, time.to_rfc3339()),
        )]]);

        if let Err(err) = self
            .client
            .send_photo(teloxide::prelude::ChatId(chat_id), file)
            .caption(message)
            .reply_markup(go_to_recording)
            .await
        {
            bail!("cannot send picture to Telegram {:?}", err)
        }
        Ok(())
    }

    async fn send_text_with_picture_message(
        &self,
        message: String,
        picture: Vec<u8>,
        chat_ids: Vec<ChatId>,
        camera_id: CameraId,
        time: &DateTime<Utc>,
    ) {
        for chat_id in chat_ids {
            let last_notification_time = self
                .repository
                .get_last_notification_time(camera_id, chat_id)
                .await;
            let between_seconds = self.repository.get_config().await.between_seconds;

            if last_notification_time.is_none()
                || chrono::Utc::now().timestamp() - last_notification_time.unwrap().timestamp()
                    > between_seconds.try_into().unwrap()
            {
                if let Ok(()) = self
                    .send_picture_message(&message, picture.clone(), chat_id, camera_id, time)
                    .await
                {
                    self.repository
                        .update_last_notification_time(camera_id, chat_id)
                        .await;
                }
            } else {
                debug!(
                    "skipping notification of camera {} to chatId {}",
                    camera_id, chat_id
                );
            }
        }
    }

    async fn send_video_message(
        &self,
        video_path: &str,
        chat_id: ChatId,
        message_id: Option<MessageId>,
        caption: Option<&str>,
    ) -> anyhow::Result<()> {
        let bytes = tokio::fs::read(video_path)
            .await
            .with_context(|| format!("cannot read video file {video_path}"))?;

        let file_name = Path::new(video_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video.mp4")
            .to_string();

        let file = InputFile::memory(bytes).file_name(file_name);
        let chat_id = teloxide::prelude::ChatId(chat_id);

        let client = teloxide::net::default_reqwest_settings()
            .timeout(Duration::from_secs(300))
            .build()
            .unwrap();

        let bot_to_send_video = Bot::with_client(self.client.token(), client);

        let mut request = bot_to_send_video.send_video(chat_id, file);
        if let Some(message_id) = message_id {
            let message_id = teloxide::types::MessageId(message_id);
            request = request.reply_parameters(ReplyParameters::new(message_id));
        }
        if let Some(caption) = caption {
            request = request.caption(caption);
        }

        if let Err(err) = request.await {
            bail!("{:?}", err)
        }
        Ok(())
    }

    async fn send_text_message_with_buttons(
        &self,
        message: String,
        buttons: Vec<Vec<(String, String)>>,
        chat_id: ChatId,
    ) -> anyhow::Result<()> {
        let keyboard: Vec<Vec<InlineKeyboardButton>> = buttons
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|(text, callback_data)| {
                        InlineKeyboardButton::callback(text, callback_data)
                    })
                    .collect()
            })
            .collect();

        if let Err(err) = self
            .client
            .send_message(teloxide::prelude::ChatId(chat_id), message)
            .reply_markup(InlineKeyboardMarkup::new(keyboard))
            .await
        {
            bail!("cannot send message with buttons to Telegram: {:?}", err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_telegram_text_preserves_short_messages_and_splits_over_4096_utf16() {
        assert_eq!(split_telegram_text("hello", 4096), vec!["hello"]);

        let line = " - Camera 1-Front: 100 events (motion: 100; objects: person 50)\n";
        let long_report = line.repeat(100);
        assert!(long_report.encode_utf16().count() > TELEGRAM_MAX_TEXT_UTF16);

        let chunks = split_telegram_text(&long_report, TELEGRAM_MAX_TEXT_UTF16);
        assert!(chunks.len() >= 2);
        for chunk in &chunks {
            assert!(chunk.encode_utf16().count() <= TELEGRAM_MAX_TEXT_UTF16);
            assert!(chunk.ends_with('\n'));
        }
        assert_eq!(chunks.concat(), long_report);
    }

    #[test]
    fn split_telegram_text_handles_emoji_surrogate_pairs_at_boundary() {
        let emojis = "📹".repeat(2050); // 2 UTF-16 units each -> 4100 UTF-16 units
        let chunks = split_telegram_text(&emojis, TELEGRAM_MAX_TEXT_UTF16);
        assert_eq!(chunks.len(), 2);
        for chunk in &chunks {
            assert!(chunk.encode_utf16().count() <= TELEGRAM_MAX_TEXT_UTF16);
        }
        assert_eq!(chunks.concat(), emojis);
    }
}
