import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function UrlInput() {
  const [url, setUrl] = useState("");
  const [status, setStatus] = useState("");
  const [loading, setLoading] = useState(false);

  async function handleDownload(e: React.FormEvent) {
    e.preventDefault();
    if (!url) return;

    setLoading(true);
    setStatus("Downloading...");

    try {
      const msg = await invoke("download_video", { url });
      setStatus(msg as string);
    } catch (error) {
      console.error(error);
      setStatus(`Error: ${error}`);
    } finally {
      setLoading(false);
    }
  }

  const isSuccess = status.includes("successfully");

  return (
    <div className="url-input-container">
      <form onSubmit={handleDownload} className="ingestion-form">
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
          {loading ? "Downloading..." : "Start Ingestion"}
        </button>
      </form>
      {status && (
        <div className="status-area">
          {isSuccess && (
            <div className="status-badge">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round">
                <polyline points="20 6 9 17 4 12"></polyline>
              </svg>
              Ready for Processing
            </div>
          )}
          <p className="status-message">
            {status}
          </p>
          {isSuccess && (
            <button 
              onClick={() => { setUrl(""); setStatus(""); }}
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
