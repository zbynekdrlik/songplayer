//! The metadata chain's text-AI provider (#321: OpenRouter, the task's
//! model `ai_model_metadata`, blank = the newest Gemini).

use async_trait::async_trait;
use sp_core::ai_tasks::AiTask;
use sp_core::metadata::{MetadataSource, VideoMetadata};
use std::sync::Arc;

use super::{MetadataError, MetadataProvider};
use crate::ai::client::AiClient;

/// The model's `{song, artist}` answer (#321: typed, unknown fields skipped).
#[derive(serde::Deserialize)]
struct TitleAnswer {
    #[serde(default)]
    song: Option<String>,
    #[serde(default)]
    artist: Option<String>,
}

const SYSTEM: &str = "You extract song metadata from YouTube video titles. \
    Return ONLY a JSON object with these fields: \
    {\"song\": \"<song title>\", \"artist\": \"<artist name>\"}. \
    Clean the title: remove 'Official Video', 'Live', 'Lyrics', \
    'feat.', bracket content, etc. If the title is 'Artist - Song', \
    split accordingly. If uncertain, make your best guess.";

/// The metadata task's model on OpenRouter (#321).
const TASK: AiTask = AiTask::Metadata;

/// The text-AI metadata provider: the same `{song, artist}` question as
/// the Gemini provider, through the metadata task's OpenRouter model.
pub struct OpenRouterMetadataProvider {
    ai_client: Arc<AiClient>,
}

impl OpenRouterMetadataProvider {
    pub fn new(ai_client: Arc<AiClient>) -> Self {
        Self { ai_client }
    }
}

/// The model's answer, or why there is none.
fn metadata_of(answer: anyhow::Result<TitleAnswer>) -> Result<VideoMetadata, MetadataError> {
    let response = answer.map_err(|e| MetadataError::ApiError(format!("{e:#}")))?;
    let song = response
        .song
        .ok_or_else(|| MetadataError::InvalidResponse("missing 'song' field".into()))?;

    let artist = response
        .artist
        .ok_or_else(|| MetadataError::InvalidResponse("missing 'artist' field".into()))?;

    if song.is_empty() || artist.is_empty() {
        return Err(MetadataError::InvalidResponse(
            "empty song or artist".into(),
        ));
    }

    // Clean featuring from song title (same as Gemini provider)
    let song = super::parser::clean_song_title(&song);
    let artist = super::parser::shorten_artist(&artist);

    Ok(VideoMetadata {
        song,
        artist,
        source: MetadataSource::Gemini, // reuse existing enum variant
        gemini_failed: false,
    })
}

#[async_trait]
impl MetadataProvider for OpenRouterMetadataProvider {
    async fn extract(&self, _video_id: &str, title: &str) -> Result<VideoMetadata, MetadataError> {
        metadata_of(self.ai_client.chat_json_for(TASK, SYSTEM, title).await)
    }

    async fn check(&self, _video_id: &str, title: &str) -> Result<VideoMetadata, MetadataError> {
        metadata_of(self.ai_client.check_json_for(TASK, SYSTEM, title).await)
    }

    fn name(&self) -> &str {
        "openrouter"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn provider_name() {
        let client = Arc::new(crate::ai::test_support::ai_client_unused().await);
        let provider = OpenRouterMetadataProvider::new(client);
        assert_eq!(provider.name(), "openrouter");
    }

    #[test]
    fn an_answer_without_a_song_or_an_artist_is_none() {
        for (song, artist) in [("", "Artist"), ("Song", ""), ("", "")] {
            let answer = TitleAnswer {
                song: Some(song.into()),
                artist: Some(artist.into()),
            };
            let got = metadata_of(Ok(answer));
            assert!(
                matches!(got, Err(MetadataError::InvalidResponse(_))),
                "{song:?} {artist:?}: {got:?}"
            );
        }
    }

    /// #454: the check after a deploy names the video through the cheap call.
    #[tokio::test]
    async fn a_video_is_named_and_the_check_says_what_it_is_for() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
        let server = MockServer::start().await;
        let named = r#"{"song": "Stand On Your Promise (Live)", "artist": "The Emerging Sound"}"#;
        let body = serde_json::json!({"choices": [{"message": {"content": named}}]});
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        let client = crate::ai::test_support::ai_client_at(&server.uri()).await;
        let provider = OpenRouterMetadataProvider::new(Arc::new(client));
        for found in [
            provider.extract("id", "title").await.unwrap(),
            provider.check("id", "title").await.unwrap(),
        ] {
            assert_eq!(found.song, "Stand On Your Promise");
            assert_eq!(found.artist, "The Emerging Sound");
        }
        let sent = server.received_requests().await.unwrap();
        let of = |i: usize, word: &str| {
            String::from_utf8_lossy(&sent[i].body).contains(&format!(r#""user":"{word}""#))
        };
        assert!(of(0, "song_metadata") && of(1, "deploy_check"));
    }
}
