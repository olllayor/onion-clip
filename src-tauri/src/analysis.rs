//! LLM analysis stage: turns word-level timings into clip suggestions via the
//! OpenAI API.
//!
//! The API key never comes from the frontend — it is read directly from the
//! macOS Keychain (`crate::secrets`) inside `analyze_clips`, so it cannot be
//! exfiltrated by injected webview script and is never logged.

use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tauri::{command, AppHandle, State};

use crate::events::{self, Stage};
use crate::jobs::{JobGuard, JobRegistry};
use crate::transcription::WordTiming;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TimestampedBlock {
    pub start: f32,
    pub end: f32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ClipSuggestion {
    pub start_time: f32,
    pub end_time: f32,
    pub virality_score: f32,
    pub reason: String,
    pub tags: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct OpenAIResponseFormat {
    #[serde(rename = "type")]
    format_type: String,
}

#[derive(Serialize, Deserialize)]
struct OpenAIMessage {
    role: String,
    content: String,
}

#[derive(Serialize, Deserialize)]
struct OpenAIRequest {
    model: String,
    messages: Vec<OpenAIMessage>,
    response_format: OpenAIResponseFormat,
}

#[derive(Serialize, Deserialize)]
struct OpenAIChoiceMessage {
    content: String,
}

#[derive(Serialize, Deserialize)]
struct OpenAIChoice {
    message: OpenAIChoiceMessage,
}

#[derive(Serialize, Deserialize)]
struct OpenAIResponse {
    choices: Vec<OpenAIChoice>,
}

/// Convert word-level timings to ~30-second timestamped blocks
pub fn convert_to_blocks(words: Vec<WordTiming>) -> Vec<TimestampedBlock> {
    const BLOCK_DURATION: f32 = 30.0; // seconds
    let mut blocks = Vec::new();

    if words.is_empty() {
        return blocks;
    }

    let mut current_start = words[0].start;
    let mut current_text = String::new();

    for word in &words {
        // Start a new block if we've exceeded the duration
        if word.start - current_start >= BLOCK_DURATION {
            blocks.push(TimestampedBlock {
                start: current_start,
                end: word.start,
                text: current_text.trim().to_string(),
            });

            current_start = word.start;
            current_text = String::new();
        }

        current_text.push_str(&word.word);
        current_text.push(' ');
    }

    // Add the final block
    if !current_text.trim().is_empty() {
        if let Some(last_word) = words.last() {
            blocks.push(TimestampedBlock {
                start: current_start,
                end: last_word.end,
                text: current_text.trim().to_string(),
            });
        }
    }

    blocks
}

/// Rough token estimate (~4 characters/token for English text) used only to
/// size prompt chunks; it does not need to be exact.
fn estimate_tokens(text: &str) -> usize {
    text.len() / 4
}

/// Budget for the transcript portion of a single prompt. Leaves headroom
/// under common context windows for the system instructions, the model's
/// response, and multiple suggestions.
const MAX_PROMPT_TOKENS: usize = 6_000;

/// A 3-hour podcast transcript concatenated into a single prompt would either
/// blow the model's context window or make an extremely expensive call. Split
/// the transcript into chunks that each fit a sane prompt budget and analyze
/// them independently, merging the suggestions afterwards. Every chunk always
/// gets at least one block (even if that single block alone exceeds the
/// budget), so this can never loop forever or produce an empty chunk.
fn chunk_blocks(blocks: Vec<TimestampedBlock>, max_prompt_tokens: usize) -> Vec<Vec<TimestampedBlock>> {
    let mut chunks: Vec<Vec<TimestampedBlock>> = Vec::new();
    let mut current: Vec<TimestampedBlock> = Vec::new();
    let mut current_tokens = 0usize;

    for block in blocks {
        let block_tokens = estimate_tokens(&block.text) + 8; // small overhead for the timestamp header
        if !current.is_empty() && current_tokens + block_tokens > max_prompt_tokens {
            chunks.push(std::mem::take(&mut current));
            current_tokens = 0;
        }
        current_tokens += block_tokens;
        current.push(block);
    }

    if !current.is_empty() {
        chunks.push(current);
    }

    chunks
}

/// Format blocks into an LLM prompt
fn build_prompt(blocks: &[TimestampedBlock]) -> String {
    let mut prompt = String::from(
        "You are a viral video editor AI. Analyze this video transcript and identify 3-5 short clips (30-90 seconds) \
        that would perform best on social media platforms like TikTok, Instagram Reels, and YouTube Shorts.\n\n\
        Consider:\n\
        - Strong hooks or unexpected moments\n\
        - Emotional peaks (humor, inspiration, surprise)\n\
        - Self-contained stories or insights\n\
        - Quotable or shareable content\n\n\
        Transcript with timestamps:\n\n"
    );

    for block in blocks {
        prompt.push_str(&format!(
            "[{:.1}s - {:.1}s]: {}\n\n",
            block.start, block.end, block.text
        ));
    }

    prompt.push_str(
        "\nReturn ONLY a JSON object with a 'suggestions' key containing an array of 3-5 clip suggestions. \
        Each object in the array must have:\n\
        - start_time (float, in seconds)\n\
        - end_time (float, in seconds)\n\
        - virality_score (float, 0.0-1.0)\n\
        - reason (string, brief explanation)\n\
        - tags (array of strings)\n\n\
        Example format:\n\
        {\"suggestions\": [{\"start_time\": 45.2, \"end_time\": 78.5, \"virality_score\": 0.92, \
        \"reason\": \"Strong hook with unexpected revelation\", \"tags\": [\"hook\", \"revelation\"]}]}"
    );

    prompt
}

#[derive(Serialize, Deserialize)]
struct OpenAIWrapper {
    suggestions: Vec<ClipSuggestion>,
}

const OPENAI_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Much tighter than the model download's budget: this is a single JSON chat
/// completion, not a 141MB transfer, so a stalled connection should surface
/// as an error quickly rather than hanging the command indefinitely (the
/// previous `reqwest::Client::new()` had no timeout at all).
const OPENAI_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const OPENAI_MAX_ATTEMPTS: u32 = 3;
const OPENAI_RETRY_BASE_DELAY: Duration = Duration::from_millis(500);

fn build_openai_client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(OPENAI_CONNECT_TIMEOUT)
        .timeout(OPENAI_REQUEST_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

/// Outcome of a single OpenAI attempt, distinguishing failures worth retrying
/// (network blips, 5xx) from ones that will never succeed on retry (bad API
/// key, malformed request, unparseable response).
enum SendOutcome {
    Success(OpenAIResponse),
    Retryable(String),
    Fatal(String),
}

async fn try_send_openai_request(
    client: &Client,
    api_key: &str,
    request: &OpenAIRequest,
) -> SendOutcome {
    let sent = client
        .post("https://api.openai.com/v1/chat/completions")
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Content-Type", "application/json")
        .json(request)
        .send()
        .await;

    let response = match sent {
        Ok(r) => r,
        Err(e) => {
            if e.is_timeout() || e.is_connect() {
                return SendOutcome::Retryable(format!("network error: {e}"));
            }
            return SendOutcome::Fatal(format!("API request failed: {e}"));
        }
    };

    let status = response.status();
    if status.is_server_error() {
        return SendOutcome::Retryable(format!("server error {status}"));
    }
    if !status.is_success() {
        let error_text = response.text().await.unwrap_or_default();
        return SendOutcome::Fatal(format!("API error {status}: {error_text}"));
    }

    match response.json::<OpenAIResponse>().await {
        Ok(r) => SendOutcome::Success(r),
        Err(e) => SendOutcome::Fatal(format!("Failed to parse API response: {e}")),
    }
}

async fn send_openai_request_with_retry(
    client: &Client,
    api_key: &str,
    request: &OpenAIRequest,
) -> Result<OpenAIResponse, String> {
    let mut last_err = String::new();

    for attempt in 1..=OPENAI_MAX_ATTEMPTS {
        match try_send_openai_request(client, api_key, request).await {
            SendOutcome::Success(resp) => return Ok(resp),
            SendOutcome::Fatal(msg) => return Err(msg),
            SendOutcome::Retryable(msg) => {
                last_err = msg;
                if attempt < OPENAI_MAX_ATTEMPTS {
                    let backoff = OPENAI_RETRY_BASE_DELAY * 2u32.pow(attempt - 1);
                    tokio::time::sleep(backoff).await;
                }
            }
        }
    }

    Err(format!(
        "OpenAI request failed after {OPENAI_MAX_ATTEMPTS} attempts: {last_err}"
    ))
}

/// Analyze a single transcript chunk with OpenAI
async fn analyze_with_openai(
    client: &Client,
    blocks: &[TimestampedBlock],
    api_key: &str,
) -> Result<Vec<ClipSuggestion>, String> {
    let prompt = build_prompt(blocks);

    let request = OpenAIRequest {
        model: "gpt-4o-mini".to_string(),
        messages: vec![OpenAIMessage {
            role: "user".to_string(),
            content: prompt,
        }],
        response_format: OpenAIResponseFormat {
            format_type: "json_object".to_string(),
        },
    };

    let api_response = send_openai_request_with_retry(client, api_key, &request).await?;

    let text_content = api_response
        .choices
        .first()
        .ok_or("No content in API response")?
        .message
        .content
        .as_str();

    // Strip markdown code fences (```json ... ```) if present, then parse.
    let cleaned = strip_json_fences(text_content);

    let wrapper: OpenAIWrapper = serde_json::from_str(&cleaned)
        .map_err(|e| format!("Failed to parse suggestions JSON: {}. Response was: {}", e, cleaned))?;

    Ok(wrapper.suggestions)
}

/// Remove a leading/trailing markdown code-fence (e.g. ```json ... ```) from a JSON string.
fn strip_json_fences(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("```") {
        if let Some(first_newline) = trimmed.find('\n') {
            let mut rest = &trimmed[first_newline + 1..];
            if let Some(last_fence) = rest.rfind("```") {
                rest = &rest[..last_fence];
            }
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

/// Sane bounds for a social clip. Anything outside this is almost certainly a
/// hallucinated or malformed suggestion, not a real edit decision — and it
/// flows straight into ffmpeg trim arguments downstream, so it must be
/// rejected here rather than passed on.
const MIN_CLIP_DURATION_SECS: f32 = 1.0;
const MAX_CLIP_DURATION_SECS: f32 = 600.0;

/// Validate (and where possible, normalise) a single LLM-produced suggestion
/// before it is allowed anywhere near ffmpeg. Returns `Err` with a
/// human-readable reason when the suggestion should be dropped.
fn validate_suggestion(mut suggestion: ClipSuggestion) -> Result<ClipSuggestion, String> {
    if !suggestion.start_time.is_finite()
        || !suggestion.end_time.is_finite()
        || !suggestion.virality_score.is_finite()
    {
        return Err(format!(
            "non-finite numeric field(s): start={}, end={}, score={}",
            suggestion.start_time, suggestion.end_time, suggestion.virality_score
        ));
    }

    if suggestion.start_time < 0.0 {
        return Err(format!("negative start_time: {}", suggestion.start_time));
    }

    if suggestion.end_time <= suggestion.start_time {
        return Err(format!(
            "end_time ({}) is not after start_time ({})",
            suggestion.end_time, suggestion.start_time
        ));
    }

    let duration = suggestion.end_time - suggestion.start_time;
    if !(MIN_CLIP_DURATION_SECS..=MAX_CLIP_DURATION_SECS).contains(&duration) {
        return Err(format!(
            "clip duration {duration:.1}s is outside the sane range ({MIN_CLIP_DURATION_SECS}-{MAX_CLIP_DURATION_SECS}s)"
        ));
    }

    // The prompt asks for a 0.0-1.0 float, but models routinely return a
    // 0-100 scale instead. Detect and normalise rather than silently passing
    // a bogus `92.0` "virality score" downstream.
    if suggestion.virality_score < 0.0 {
        return Err(format!("negative virality_score: {}", suggestion.virality_score));
    }
    if suggestion.virality_score > 1.0 {
        if suggestion.virality_score <= 100.0 {
            suggestion.virality_score /= 100.0;
        } else {
            return Err(format!(
                "virality_score {} is out of range even on a 0-100 scale",
                suggestion.virality_score
            ));
        }
    }
    suggestion.virality_score = suggestion.virality_score.clamp(0.0, 1.0);

    Ok(suggestion)
}

#[command]
pub async fn analyze_clips(
    app: AppHandle,
    registry: State<'_, JobRegistry>,
    job_id: String,
    words: Vec<WordTiming>,
) -> Result<Vec<ClipSuggestion>, String> {
    let guard = JobGuard::new(&registry, &job_id);
    let job = guard.job();

    // The key never comes from the frontend: it's read straight from the
    // Keychain here, so it cannot be exfiltrated via injected webview script
    // and this command never logs or otherwise surfaces it.
    let api_key = crate::secrets::read_api_key()?.ok_or_else(|| {
        "No OpenAI API key is configured. Add one in Settings before analyzing clips.".to_string()
    })?;

    let blocks = convert_to_blocks(words);
    if blocks.is_empty() {
        return Err("No transcript content to analyze.".to_string());
    }

    let chunks = chunk_blocks(blocks, MAX_PROMPT_TOKENS);
    let total_chunks = chunks.len();

    events::emit(
        &app,
        &job_id,
        Stage::Analyze,
        format!("Analyzing transcript ({total_chunks} part(s))…"),
        Some(0.0),
    );

    let client = build_openai_client()?;
    let mut suggestions = Vec::new();
    let mut dropped = 0usize;

    for (idx, chunk) in chunks.into_iter().enumerate() {
        job.check()?;

        events::emit(
            &app,
            &job_id,
            Stage::Analyze,
            format!("Analyzing part {}/{total_chunks}…", idx + 1),
            Some((idx as f32 / total_chunks as f32) * 100.0),
        );

        let raw = analyze_with_openai(&client, &chunk, &api_key).await?;
        for candidate in raw {
            match validate_suggestion(candidate) {
                Ok(valid) => suggestions.push(valid),
                Err(reason) => {
                    dropped += 1;
                    eprintln!("Dropping invalid clip suggestion: {reason}");
                }
            }
        }
    }

    if dropped > 0 {
        eprintln!("Dropped {dropped} invalid clip suggestion(s) from LLM output.");
    }

    // `partial_cmp(...).unwrap()` on scores from an external API is only
    // "safe" because `serde_json` happens to reject NaN literals — fragile by
    // construction, and `validate_suggestion` above already rejects
    // non-finite values regardless. `total_cmp` needs no such assumption.
    suggestions.sort_by(|a, b| b.virality_score.total_cmp(&a.virality_score));

    events::emit(&app, &job_id, Stage::Analyze, "Analysis complete.", Some(100.0));

    Ok(suggestions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(w: &str, start: f32, end: f32) -> WordTiming {
        WordTiming {
            word: w.to_string(),
            start,
            end,
            probability: 0.9,
        }
    }

    fn suggestion(start: f32, end: f32, score: f32) -> ClipSuggestion {
        ClipSuggestion {
            start_time: start,
            end_time: end,
            virality_score: score,
            reason: "test".to_string(),
            tags: vec![],
        }
    }

    // --- convert_to_blocks ---

    #[test]
    fn convert_to_blocks_handles_empty_input() {
        assert!(convert_to_blocks(vec![]).is_empty());
    }

    #[test]
    fn convert_to_blocks_handles_single_word() {
        let blocks = convert_to_blocks(vec![word("hello", 0.0, 0.5)]);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "hello");
        assert_eq!(blocks[0].start, 0.0);
        assert_eq!(blocks[0].end, 0.5);
    }

    #[test]
    fn convert_to_blocks_splits_on_large_gaps() {
        // A big silent gap between word 0 and word 1 should force a block
        // boundary rather than merging 200s of near-empty audio into "one
        // block" with the next word's content silently spanning it.
        let words = vec![
            word("hello", 0.0, 0.5),
            word("world", 200.0, 200.5),
            word("again", 201.0, 201.5),
        ];
        let blocks = convert_to_blocks(words);
        assert!(blocks.len() >= 2, "expected the large gap to force a block split");
        assert_eq!(blocks[0].text, "hello");
    }

    #[test]
    fn convert_to_blocks_keeps_words_under_30s_in_one_block() {
        let words = vec![
            word("one", 0.0, 1.0),
            word("two", 5.0, 6.0),
            word("three", 10.0, 11.0),
        ];
        let blocks = convert_to_blocks(words);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "one two three");
    }

    // --- strip_json_fences ---

    #[test]
    fn strip_json_fences_removes_json_fence() {
        let input = "```json\n{\"a\": 1}\n```";
        assert_eq!(strip_json_fences(input), "{\"a\": 1}");
    }

    #[test]
    fn strip_json_fences_removes_bare_fence() {
        let input = "```\n{\"a\": 1}\n```";
        assert_eq!(strip_json_fences(input), "{\"a\": 1}");
    }

    #[test]
    fn strip_json_fences_passes_through_plain_json() {
        let input = "{\"a\": 1}";
        assert_eq!(strip_json_fences(input), "{\"a\": 1}");
    }

    #[test]
    fn strip_json_fences_handles_trailing_whitespace() {
        let input = "  ```json\n{\"a\": 1}\n```  \n";
        assert_eq!(strip_json_fences(input), "{\"a\": 1}");
    }

    // --- chunk_blocks ---

    #[test]
    fn chunk_blocks_returns_empty_for_empty_input() {
        assert!(chunk_blocks(vec![], 1000).is_empty());
    }

    #[test]
    fn chunk_blocks_keeps_small_transcript_in_one_chunk() {
        let blocks = vec![
            TimestampedBlock { start: 0.0, end: 30.0, text: "short block one".to_string() },
            TimestampedBlock { start: 30.0, end: 60.0, text: "short block two".to_string() },
        ];
        let chunks = chunk_blocks(blocks, 1000);
        assert_eq!(chunks.len(), 1);
    }

    #[test]
    fn chunk_blocks_splits_a_long_transcript_into_multiple_chunks() {
        // 20 blocks of ~100 chars each, with a token budget that only fits a
        // handful per chunk (100 chars ~= 25 tokens; budget of 60 tokens
        // leaves room for ~2 blocks per chunk).
        let blocks: Vec<TimestampedBlock> = (0..20)
            .map(|i| TimestampedBlock {
                start: i as f32 * 30.0,
                end: (i + 1) as f32 * 30.0,
                text: "x".repeat(100),
            })
            .collect();
        let chunks = chunk_blocks(blocks, 60);
        assert!(chunks.len() > 1, "expected a long transcript to be split into multiple chunks");
        // Every block must still be present exactly once across all chunks.
        let total_blocks: usize = chunks.iter().map(|c| c.len()).sum();
        assert_eq!(total_blocks, 20);
    }

    #[test]
    fn chunk_blocks_never_produces_an_empty_chunk_even_for_oversized_blocks() {
        let huge_block = TimestampedBlock {
            start: 0.0,
            end: 30.0,
            text: "x".repeat(10_000),
        };
        let chunks = chunk_blocks(vec![huge_block], 10);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].len(), 1);
    }

    // --- validate_suggestion ---

    #[test]
    fn validate_suggestion_accepts_a_well_formed_suggestion() {
        let result = validate_suggestion(suggestion(10.0, 40.0, 0.8));
        assert!(result.is_ok());
        let s = result.expect("checked is_ok");
        assert_eq!(s.virality_score, 0.8);
    }

    #[test]
    fn validate_suggestion_rejects_end_before_start() {
        assert!(validate_suggestion(suggestion(40.0, 10.0, 0.5)).is_err());
    }

    #[test]
    fn validate_suggestion_rejects_end_equal_to_start() {
        assert!(validate_suggestion(suggestion(10.0, 10.0, 0.5)).is_err());
    }

    #[test]
    fn validate_suggestion_rejects_negative_start_time() {
        assert!(validate_suggestion(suggestion(-5.0, 10.0, 0.5)).is_err());
    }

    #[test]
    fn validate_suggestion_rejects_nan_fields() {
        assert!(validate_suggestion(suggestion(f32::NAN, 10.0, 0.5)).is_err());
        assert!(validate_suggestion(suggestion(0.0, 10.0, f32::NAN)).is_err());
    }

    #[test]
    fn validate_suggestion_rejects_absurdly_long_duration() {
        assert!(validate_suggestion(suggestion(0.0, 10_000.0, 0.5)).is_err());
    }

    #[test]
    fn validate_suggestion_rejects_sub_second_duration() {
        assert!(validate_suggestion(suggestion(0.0, 0.1, 0.5)).is_err());
    }

    #[test]
    fn validate_suggestion_normalises_0_to_100_scale_score() {
        let result = validate_suggestion(suggestion(0.0, 30.0, 92.0));
        assert!(result.is_ok());
        let s = result.expect("checked is_ok");
        assert!((s.virality_score - 0.92).abs() < 1e-6);
    }

    #[test]
    fn validate_suggestion_rejects_score_above_100() {
        assert!(validate_suggestion(suggestion(0.0, 30.0, 150.0)).is_err());
    }

    #[test]
    fn validate_suggestion_rejects_negative_score() {
        assert!(validate_suggestion(suggestion(0.0, 30.0, -1.0)).is_err());
    }

    #[test]
    fn validate_suggestion_clamps_borderline_score_of_exactly_one() {
        let result = validate_suggestion(suggestion(0.0, 30.0, 1.0));
        assert!(result.is_ok());
        assert_eq!(result.expect("checked is_ok").virality_score, 1.0);
    }
}
