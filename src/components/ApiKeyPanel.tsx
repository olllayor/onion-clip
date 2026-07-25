import { useEffect, useState } from "react";
import { deleteApiKey, loadApiKey, saveApiKey } from "../lib/api";
import { errorMessage } from "../lib/validate";

const LEGACY_LOCALSTORAGE_KEY = "onion_openai_api_key";

interface ApiKeyPanelProps {
  hasKey: boolean;
  onChange: (hasKey: boolean) => void;
}

/**
 * Manages the OpenAI API key stored in the OS Keychain. The key itself never
 * flows back into the renderer - `loadApiKey()` only reports whether one is
 * stored, so this component can never leak the secret into a screenshot,
 * devtools inspection, or a crash report.
 */
export default function ApiKeyPanel({ hasKey, onChange }: ApiKeyPanelProps) {
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // One-time cleanup: earlier builds persisted the key in plaintext
  // localStorage. Remove any lingering copy so it doesn't sit on disk.
  useEffect(() => {
    localStorage.removeItem(LEGACY_LOCALSTORAGE_KEY);
  }, []);

  useEffect(() => {
    loadApiKey()
      .then(onChange)
      .catch((err) => setError(errorMessage(err)));
    // Only run this on mount; `onChange` is the setter passed by the parent.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function handleSave() {
    const trimmed = draft.trim();
    if (!trimmed) return;
    setBusy(true);
    setError(null);
    try {
      await saveApiKey(trimmed);
      setDraft("");
      onChange(true);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleClear() {
    setBusy(true);
    setError(null);
    try {
      await deleteApiKey();
      onChange(false);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  if (hasKey) {
    return (
      <div className="analysis-controls">
        <span className="api-key-saved">key saved &#10003;</span>
        <button
          type="button"
          onClick={handleClear}
          disabled={busy}
          className="secondary-button"
        >
          Clear
        </button>
        {error && <p className="inline-error">{error}</p>}
      </div>
    );
  }

  return (
    <div className="analysis-controls">
      <input
        type="password"
        placeholder="OpenAI API Key (sk-...)"
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        className="api-key-input"
        disabled={busy}
      />
      <button
        type="button"
        onClick={handleSave}
        disabled={busy || !draft.trim()}
        className="analyze-button"
      >
        {busy ? "Saving..." : "Save Key"}
      </button>
      {error && <p className="inline-error">{error}</p>}
    </div>
  );
}
