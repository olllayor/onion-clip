import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function UrlInput() {
  const [url, setUrl] = useState("");
  const [status, setStatus] = useState("");
  const [loading, setLoading] = useState(false);
  const [transcription, setTranscription] = useState<any[]>([]);
  const [clipSuggestions, setClipSuggestions] = useState<any[]>([]);
  const [apiKey, setApiKey] = useState(() => {
    // Load from localStorage on init
    return localStorage.getItem("onion_openai_api_key") || "";
  });
  const [videoPath, setVideoPath] = useState("");
  const [analyzingCrop, setAnalyzingCrop] = useState<number | null>(null);
  const [cropResults, setCropResults] = useState<Map<number, any[]>>(new Map());
  const [rendering, setRendering] = useState<number | null>(null);
  const [analyzing, setAnalyzing] = useState(false);

  // Save to localStorage whenever apiKey changes
  useEffect(() => {
    localStorage.setItem("onion_openai_api_key", apiKey);
  }, [apiKey]);

  async function handleIngestion(e: React.FormEvent) {
    e.preventDefault();
    if (!url) return;

    setLoading(true);
    setTranscription([]);
    
    try {
      // 1. Download
      setStatus("Downloading video/audio...");
      const filePath = await invoke("download_video", { url }) as string;
      setVideoPath(filePath);
      
      // 2. Ensure Model
      setStatus("Checking transcription model...");
      await invoke("ensure_model_exists");

      // 3. Transcribe
      setStatus("Transcribing audio (Word-level)...");
      const timings = await invoke("transcribe_audio", { filePath }) as any[];
      setTranscription(timings);
      
      setStatus("Ingestion and Transcription completed successfully.");
    } catch (error) {
      console.error(error);
      setStatus(`Error: ${error}`);
    } finally {
      setLoading(false);
    }
  }

  async function handleAnalyze() {
    if (!transcription.length || !apiKey.trim()) return;
    
    setAnalyzing(true);
    setStatus("Analyzing clips with AI...");
    
    try {
      const suggestions = await invoke("analyze_clips", { 
        words: transcription, 
        apiKey 
      }) as any[];
      setClipSuggestions(suggestions);
      setStatus(`Found ${suggestions.length} viral clip suggestions!`);
    } catch (error) {
      console.error(error);
      setStatus(`Analysis error: ${error}`);
    } finally {
      setAnalyzing(false);
    }
  }

  async function handleAnalyzeCrop(clipIndex: number, startTime: number, endTime: number) {
    if (!videoPath) return;
    
    setAnalyzingCrop(clipIndex);
    setStatus(`Analyzing face tracking for clip #${clipIndex + 1}...`);
    
    try {
      const coords = await invoke("analyze_crop", { 
        videoPath, 
        startTime, 
        endTime 
      }) as any[];
      
      const newCropResults = new Map(cropResults);
      newCropResults.set(clipIndex, coords);
      setCropResults(newCropResults);
      
      setStatus(`Crop analysis complete: ${coords.length} keyframes`);
    } catch (error) {
      console.error(error);
      setStatus(`Crop analysis error: ${error}`);
    } finally {
      setAnalyzingCrop(null);
    }
  }

  async function handleExportVideo(clipIndex: number, clip: any) {
    if (!videoPath || !cropResults.has(clipIndex)) return;
    
    setRendering(clipIndex);
    setStatus(`Rendering video for clip #${clipIndex + 1}...`);
    
    try {
      // Filter words for this specific clip's timeframe
      const clipWords = transcription.filter(w => 
        w.start >= clip.start_time && w.end <= clip.end_time
      );
      
      const outputPath = await invoke("render_clip", { 
        config: {
          video_path: videoPath,
          start_time: clip.start_time,
          end_time: clip.end_time,
          words: clipWords,
          crop_coords: cropResults.get(clipIndex)
        }
      }) as string;
      
      setStatus(`✅ Video exported successfully: ${outputPath}`);
    } catch (error) {
      console.error(error);
      setStatus(`Export error: ${error}`);
    } finally {
      setRendering(null);
    }
  }

  const isSuccess = status.includes("successfully");

  return (
    <div className="url-input-container">
      <form onSubmit={handleIngestion} className="ingestion-form">
        <input
          id="youtube-url-input"
          type="url"
          placeholder="Paste YouTube URL here"
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          className="input-field"
          disabled={loading}
        />
        <button
          type="submit"
          disabled={loading || !url}
          className="primary-button"
        >
          {loading ? "Processing..." : "Start Ingestion"}
        </button>
      </form>

      {status && (
        <div className="status-area">
          {isSuccess && (
            <div className="status-badge">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round">
                <polyline points="20 6 9 17 4 12"></polyline>
              </svg>
              Ready for Editing
            </div>
          )}
          <p className="status-message">
            {status}
          </p>
          
          {transcription.length > 0 && (
            <div className="transcription-preview">
              <h3>Word-level Timestamps:</h3>
              <div className="words-cloud">
                {transcription.slice(0, 50).map((t, i) => (
                  <span key={i} className="word-token" title={`${t.start.toFixed(2)}s - ${t.end.toFixed(2)}s`}>
                    {t.word}
                  </span>
                ))}
                {transcription.length > 50 && <span>...</span>}
              </div>
              
              <div className="analysis-controls">
                <input
                  type="password"
                  placeholder="OpenAI API Key (sk-...)" 
                  value={apiKey}
                  onChange={(e) => setApiKey(e.target.value)}
                  className="api-key-input"
                />
                <button
                  onClick={handleAnalyze}
                  disabled={analyzing || !apiKey.trim()}
                  className="analyze-button"
                >
                  {analyzing ? "Analyzing..." : "🎬 Find Viral Clips"}
                </button>
              </div>
            </div>
          )}

          {clipSuggestions.length > 0 && (
            <div className="clip-suggestions">
              <h3>🔥 Viral Clip Suggestions</h3>
              <div className="clips-grid">
                {clipSuggestions.map((clip, i) => (
                  <div key={i} className="clip-card">
                    <div className="clip-header">
                      <span className="clip-rank">#{i + 1}</span>
                      <div className="virality-meter">
                        <div 
                          className="virality-fill" 
                          style={{width: `${clip.virality_score * 100}%`}}
                        />
                        <span className="virality-score">{(clip.virality_score * 100).toFixed(0)}%</span>
                      </div>
                    </div>
                    <div className="clip-time">
                      {Math.floor(clip.start_time / 60)}:{(clip.start_time % 60).toFixed(0).padStart(2, '0')} → {Math.floor(clip.end_time / 60)}:{(clip.end_time % 60).toFixed(0).padStart(2, '0')}
                      <span className="duration">({(clip.end_time - clip.start_time).toFixed(0)}s)</span>
                    </div>
                    <p className="clip-reason">{clip.reason}</p>
                    <div className="clip-tags">
                      {clip.tags.map((tag: string, j: number) => (
                        <span key={j} className="tag">#{tag}</span>
                      ))}
                    </div>
                    <button
                      className="crop-analyze-button"
                      onClick={() => handleAnalyzeCrop(i, clip.start_time, clip.end_time)}
                      disabled={analyzingCrop === i}
                    >
                      {analyzingCrop === i ? "⚙️ Analyzing..." : cropResults.has(i) ? "✅ Crop Ready" : "🎯 Analyze Crop"}
                    </button>
                    {cropResults.has(i) && (
                      <button
                        className="export-button"
                        onClick={() => handleExportVideo(i, clip)}
                        disabled={rendering === i}
                      >
                        {rendering === i ? "🎬 Rendering..." : "🚀 Export Video"}
                      </button>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}

          {isSuccess && (
            <button 
              onClick={() => { setUrl(""); setStatus(""); setTranscription([]); setClipSuggestions([]); setVideoPath(""); setCropResults(new Map()); }}
              className="secondary-button"
              style={{marginTop: '1rem', background: 'transparent', border: 'none', color: 'rgba(255,255,255,0.4)', cursor: 'pointer', fontSize: '0.8rem', textDecoration: 'underline'}}
            >
              Start New Link
            </button>
          )}
        </div>
      )}
    </div>
  );
}

