use serde::{Serialize, Deserialize};
use crate::transcription::WordTiming;
use tauri::command;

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
        blocks.push(TimestampedBlock {
            start: current_start,
            end: words.last().unwrap().end,
            text: current_text.trim().to_string(),
        });
    }
    
    blocks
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

/// Analyze transcript with OpenAI API
async fn analyze_with_openai(
    blocks: Vec<TimestampedBlock>,
    api_key: String,
) -> Result<Vec<ClipSuggestion>, String> {
    let prompt = build_prompt(&blocks);
    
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
    
    let client = reqwest::Client::new();
    let response = client
        .post("https://api.openai.com/v1/chat/completions")
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(&request)
        .send()
        .await
        .map_err(|e| format!("API request failed: {}", e))?;
    
    if !response.status().is_success() {
        let status = response.status();
        let error_text = response.text().await.unwrap_or_default();
        return Err(format!("API error {}: {}", status, error_text));
    }
    
    let api_response: OpenAIResponse = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse API response: {}", e))?;
    
    let text_content = api_response.choices
        .first()
        .ok_or("No content in API response")?
        .message
        .content
        .as_str();
    
    // Parse JSON from the response. OpenAI's json_object mode requires parsing the wrapper.
    let wrapper: OpenAIWrapper = serde_json::from_str(text_content)
        .map_err(|e| format!("Failed to parse suggestions JSON: {}", e))?;
    
    Ok(wrapper.suggestions)
}

#[command]
pub async fn analyze_clips(
    words: Vec<WordTiming>,
    api_key: String,
) -> Result<Vec<ClipSuggestion>, String> {
    println!("Analyzing {} words for viral clips using OpenAI...", words.len());
    
    // Convert to blocks
    let blocks = convert_to_blocks(words);
    println!("Created {} timestamped blocks", blocks.len());
    
    // Analyze with LLM
    let mut suggestions = analyze_with_openai(blocks, api_key).await?;
    
    // Sort by virality score (descending)
    suggestions.sort_by(|a, b| b.virality_score.partial_cmp(&a.virality_score).unwrap());
    
    println!("Found {} clip suggestions", suggestions.len());
    Ok(suggestions)
}

